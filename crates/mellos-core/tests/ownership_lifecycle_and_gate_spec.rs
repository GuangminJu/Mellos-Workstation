use mellos_core::data::identity::{BossTrigger, SenderIdentity};
use mellos_core::data::node::{AgentKind, ContractApprover, DirectoryMode, GitMode, NodeId};
use mellos_core::data::paths::{DirSegment, RelDirPath, RelFilePath, RelGlob};
use mellos_core::data::text::NonEmptyText;
use mellos_core::data::thought::{NodeGateState, ThoughtId};
use mellos_core::data::timestamp::TimestampMs;
use mellos_core::data::tree::TreeTopology;
use mellos_core::data::waiver::{
    BossApprovalProof, Waiver, WaiverId, WaiverRequest, WaiverRequestParams,
};
use mellos_core::parse::node_parser::parse_node_toml;
use mellos_core::rules::directory_lifecycle::{
    CreateDirDenial, CreateDirPlan, CreateDirSpec, DeleteApprovalReason, DeleteDirDenial,
    DeleteDirPlan, MergeNodeDenial, MergeNodePlan, PromoteChildSpec, PromoteLeafPlan,
    plan_create_dir, plan_delete_dir, plan_merge_node, plan_promote_leaf,
};
use mellos_core::rules::path_ownership::{
    WriteAccessDecision, compute_worktree_sparse_dirs, evaluate_write_access, resolve_dir_owner,
    resolve_owner,
};
use mellos_core::rules::scope_gate::{
    ChangedPath, FileReference, ScopeGateOutcome, ScopeViolation, evaluate_full_scope_gate,
    evaluate_scope_gate,
};

fn build_agame_tree() -> TreeTopology {
    let nodes = vec![
        parse_node_toml(
            RelDirPath::root(),
            r#"
schema_version = 1
id = "root"
display_name = "AGame"
mode = "unit"
agent = "agy"
"#,
        )
        .unwrap(),
        parse_node_toml(
            RelDirPath::parse("ThirdParty").unwrap(),
            r#"
schema_version = 1
id = "third-party"
display_name = "ThirdParty"
mode = "frozen"
"#,
        )
        .unwrap(),
        parse_node_toml(
            RelDirPath::parse("Prototypes").unwrap(),
            r#"
schema_version = 1
id = "prototypes"
display_name = "Prototypes"
mode = "sandbox"
agent = "codex"
expires_at = "2027-01-01T00:00:00Z"
"#,
        )
        .unwrap(),
        parse_node_toml(
            RelDirPath::parse("Source").unwrap(),
            r#"
schema_version = 1
id = "source"
display_name = "Source"
mode = "unit"
agent = "claude"
"#,
        )
        .unwrap(),
        parse_node_toml(
            RelDirPath::parse("Source/Shared").unwrap(),
            r#"
schema_version = 1
id = "source/shared"
display_name = "Shared"
mode = "contract"
approver = "boss"
allowed_readers = ["source/game-core", "source/rendering"]
"#,
        )
        .unwrap(),
        parse_node_toml(
            RelDirPath::parse("Source/GameCore").unwrap(),
            r#"
schema_version = 1
id = "source/game-core"
display_name = "GameCore"
mode = "unit"
agent = "agy"
allowed_deps = ["source/shared"]
"#,
        )
        .unwrap(),
        parse_node_toml(
            RelDirPath::parse("Source/Rendering").unwrap(),
            r#"
schema_version = 1
id = "source/rendering"
display_name = "Rendering"
mode = "unit"
agent = "codex"
allowed_deps = ["source/shared"]
"#,
        )
        .unwrap(),
    ];
    TreeTopology::build(nodes).expect("valid AGame tree")
}

#[test]
fn resolve_owner_walks_up_from_deep_unmanaged_subdirs() {
    let tree = build_agame_tree();

    let deep_file = RelFilePath::parse("Source/GameCore/Combat/Skills/Fireball.cpp").unwrap();
    let res = resolve_owner(&tree, &deep_file);
    assert_eq!(res.owner_id.as_str(), "source/game-core");
    assert_eq!(res.owner_dir.as_str(), "Source/GameCore");

    let deep_dir = RelDirPath::parse("Source/GameCore/Combat/Skills").unwrap();
    let dir_res = resolve_dir_owner(&tree, &deep_dir);
    assert_eq!(dir_res.owner_id.as_str(), "source/game-core");
    assert_eq!(
        dir_res.clicked_dir.as_str(),
        "Source/GameCore/Combat/Skills"
    );

    let root_file = RelFilePath::parse("CMakeLists.txt").unwrap();
    assert_eq!(resolve_owner(&tree, &root_file).owner_id.as_str(), "root");
}

