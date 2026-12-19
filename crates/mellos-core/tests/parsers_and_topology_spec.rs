use mellos_core::data::identity::{BossTrigger, SenderIdentity, SystemEventKind};
use mellos_core::data::node::{
    AgentKind, ContractApprover, DirectoryMode, GitMode, NodeError, NodeId,
};
use mellos_core::data::paths::{RelDirPath, RelFilePath};
use mellos_core::data::project::{AsrProvider, TtsProvider, WakePolicy};
use mellos_core::data::text::NonEmptyText;
use mellos_core::data::timestamp::TimestampMs;
use mellos_core::data::tree::{TopologyHolder, TreeError, TreeTopology};
use mellos_core::data::waiver::{
    BossApprovalProof, Waiver, WaiverError, WaiverId, WaiverRequest, WaiverRequestParams,
};
use mellos_core::parse::node_parser::{NodeParseError, parse_node_toml};
use mellos_core::parse::project_parser::{ProjectParseError, parse_project_toml};
use mellos_core::parse::waiver_parser::{WaiverParseError, parse_waivers_toml};

fn node(dir: &str, toml_text: &str) -> mellos_core::data::node::ManagedNode {
    parse_node_toml(RelDirPath::parse(dir).unwrap(), toml_text).expect("valid test node")
}

#[test]
fn project_parser_parses_full_config_and_rejects_illegal_settings() {
    let valid_toml = r#"
schema_version = 1
name = "AGame"

[git]
default_mode = "single_worktree"
auto_push = false

[governance]
max_order_rounds = 3
soft_pause_on_red = true
max_recommended_depth = 3
default_participation = "lead"

[concurrency]
max_active_agents = 4
wake_policy = "lru_evict"
idle_sleep_minutes = 30

[build]
build_cmd = "cmake --build build"
test_cmd = "ctest --test-dir build"
singleflight = true

[voice]
enabled = true
announce_policy = "red_and_watched"
tts_provider = "winrt"
asr_provider = "none"
ptt_hotkey = "Alt+Space"

[metrics]
languages = ["cpp", "rust", "ts"]
cpp_compile_commands = "build/compile_commands.json"
anti_demo_reviewer_agent = "codex"
"#;

    let cfg = parse_project_toml(valid_toml).expect("valid project.toml");
    assert_eq!(cfg.name.as_str(), "AGame");
    assert_eq!(cfg.git.default_mode(), GitMode::SingleWorktree);
    assert!(cfg.git.sparse_worktree());
    assert!(!cfg.git.auto_push());

    let explicit_full_wt = r#"
schema_version = 1
name = "AGame"
[git]
default_mode = "per_node_worktree"
sparse_worktree = false
"#;
    let full_cfg = parse_project_toml(explicit_full_wt).expect("explicit sparse_worktree=false");
    assert_eq!(full_cfg.git.default_mode(), GitMode::PerNodeWorktree);
    assert!(!full_cfg.git.sparse_worktree());
    assert_eq!(cfg.concurrency.max_active_agents.get(), 4);
    assert_eq!(cfg.concurrency.wake_policy, WakePolicy::LruEvict);
    assert_eq!(cfg.voice.tts_provider, TtsProvider::WinRt);
    assert_eq!(
        serde_json::to_string(&cfg.voice.tts_provider).unwrap(),
        "\"winrt\""
    );
    assert_eq!(
        serde_json::to_string(&TtsProvider::Http).unwrap(),
        "\"http\""
    );
    assert_eq!(cfg.voice.asr_provider, AsrProvider::None);

    let auto_push_toml = r#"
schema_version = 1
name = "AGame"
[git]
auto_push = true
"#;
    assert_eq!(
        parse_project_toml(auto_push_toml),
        Err(ProjectParseError::AutoPushForbidden)
    );

    let inherit_git_toml = r#"
schema_version = 1
name = "AGame"
[git]
default_mode = "inherit"
"#;
    assert!(matches!(
        parse_project_toml(inherit_git_toml),
        Err(ProjectParseError::InvalidDefaultGitMode { .. })
    ));

    let missing_http_tts = r#"
schema_version = 1
name = "AGame"
[voice]
tts_provider = "http"
"#;
    assert_eq!(
        parse_project_toml(missing_http_tts),
        Err(ProjectParseError::MissingOrInvalidTtsHttpConfig)
    );

    let unknown_key = r#"
schema_version = 1
name = "AGame"
mystery_flag = true
"#;
    assert!(matches!(
        parse_project_toml(unknown_key),
        Err(ProjectParseError::TomlSyntax { .. })
    ));
}

#[test]
fn node_parser_enforces_mode_specific_fields_and_agent_rules() {
    let sandbox = parse_node_toml(
        RelDirPath::parse("Prototypes").unwrap(),
        r#"
schema_version = 1
id = "prototypes"
display_name = "Prototypes"
mode = "sandbox"
agent = "codex"
fallback_agents = ["claude"]
expires_at = "2027-01-15T00:00:00Z"
"#,
    )
    .expect("valid sandbox node");
    assert!(matches!(
        sandbox.mode(),
        DirectoryMode::Sandbox {
            expires_at: Some(_)
        }
    ));

    let contract = parse_node_toml(
        RelDirPath::parse("Source/Shared").unwrap(),
        r#"
schema_version = 1
id = "source/shared"
display_name = "Shared"
mode = "contract"
approver = "boss"
allowed_readers = ["source/game-core"]
public_api_globs = ["Public/**/*.h"]
"#,
    )
    .expect("agentless contract is valid");
    assert_eq!(contract.agent(), None);
    assert!(matches!(
        contract.mode(),
        DirectoryMode::Contract {
            approver: ContractApprover::Boss,
            ..
        }
    ));

    // Frozen cannot have an AI agent
    let frozen_with_agent = parse_node_toml(
        RelDirPath::parse("ThirdParty").unwrap(),
        r#"
schema_version = 1
id = "third-party"
display_name = "ThirdParty"
mode = "frozen"
agent = "agy"
"#,
    );
    assert!(matches!(
        frozen_with_agent,
        Err(NodeParseError::NodeInvariant {
            source: NodeError::AgentForbiddenOnFrozen { .. }
        })
    ));

    // Leaf cannot declare own_writable_globs
    let leaf_with_manager_field = parse_node_toml(
        RelDirPath::parse("Source/GameCore").unwrap(),
        r#"
schema_version = 1
id = "source/game-core"
display_name = "GameCore"
mode = "leaf"
agent = "agy"
own_writable_globs = ["CMakeLists.txt"]
"#,
    );
    assert_eq!(
        leaf_with_manager_field,
        Err(NodeParseError::UnexpectedFieldForMode {
            mode: "leaf",
            field: "own_writable_globs"
        })
    );
}

#[test]
fn node_parser_enforces_fallback_agent_invariants() {
    let bad_fallback = parse_node_toml(
        RelDirPath::parse("Source/GameCore").unwrap(),
        r#"
schema_version = 1
id = "source/game-core"
display_name = "GameCore"
mode = "leaf"
agent = "codex"
fallback_agents = ["codex"]
"#,
    );
    assert!(matches!(
        bad_fallback,
        Err(NodeParseError::NodeInvariant {
            source: NodeError::FallbackEqualsPrimaryAgent {
                agent: AgentKind::Codex,
                ..
            }
        })
    ));

    let agentless_contract_with_fallback = parse_node_toml(
        RelDirPath::parse("Source/Shared").unwrap(),
        r#"
schema_version = 1
id = "source/shared"
display_name = "Shared"
mode = "contract"
fallback_agents = ["codex"]
"#,
    );
    assert!(matches!(
        agentless_contract_with_fallback,
        Err(NodeParseError::NodeInvariant {
            source: NodeError::FallbackAgentsRequirePrimaryAgent { .. }
        })
    ));

    let agentless_sandbox_with_fallback = parse_node_toml(
        RelDirPath::parse("Prototypes").unwrap(),
        r#"
schema_version = 1
id = "prototypes"
display_name = "Prototypes"
mode = "sandbox"
fallback_agents = ["claude"]
"#,
    );
    assert!(matches!(
        agentless_sandbox_with_fallback,
        Err(NodeParseError::NodeInvariant {
            source: NodeError::FallbackAgentsRequirePrimaryAgent { .. }
        })
    ));
}