#[test]
fn write_access_enforces_manager_and_leaf_subtree_boundaries() {
    let tree = build_agame_tree();
    let now = TimestampMs::parse_rfc3339("2026-12-20T00:00:00Z").unwrap();
    let open = NodeGateState::Open;

    let source_id = NodeId::parse("source").unwrap();
    let game_core_id = NodeId::parse("source/game-core").unwrap();
    let rendering_id = NodeId::parse("source/rendering").unwrap();

    assert_eq!(
        evaluate_write_access(
            &tree,
            &source_id,
            &RelFilePath::parse("Source/CMakeLists.txt").unwrap(),
            &open,
            &[],
            now
        ),
        WriteAccessDecision::Allowed
    );
    assert_eq!(
        evaluate_write_access(
            &tree,
            &source_id,
            &RelFilePath::parse("Source/GameCore/Combat.cpp").unwrap(),
            &open,
            &[],
            now
        ),
        WriteAccessDecision::DeniedOwnedByDescendant {
            owner: game_core_id.clone()
        }
    );
    assert_eq!(
        evaluate_write_access(
            &tree,
            &source_id,
            &RelFilePath::parse("Source/Unlisted.cpp").unwrap(),
            &open,
            &[],
            now
        ),
        WriteAccessDecision::Allowed
    );
    assert_eq!(
        evaluate_write_access(
            &tree,
            &game_core_id,
            &RelFilePath::parse("Source/GameCore/Combat/Damage.cpp").unwrap(),
            &open,
            &[],
            now
        ),
        WriteAccessDecision::Allowed
    );
    assert_eq!(
        evaluate_write_access(
            &tree,
            &game_core_id,
            &RelFilePath::parse("Source/Rendering/Shader.cpp").unwrap(),
            &open,
            &[],
            now
        ),
        WriteAccessDecision::DeniedOutsideOwnSubtree {
            target_owner: rendering_id
        }
    );
}

#[test]
fn write_access_requires_approval_on_contract_and_honors_active_boss_waiver() {
    let tree = build_agame_tree();
    let now = TimestampMs::parse_rfc3339("2026-12-20T00:00:00Z").unwrap();
    let open = NodeGateState::Open;
    let game_core_id = NodeId::parse("source/game-core").unwrap();
    let shared_id = NodeId::parse("source/shared").unwrap();

    let shared_header = RelFilePath::parse("Source/Shared/Attributes.h").unwrap();
    assert_eq!(
        evaluate_write_access(&tree, &game_core_id, &shared_header, &open, &[], now),
        WriteAccessDecision::DeniedContractRequiresApproval {
            contract_node: shared_id,
            approver: ContractApprover::Boss
        }
    );

    let boss = SenderIdentity::boss(BossTrigger::TriageApproval, None);
    let proof = BossApprovalProof::issue_by_boss(
        &boss,
        NonEmptyText::parse("Migration bridge").unwrap(),
        now,
    )
    .unwrap();
    let waiver = Waiver::approve(
        WaiverRequest::new(WaiverRequestParams {
            id: WaiverId::parse("wvr_shared").unwrap(),
            node_id: game_core_id.clone(),
            rule: NonEmptyText::parse("contract_write").unwrap(),
            reason: NonEmptyText::parse("Add v2 field").unwrap(),
            scope_files: vec![shared_header.clone()],
            expires_at: TimestampMs::parse_rfc3339("2026-12-27T00:00:00Z").unwrap(),
            requested_at: now,
        })
        .unwrap(),
        proof,
    )
    .unwrap();

    assert_eq!(
        evaluate_write_access(&tree, &game_core_id, &shared_header, &open, &[waiver], now),
        WriteAccessDecision::AllowedByWaiver {
            waiver_id: WaiverId::parse("wvr_shared").unwrap()
        }
    );
}