fn sample_agame_nodes() -> Vec<mellos_core::data::node::ManagedNode> {
    vec![
        node(
            "",
            r#"
schema_version = 1
id = "root"
display_name = "AGame"
mode = "manager"
agent = "agy"
own_writable_globs = ["CMakeLists.txt"]
"#,
        ),
        node(
            "Source",
            r#"
schema_version = 1
id = "source"
display_name = "Source"
mode = "manager"
agent = "claude"
own_writable_globs = ["CMakeLists.txt"]
"#,
        ),
        node(
            "Source/Shared",
            r#"
schema_version = 1
id = "source/shared"
display_name = "Shared"
mode = "contract"
approver = "boss"
allowed_readers = ["source/game-core"]
"#,
        ),
        node(
            "Source/GameCore",
            r#"
schema_version = 1
id = "source/game-core"
display_name = "GameCore"
mode = "leaf"
agent = "agy"
allowed_deps = ["source/shared"]
"#,
        ),
        node(
            "Prototypes",
            r#"
schema_version = 1
id = "prototypes"
display_name = "Prototypes"
mode = "sandbox"
agent = "codex"
"#,
        ),
    ]
}

#[test]
fn tree_topology_builds_valid_tree_and_transactional_reload_preserves_previous() {
    let nodes = sample_agame_nodes();
    let root = nodes[0].clone();
    let source = nodes[1].clone();
    let prototypes = nodes[4].clone();

    let valid_tree = TreeTopology::build(nodes).expect("valid AGame topology");
    assert_eq!(valid_tree.node_count(), 5);
    assert_eq!(
        valid_tree.parent_of(&NodeId::parse("source/game-core").unwrap()),
        Some(&NodeId::parse("source").unwrap())
    );

    let mut holder = TopologyHolder::new(valid_tree.clone());
    assert_eq!(
        TreeTopology::build(vec![source]),
        Err(TreeError::MissingRoot)
    );
    assert_eq!(holder.current(), &valid_tree);

    let next_tree = TreeTopology::build(vec![root, prototypes]).expect("valid prepared tree");
    let replaced = holder.commit(next_tree.clone());
    assert_eq!(replaced, valid_tree);
    assert_eq!(holder.current(), &next_tree);
}

#[test]
fn tree_topology_rejects_illegal_roots_non_manager_children_sandbox_deps_and_invading_globs() {
    let nodes = sample_agame_nodes();
    let (root, source, shared, game_core, prototypes) = (
        nodes[0].clone(),
        nodes[1].clone(),
        nodes[2].clone(),
        nodes[3].clone(),
        nodes[4].clone(),
    );

    let leaf_root = node(
        "",
        r#"
schema_version = 1
id = "root"
display_name = "AGame"
mode = "leaf"
agent = "agy"
"#,
    );
    assert!(matches!(
        TreeTopology::build(vec![leaf_root]),
        Err(TreeError::RootMustBeManager { .. })
    ));

    let child_under_leaf = node(
        "Source/GameCore/Combat",
        r#"
schema_version = 1
id = "source/game-core/combat"
display_name = "Combat"
mode = "leaf"
agent = "codex"
"#,
    );
    assert!(matches!(
        TreeTopology::build(vec![
            root.clone(),
            source.clone(),
            shared.clone(),
            game_core.clone(),
            child_under_leaf
        ]),
        Err(TreeError::ChildUnderNonManager {
            parent_mode: "leaf",
            ..
        })
    ));

    let child_under_sandbox = node(
        "Prototypes/Sub",
        r#"
schema_version = 1
id = "prototypes/sub"
display_name = "Sub"
mode = "leaf"
agent = "codex"
"#,
    );
    assert!(matches!(
        TreeTopology::build(vec![root.clone(), prototypes.clone(), child_under_sandbox]),
        Err(TreeError::ChildUnderNonManager {
            parent_mode: "sandbox",
            ..
        })
    ));

    let bad_dep_leaf = node(
        "Source/Rendering",
        r#"
schema_version = 1
id = "source/rendering"
display_name = "Rendering"
mode = "leaf"
agent = "codex"
allowed_deps = ["prototypes"]
"#,
    );
    assert!(matches!(
        TreeTopology::build(vec![root.clone(), source, prototypes, bad_dep_leaf]),
        Err(TreeError::FormalNodeDependsOnSandbox { .. })
    ));

    let invading_source = node(
        "Source",
        r#"
schema_version = 1
id = "source"
display_name = "Source"
mode = "manager"
agent = "claude"
own_writable_globs = ["GameCore/**/*.cpp"]
"#,
    );
    assert!(matches!(
        TreeTopology::build(vec![root, invading_source, shared, game_core]),
        Err(TreeError::ManagerGlobInvadesChild { .. })
    ));
}

#[test]
fn waivers_require_boss_approval_and_parser_rejects_forged_entries() {
    let now = TimestampMs::from_epoch_ms(1_000);
    let expires = TimestampMs::from_epoch_ms(5_000);

    let req = WaiverRequest::new(WaiverRequestParams {
        id: WaiverId::parse("wvr_01").unwrap(),
        node_id: NodeId::parse("source/game-core").unwrap(),
        rule: NonEmptyText::parse("contract_write").unwrap(),
        reason: NonEmptyText::parse("Urgent ABI fix").unwrap(),
        scope_files: vec![RelFilePath::parse("Source/Shared/Types.h").unwrap()],
        expires_at: expires,
        requested_at: now,
    })
    .expect("valid request");

    let manager_sender = SenderIdentity::manager(NodeId::parse("source").unwrap());
    let peer_sender = SenderIdentity::peer(NodeId::parse("source/rendering").unwrap());
    let system_sender = SenderIdentity::system(SystemEventKind::ScopeGateResult);
    let boss_sender = SenderIdentity::boss(BossTrigger::TriageApproval, None);

    assert_eq!(
        BossApprovalProof::issue_by_boss(&manager_sender, NonEmptyText::parse("ok").unwrap(), now),
        Err(WaiverError::BossAuthorityRequired)
    );
    assert_eq!(
        BossApprovalProof::issue_by_boss(&peer_sender, NonEmptyText::parse("ok").unwrap(), now),
        Err(WaiverError::BossAuthorityRequired)
    );
    assert_eq!(
        BossApprovalProof::issue_by_boss(&system_sender, NonEmptyText::parse("ok").unwrap(), now),
        Err(WaiverError::BossAuthorityRequired)
    );

    let proof = BossApprovalProof::issue_by_boss(
        &boss_sender,
        NonEmptyText::parse("Approved temporary bridge").unwrap(),
        TimestampMs::from_epoch_ms(2_000),
    )
    .expect("BOSS proof");

    let waiver = Waiver::approve(req, proof).expect("approved waiver");
    assert!(waiver.covers_file(
        &NodeId::parse("source/game-core").unwrap(),
        &RelFilePath::parse("Source/Shared/Types.h").unwrap(),
        TimestampMs::from_epoch_ms(4_999)
    ));
    assert!(!waiver.covers_file(
        &NodeId::parse("source/game-core").unwrap(),
        &RelFilePath::parse("Source/Shared/Types.h").unwrap(),
        TimestampMs::from_epoch_ms(5_000)
    ));

    let unapproved_toml = r#"
schema_version = 1

[[waivers]]
id = "wvr_fake"
node_id = "source/game-core"
rule = "contract_write"
reason = "Self approved"
scope_files = ["Source/Shared/Types.h"]
approved_by_boss = false
approved_at = "2026-12-19T00:00:00Z"
approval_rationale = "AI tried to self approve"
expires_at = "2026-12-26T00:00:00Z"
"#;
    assert!(matches!(
        parse_waivers_toml(unapproved_toml),
        Err(WaiverParseError::WaiverInvariant {
            source: WaiverError::BossAuthorityRequired,
            ..
        })
    ));

    let valid_toml = r#"
schema_version = 1

[[waivers]]
id = "wvr_01"
node_id = "source/game-core"
rule = "contract_write"
reason = "Header bridge"
scope_files = ["Source/Shared/Types.h"]
approved_by_boss = true
approved_at = "2026-12-19T00:00:00Z"
approval_rationale = "BOSS approved 7 day migration"
expires_at = "2026-12-26T00:00:00Z"
"#;
    let parsed = parse_waivers_toml(valid_toml).expect("valid waivers.toml");
    assert_eq!(parsed.len(), 1);
    assert_eq!(parsed[0].id().as_str(), "wvr_01");
}