#[test]
fn write_access_enforces_frozen_sandbox_isolation_and_soft_pause_gates() {
    let tree = build_agame_tree();
    let now = TimestampMs::parse_rfc3339("2026-12-20T00:00:00Z").unwrap();
    let after_sandbox_expiry = TimestampMs::parse_rfc3339("2027-01-02T00:00:00Z").unwrap();
    let open = NodeGateState::Open;

    let game_core_id = NodeId::parse("source/game-core").unwrap();
    let sandbox_id = NodeId::parse("prototypes").unwrap();
    let frozen_id = NodeId::parse("third-party").unwrap();

    assert_eq!(
        evaluate_write_access(
            &tree,
            &frozen_id,
            &RelFilePath::parse("ThirdParty/lib.h").unwrap(),
            &open,
            &[],
            now
        ),
        WriteAccessDecision::DeniedFrozenActor
    );
    assert_eq!(
        evaluate_write_access(
            &tree,
            &game_core_id,
            &RelFilePath::parse("ThirdParty/lib.h").unwrap(),
            &open,
            &[],
            now
        ),
        WriteAccessDecision::DeniedTargetFrozen {
            target_owner: frozen_id
        }
    );

    let sandbox_file = RelFilePath::parse("Prototypes/PhysicsTest.cpp").unwrap();
    assert_eq!(
        evaluate_write_access(&tree, &game_core_id, &sandbox_file, &open, &[], now),
        WriteAccessDecision::DeniedFormalNodeCannotTouchSandbox {
            sandbox_node: sandbox_id.clone()
        }
    );
    assert_eq!(
        evaluate_write_access(
            &tree,
            &sandbox_id,
            &RelFilePath::parse("Source/GameCore/Hack.cpp").unwrap(),
            &open,
            &[],
            now
        ),
        WriteAccessDecision::DeniedSandboxCannotTouchFormalNode {
            target_owner: game_core_id.clone()
        }
    );
    assert_eq!(
        evaluate_write_access(&tree, &sandbox_id, &sandbox_file, &open, &[], now),
        WriteAccessDecision::Allowed
    );
    assert!(matches!(
        evaluate_write_access(
            &tree,
            &sandbox_id,
            &sandbox_file,
            &open,
            &[],
            after_sandbox_expiry
        ),
        WriteAccessDecision::DeniedSandboxExpired { .. }
    ));

    let paused = NodeGateState::SoftPaused {
        thought_id: ThoughtId::parse("tht_01").unwrap(),
        reason: NonEmptyText::parse("Generality erosion suspected").unwrap(),
    };
    assert!(matches!(
        evaluate_write_access(
            &tree,
            &game_core_id,
            &RelFilePath::parse("Source/GameCore/Combat.cpp").unwrap(),
            &paused,
            &[],
            now
        ),
        WriteAccessDecision::DeniedSoftPaused { .. }
    ));

    let brake = NodeGateState::EmergencyBrake { reason: None };
    assert_eq!(
        evaluate_write_access(
            &tree,
            &game_core_id,
            &RelFilePath::parse("Source/GameCore/Combat.cpp").unwrap(),
            &brake,
            &[],
            now
        ),
        WriteAccessDecision::DeniedEmergencyPaused
    );
}

#[test]
fn directory_lifecycle_enforces_explicit_create_authority() {
    let tree = build_agame_tree();
    let source_mgr = SenderIdentity::manager(NodeId::parse("source").unwrap());
    let peer = SenderIdentity::peer(NodeId::parse("source/game-core").unwrap());

    let created = plan_create_dir(
        &tree,
        &source_mgr,
        CreateDirSpec {
            parent_id: NodeId::parse("source").unwrap(),
            dir_name: DirSegment::parse("Audio").unwrap(),
            node_id: NodeId::parse("source/audio").unwrap(),
            display_name: NonEmptyText::parse("Audio").unwrap(),
            mode: DirectoryMode::Unit {
                allowed_deps: vec![NodeId::parse("source/shared").unwrap()],
                public_api_globs: vec![RelGlob::parse("Public/**/*.h").unwrap()],
            },
            agent: Some(AgentKind::Claude),
            fallback_agents: vec![AgentKind::Codex],
            git_mode: GitMode::Inherit,
            watch_voice: false,
        },
    );
    match created {
        CreateDirPlan::Allowed { new_node, .. } => {
            assert_eq!(new_node.dir().as_str(), "Source/Audio");
        }
        other @ CreateDirPlan::Denied(_) => panic!("expected Allowed, got {other:?}"),
    }

    assert!(matches!(
        plan_create_dir(
            &tree,
            &peer,
            CreateDirSpec {
                parent_id: NodeId::parse("source").unwrap(),
                dir_name: DirSegment::parse("Rogue").unwrap(),
                node_id: NodeId::parse("source/rogue").unwrap(),
                display_name: NonEmptyText::parse("Rogue").unwrap(),
                mode: DirectoryMode::Unit {
                    allowed_deps: vec![],
                    public_api_globs: vec![],
                },
                agent: Some(AgentKind::Agy),
                fallback_agents: vec![],
                git_mode: GitMode::Inherit,
                watch_voice: false,
            }
        ),
        CreateDirPlan::Denied(CreateDirDenial::UnauthorizedActor)
    ));
}

#[test]
fn directory_lifecycle_requires_boss_approval_for_non_empty_or_managed_deletes() {
    let tree = build_agame_tree();
    let source_mgr = SenderIdentity::manager(NodeId::parse("source").unwrap());
    let root_mgr = SenderIdentity::manager(NodeId::parse("root").unwrap());
    let peer = SenderIdentity::peer(NodeId::parse("source/game-core").unwrap());
    let boss = SenderIdentity::boss(BossTrigger::TriageApproval, None);

    assert_eq!(
        plan_delete_dir(
            &tree,
            &peer,
            &RelDirPath::parse("Source/GameCore/TempEmpty").unwrap(),
            true
        ),
        DeleteDirPlan::AllowedImmediate {
            target: RelDirPath::parse("Source/GameCore/TempEmpty").unwrap()
        }
    );
    assert_eq!(
        plan_delete_dir(
            &tree,
            &peer,
            &RelDirPath::parse("Source/GameCore/Combat").unwrap(),
            false
        ),
        DeleteDirPlan::RequiresBossApproval {
            target: RelDirPath::parse("Source/GameCore/Combat").unwrap(),
            reason: DeleteApprovalReason::NonEmptyDirectory
        }
    );
    assert_eq!(
        plan_delete_dir(
            &tree,
            &source_mgr,
            &RelDirPath::parse("Source/GameCore").unwrap(),
            true
        ),
        DeleteDirPlan::RequiresBossApproval {
            target: RelDirPath::parse("Source/GameCore").unwrap(),
            reason: DeleteApprovalReason::ManagedNode {
                node_id: NodeId::parse("source/game-core").unwrap()
            }
        }
    );
    assert_eq!(
        plan_delete_dir(
            &tree,
            &source_mgr,
            &RelDirPath::parse("Source/Shared").unwrap(),
            true
        ),
        DeleteDirPlan::RequiresBossApproval {
            target: RelDirPath::parse("Source/Shared").unwrap(),
            reason: DeleteApprovalReason::ContractDirectory {
                node_id: NodeId::parse("source/shared").unwrap()
            }
        }
    );
    assert_eq!(
        plan_delete_dir(&tree, &boss, &RelDirPath::root(), true),
        DeleteDirPlan::Denied(DeleteDirDenial::CannotDeleteRoot)
    );
    assert!(matches!(
        plan_delete_dir(
            &tree,
            &root_mgr,
            &RelDirPath::parse("ThirdParty").unwrap(),
            true
        ),
        DeleteDirPlan::Denied(DeleteDirDenial::CannotDeleteFrozen { .. })
    ));
    assert!(matches!(
        plan_delete_dir(
            &tree,
            &boss,
            &RelDirPath::parse("Source/Shared").unwrap(),
            false
        ),
        DeleteDirPlan::Denied(DeleteDirDenial::ActiveDependentsExist { .. })
    ));

    // Ancestor Manager MUST NOT delete even an empty unmanaged subdir inside a managed child Leaf
    assert_eq!(
        plan_delete_dir(
            &tree,
            &source_mgr,
            &RelDirPath::parse("Source/GameCore/TempEmpty").unwrap(),
            true
        ),
        DeleteDirPlan::Denied(DeleteDirDenial::OutsideActorSubtree {
            owner_id: NodeId::parse("source/game-core").unwrap()
        })
    );

    // Frozen actor is never authorized to delete directories
    let frozen_actor = SenderIdentity::peer(NodeId::parse("third-party").unwrap());
    assert_eq!(
        plan_delete_dir(
            &tree,
            &frozen_actor,
            &RelDirPath::parse("Source/GameCore/TempEmpty").unwrap(),
            true
        ),
        DeleteDirPlan::Denied(DeleteDirDenial::UnauthorizedActor)
    );
}

#[test]
fn directory_lifecycle_enforces_atomic_promote_and_boss_merge() {
    let tree = build_agame_tree();
    let source_mgr = SenderIdentity::manager(NodeId::parse("source").unwrap());
    let boss = SenderIdentity::boss(BossTrigger::TriageApproval, None);

    let promoted = plan_promote_leaf(
        &tree,
        &source_mgr,
        &NodeId::parse("source/game-core").unwrap(),
        vec![
            PromoteChildSpec {
                dir_name: DirSegment::parse("Combat").unwrap(),
                node_id: NodeId::parse("source/game-core/combat").unwrap(),
                display_name: NonEmptyText::parse("Combat").unwrap(),
                mode: DirectoryMode::Unit {
                    allowed_deps: vec![NodeId::parse("source/shared").unwrap()],
                    public_api_globs: vec![],
                },
                agent: Some(AgentKind::Codex),
                fallback_agents: vec![],
                git_mode: GitMode::Inherit,
                watch_voice: false,
            },
            PromoteChildSpec {
                dir_name: DirSegment::parse("Inventory").unwrap(),
                node_id: NodeId::parse("source/game-core/inventory").unwrap(),
                display_name: NonEmptyText::parse("Inventory").unwrap(),
                mode: DirectoryMode::Unit {
                    allowed_deps: vec![NodeId::parse("source/shared").unwrap()],
                    public_api_globs: vec![],
                },
                agent: Some(AgentKind::Agy),
                fallback_agents: vec![],
                git_mode: GitMode::Inherit,
                watch_voice: false,
            },
        ],
    );
    let promoted_tree = match promoted {
        PromoteLeafPlan::Allowed { next_topology } => next_topology,
        other @ PromoteLeafPlan::Denied(_) => panic!("expected Allowed promote, got {other:?}"),
    };
    assert_eq!(
        promoted_tree
            .children_of(&NodeId::parse("source/game-core").unwrap())
            .len(),
        2
    );

    assert!(matches!(
        plan_merge_node(
            &promoted_tree,
            &boss,
            &NodeId::parse("source/game-core").unwrap()
        ),
        MergeNodePlan::Denied(MergeNodeDenial::HasManagedChildren { .. })
    ));
    assert!(matches!(
        plan_merge_node(&tree, &boss, &NodeId::parse("source/rendering").unwrap()),
        MergeNodePlan::Denied(MergeNodeDenial::ActiveDependentsExist { .. })
    ));

    let gc_mgr = SenderIdentity::manager(NodeId::parse("source/game-core").unwrap());
    let combat_id = NodeId::parse("source/game-core/combat").unwrap();
    assert_eq!(
        plan_merge_node(&promoted_tree, &gc_mgr, &combat_id),
        MergeNodePlan::RequiresBossApproval {
            target_node: combat_id.clone(),
            parent_node: NodeId::parse("source/game-core").unwrap()
        }
    );
    assert!(matches!(
        plan_merge_node(&promoted_tree, &boss, &combat_id),
        MergeNodePlan::Allowed { .. }
    ));
}

#[test]
fn scope_gate_blocks_out_of_scope_writes_and_formal_to_sandbox_references() {
    let tree = build_agame_tree();
    let now = TimestampMs::parse_rfc3339("2026-12-20T00:00:00Z").unwrap();
    let game_core = NodeId::parse("source/game-core").unwrap();

    let ok_outcome = evaluate_scope_gate(
        &tree,
        &game_core,
        &[
            ChangedPath::File(RelFilePath::parse("Source/GameCore/Combat/Damage.cpp").unwrap()),
            ChangedPath::File(RelFilePath::parse("Source/GameCore/Inventory/Bag.cpp").unwrap()),
        ],
        &NodeGateState::Open,
        &[],
        now,
    );
    assert_eq!(
        ok_outcome,
        ScopeGateOutcome::Passed {
            verified_files: 2,
            waived_files: vec![]
        }
    );

    let full_blocked = evaluate_full_scope_gate(
        &tree,
        &game_core,
        &[
            ChangedPath::File(RelFilePath::parse("Source/GameCore/Combat/Damage.cpp").unwrap()),
            ChangedPath::File(RelFilePath::parse("Source/Rendering/Hack.cpp").unwrap()),
        ],
        &[
            FileReference {
                source_file: RelFilePath::parse("Source/GameCore/Combat/Damage.cpp").unwrap(),
                referenced_path: RelFilePath::parse("Prototypes/PhysicsTest.h").unwrap(),
            },
            // Sandbox referencing sandbox is allowed
            FileReference {
                source_file: RelFilePath::parse("Prototypes/Main.cpp").unwrap(),
                referenced_path: RelFilePath::parse("Prototypes/PhysicsTest.h").unwrap(),
            },
        ],
        &NodeGateState::Open,
        &[],
        now,
    );

    match full_blocked {
        ScopeGateOutcome::Blocked { violations } => {
            assert_eq!(violations.len(), 2);
            assert!(matches!(violations[0], ScopeViolation::WriteDenied { .. }));
            assert!(matches!(
                violations[1],
                ScopeViolation::SandboxReferenceForbidden { .. }
            ));
        }
        other @ ScopeGateOutcome::Passed { .. } => panic!("expected Blocked, got {other:?}"),
    }
}

#[test]
fn sparse_worktree_dirs_skip_unrelated_subtrees_and_include_allowed_deps() {
    let tree = build_agame_tree();

    // Root node requires full checkout (`None`).
    assert_eq!(
        compute_worktree_sparse_dirs(&tree, &NodeId::parse("root").unwrap()),
        None
    );

    // Leaf node gets its own directory plus declared `allowed_deps`, never sibling modules or ThirdParty.
    let gc_dirs = compute_worktree_sparse_dirs(&tree, &NodeId::parse("source/game-core").unwrap())
        .expect("non-root sparse dirs");
    let gc_names: Vec<&str> = gc_dirs.iter().map(RelDirPath::as_str).collect();
    assert_eq!(gc_names, vec!["Source/GameCore", "Source/Shared"]);

    // Sandbox node gets only its own sandbox directory.
    let proto_dirs = compute_worktree_sparse_dirs(&tree, &NodeId::parse("prototypes").unwrap())
        .expect("sandbox sparse dirs");
    let proto_names: Vec<&str> = proto_dirs.iter().map(RelDirPath::as_str).collect();
    assert_eq!(proto_names, vec!["Prototypes"]);
}

#[test]
fn child_units_are_added_by_the_unit_itself_or_its_direct_superior() {
    let tree = build_agame_tree();
    let game_core = NodeId::parse("source/game-core").unwrap();
    assert_eq!(tree.children_of(&game_core), []);

    let combat_under_game_core = || CreateDirSpec {
        parent_id: NodeId::parse("source/game-core").unwrap(),
        dir_name: DirSegment::parse("Combat").unwrap(),
        node_id: NodeId::parse("source/game-core/combat").unwrap(),
        display_name: NonEmptyText::parse("Combat").unwrap(),
        mode: DirectoryMode::plain_unit(),
        agent: Some(AgentKind::Codex),
        fallback_agents: vec![],
        git_mode: GitMode::Inherit,
        watch_voice: false,
    };
    let as_node = |id: &str| SenderIdentity::manager(NodeId::parse(id).unwrap());

    for actor in ["source/game-core", "source"] {
        assert!(matches!(
            plan_create_dir(&tree, &as_node(actor), combat_under_game_core()),
            CreateDirPlan::Allowed { .. }
        ));
    }
    assert!(matches!(
        plan_create_dir(&tree, &as_node("root"), combat_under_game_core()),
        CreateDirPlan::Denied(CreateDirDenial::ActorDoesNotManageParent { .. })
    ));

    let split = plan_promote_leaf(
        &tree,
        &as_node("source"),
        &game_core,
        vec![PromoteChildSpec {
            dir_name: DirSegment::parse("Data").unwrap(),
            node_id: NodeId::parse("source/game-core/data").unwrap(),
            display_name: NonEmptyText::parse("Data").unwrap(),
            mode: DirectoryMode::Contract {
                allowed_readers: vec![],
                approver: ContractApprover::Parent,
                public_api_globs: vec![],
            },
            agent: Some(AgentKind::Codex),
            fallback_agents: vec![],
            git_mode: GitMode::Inherit,
            watch_voice: false,
        }],
    );
    assert!(matches!(split, PromoteLeafPlan::Allowed { .. }));
}
