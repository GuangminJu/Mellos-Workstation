use std::num::NonZeroU8;

use mellos_core::data::identity::{BossTrigger, SenderIdentity};
use mellos_core::data::node::NodeId;
use mellos_core::data::paths::{RelDirPath, RelFilePath};
use mellos_core::data::project::{AsrProvider, TtsProvider, VoiceAnnouncePolicy, VoiceConfig};
use mellos_core::data::text::NonEmptyText;
use mellos_core::data::thought::{
    ParticipationMode, PulseColor, Thought, ThoughtCategory, ThoughtError, ThoughtId, ThoughtLevel,
    ThoughtParams, ThoughtStatus,
};
use mellos_core::data::timestamp::TimestampMs;
use mellos_core::data::tree::TreeTopology;
use mellos_core::data::work_order::{
    NewWorkOrderParams, OrderGroupId, OrderKind, OrderState, RejectionPayload,
    RejectionPayloadError, WorkOrder, WorkOrderId,
};
use mellos_core::parse::node_parser::parse_node_toml;
use mellos_core::rules::build_attribution::{
    BuildDiagnostic, DiagnosticSeverity, attribute_build_errors,
};
use mellos_core::rules::charter_compiler::{
    CharterInput, MAX_HANDOFF_LINES, compile_charter_brief,
};
use mellos_core::rules::pulse_routing::{
    SoftPauseDecision, compute_tree_pulses, evaluate_soft_pause, sync_recipients_on_boss_ruling,
};
use mellos_core::rules::voice_policy::{
    MAX_SPOKEN_SUMMARY_CHARS, VoiceDecision, VoiceEvent, VoicePriority, evaluate_voice_policy,
};
use mellos_core::rules::work_order_transition::{
    WorkOrderEvent, WorkOrderTransitionError, transition_work_order,
};

fn build_deep_tree() -> TreeTopology {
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
"#,
        )
        .unwrap(),
        parse_node_toml(
            RelDirPath::parse("Source/GameCore/Inventory").unwrap(),
            r#"
schema_version = 1
id = "source/game-core/inventory"
display_name = "Inventory"
mode = "unit"
agent = "codex"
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
        parse_node_toml(
            RelDirPath::parse("Prototypes").unwrap(),
            r#"
schema_version = 1
id = "prototypes"
display_name = "Prototypes"
mode = "sandbox"
agent = "codex"
"#,
        )
        .unwrap(),
    ];
    TreeTopology::build(nodes).unwrap()
}

#[test]
fn thought_rejects_empty_evidence() {
    let err = Thought::new(ThoughtParams {
        id: ThoughtId::parse("tht_empty_ev").unwrap(),
        node_id: NodeId::parse("source/game-core/inventory").unwrap(),
        level: ThoughtLevel::Yellow,
        category: ThoughtCategory::DesignTradeoff,
        summary: "Missing evidence should fail.".to_owned(),
        evidence: vec![],
        options: vec![],
        related_order_id: None,
        status: ThoughtStatus::Open,
        created_at: TimestampMs::from_epoch_ms(1_000),
    });
    assert_eq!(err, Err(ThoughtError::EmptyEvidence));
}

#[test]
fn pulse_routing_bubbles_child_alerts_to_collapsed_ancestors_and_computes_soft_pause() {
    let tree = build_deep_tree();
    let now = TimestampMs::from_epoch_ms(1_000);
    let inv_id = NodeId::parse("source/game-core/inventory").unwrap();
    let rend_id = NodeId::parse("source/rendering").unwrap();

    let red_thought = Thought::new(ThoughtParams {
        id: ThoughtId::parse("tht_red").unwrap(),
        node_id: inv_id.clone(),
        level: ThoughtLevel::Red,
        category: ThoughtCategory::GeneralityErosion,
        summary: "Third special-case weapon slot patch erodes generic modifier design.".to_owned(),
        evidence: vec![RelFilePath::parse("Source/GameCore/Inventory/Slot.cpp").unwrap()],
        options: vec![],
        related_order_id: None,
        status: ThoughtStatus::Open,
        created_at: now,
    })
    .unwrap();

    let yellow_thought = Thought::new(ThoughtParams {
        id: ThoughtId::parse("tht_yellow").unwrap(),
        node_id: rend_id.clone(),
        level: ThoughtLevel::Yellow,
        category: ThoughtCategory::DesignTradeoff,
        summary: "Shadow map cascade bias tradeoff needs quick check.".to_owned(),
        evidence: vec![RelFilePath::parse("Source/Rendering/Shadows.cpp").unwrap()],
        options: vec![],
        related_order_id: None,
        status: ThoughtStatus::Open,
        created_at: now,
    })
    .unwrap();

    let note_thought = Thought::new(ThoughtParams {
        id: ThoughtId::parse("tht_note").unwrap(),
        node_id: NodeId::parse("source").unwrap(),
        level: ThoughtLevel::Note,
        category: ThoughtCategory::ProgressNote,
        summary: "Aligned shared headers cleanly.".to_owned(),
        evidence: vec![RelFilePath::parse("Source/CMakeLists.txt").unwrap()],
        options: vec![],
        related_order_id: None,
        status: ThoughtStatus::Open,
        created_at: now,
    })
    .unwrap();

    let pulses = compute_tree_pulses(
        &tree,
        &[red_thought.clone(), yellow_thought.clone(), note_thought],
    );

    assert_eq!(pulses[&inv_id].own_color, PulseColor::Red);
    assert_eq!(pulses[&inv_id].effective_color, PulseColor::Red);

    // Parent manager GameCore has Green own_color but bubbles Red from Inventory
    let gc_id = NodeId::parse("source/game-core").unwrap();
    assert_eq!(pulses[&gc_id].own_color, PulseColor::Green);
    assert_eq!(pulses[&gc_id].effective_color, PulseColor::Red);
    assert_eq!(pulses[&gc_id].subtree_open_red, 1);

    // Source bubbles BOTH Red (from Inventory) and Yellow (from Rendering); Note does not color Source
    let source_id = NodeId::parse("source").unwrap();
    assert_eq!(pulses[&source_id].own_color, PulseColor::Green);
    assert_eq!(pulses[&source_id].effective_color, PulseColor::Red);
    assert_eq!(pulses[&source_id].subtree_open_red, 1);
    assert_eq!(pulses[&source_id].subtree_open_yellow, 1);

    // Root bubbles full subtree counts
    let root_id = NodeId::parse("root").unwrap();
    assert_eq!(pulses[&root_id].effective_color, PulseColor::Red);
    assert_eq!(pulses[&root_id].subtree_open_red, 1);
    assert_eq!(pulses[&root_id].subtree_open_yellow, 1);

    // Soft-Pause decisions under ParticipationMode
    assert!(matches!(
        evaluate_soft_pause(&red_thought, ParticipationMode::Lead, true),
        SoftPauseDecision::TriggerSoftPause { .. }
    ));
    assert_eq!(
        evaluate_soft_pause(&yellow_thought, ParticipationMode::Lead, true),
        SoftPauseDecision::NoPause
    );
    assert!(matches!(
        evaluate_soft_pause(&yellow_thought, ParticipationMode::CoCreate, true),
        SoftPauseDecision::TriggerSoftPause { .. }
    ));
    assert_eq!(
        evaluate_soft_pause(&yellow_thought, ParticipationMode::Focus, true),
        SoftPauseDecision::NoPause
    );

    // BOSS ruling sync recipients CC direct parent + peer order counterpart + common ancestor
    let peer_order = WorkOrder::open(NewWorkOrderParams {
        id: WorkOrderId::parse("ord_peer").unwrap(),
        group_id: Some(OrderGroupId::parse("grp_01").unwrap()),
        kind: OrderKind::PeerRequest,
        from_node: rend_id.clone(),
        to_node: inv_id.clone(),
        title: NonEmptyText::parse("Expose icon handle").unwrap(),
        intent: NonEmptyText::parse("Need icon handle on item DTO").unwrap(),
        acceptance_criteria: vec![NonEmptyText::parse("No circular dep").unwrap()],
        created_at: now,
    })
    .unwrap();

    let sync = sync_recipients_on_boss_ruling(&tree, &inv_id, Some(&peer_order));
    assert_eq!(sync.primary_target, inv_id);
    assert!(sync.cc_recipients.contains(&gc_id)); // direct parent
    assert!(sync.cc_recipients.contains(&rend_id)); // peer counterpart
    assert!(sync.cc_recipients.contains(&source_id)); // common ancestor
    assert!(!sync.cc_recipients.contains(&inv_id)); // never CCs primary target
}

#[test]
fn rejection_payload_rejects_any_empty_field_and_transitions_accept_structured_rejection() {
    assert_eq!(
        RejectionPayload::parse("   ", "alt", "tradeoff"),
        Err(RejectionPayloadError::EmptyViolatedRule)
    );
    assert_eq!(
        RejectionPayload::parse("rule", "", "tradeoff"),
        Err(RejectionPayloadError::EmptyAlternative)
    );
    assert_eq!(
        RejectionPayload::parse("rule", "alt", "\t"),
        Err(RejectionPayloadError::EmptyTradeoff)
    );

    let from = NodeId::parse("source").unwrap();
    let to = NodeId::parse("source/game-core").unwrap();
    let max_rounds = NonZeroU8::new(2).unwrap();
    let order = WorkOrder::open(NewWorkOrderParams {
        id: WorkOrderId::parse("ord_12").unwrap(),
        group_id: Some(OrderGroupId::parse("grp_attr_v2").unwrap()),
        kind: OrderKind::Delegation,
        from_node: from,
        to_node: to.clone(),
        title: NonEmptyText::parse("Add weapon slot patch").unwrap(),
        intent: NonEmptyText::parse("Quick ship slot 3").unwrap(),
        acceptance_criteria: vec![NonEmptyText::parse("Slot 3 equips").unwrap()],
        created_at: TimestampMs::from_epoch_ms(1_000),
    })
    .unwrap();

    assert!(matches!(
        transition_work_order(
            &order,
            WorkOrderEvent::Complete {
                by: to.clone(),
                summary: NonEmptyText::parse("done").unwrap(),
                verification_notes: NonEmptyText::parse("tests").unwrap(),
                at: TimestampMs::from_epoch_ms(2_000),
            },
            max_rounds
        ),
        Err(WorkOrderTransitionError::CannotCompleteBeforeAccept { .. })
    ));

    let payload = RejectionPayload::parse(
        "CHARTER §4 generality erosion",
        "Introduce AttributeModifier registry",
        "+1 round now, prevents recurring hacks",
    )
    .unwrap();
    let rejected = transition_work_order(
        &order,
        WorkOrderEvent::Reject {
            by: to,
            payload,
            at: TimestampMs::from_epoch_ms(2_500),
        },
        max_rounds,
    )
    .unwrap();
    assert!(matches!(
        rejected.updated.state(),
        OrderState::Rejected { .. }
    ));
}

#[test]
fn work_order_counter_cap_auto_escalates_and_requires_boss_to_supersede() {
    let from = NodeId::parse("source").unwrap();
    let to = NodeId::parse("source/game-core").unwrap();
    let max_rounds = NonZeroU8::new(2).unwrap();

    let order = WorkOrder::open(NewWorkOrderParams {
        id: WorkOrderId::parse("ord_13").unwrap(),
        group_id: None,
        kind: OrderKind::Delegation,
        from_node: from.clone(),
        to_node: to.clone(),
        title: NonEmptyText::parse("Add weapon slot patch").unwrap(),
        intent: NonEmptyText::parse("Quick ship slot 3").unwrap(),
        acceptance_criteria: vec![NonEmptyText::parse("Slot 3 equips").unwrap()],
        created_at: TimestampMs::from_epoch_ms(1_000),
    })
    .unwrap();

    let r1 = transition_work_order(
        &order,
        WorkOrderEvent::Counter {
            by: to.clone(),
            proposal: NonEmptyText::parse("Extract modifier trait").unwrap(),
            at: TimestampMs::from_epoch_ms(2_000),
        },
        max_rounds,
    )
    .unwrap();
    assert!(!r1.auto_escalated);
    assert_eq!(r1.updated.round_count(), 1);

    let r2 = transition_work_order(
        &r1.updated,
        WorkOrderEvent::Counter {
            by: from.clone(),
            proposal: NonEmptyText::parse("Keep patch for milestone").unwrap(),
            at: TimestampMs::from_epoch_ms(3_000),
        },
        max_rounds,
    )
    .unwrap();
    assert!(!r2.auto_escalated);

    let r3 = transition_work_order(
        &r2.updated,
        WorkOrderEvent::Counter {
            by: to,
            proposal: NonEmptyText::parse("Third patch breaks generality").unwrap(),
            at: TimestampMs::from_epoch_ms(4_000),
        },
        max_rounds,
    )
    .unwrap();
    assert!(r3.auto_escalated);
    assert_eq!(r3.updated.state().kind_name(), "escalated");
    assert!(matches!(
        r3.updated.state(),
        OrderState::EscalatedToBoss { .. }
    ));
    let state_json = serde_json::to_string(r3.updated.state()).unwrap();
    assert!(state_json.contains("\"state\":\"escalated\""));

    assert_eq!(
        transition_work_order(
            &r3.updated,
            WorkOrderEvent::SupersededByBoss {
                sender: SenderIdentity::manager(from),
                ruling_summary: NonEmptyText::parse("spoof").unwrap(),
                at: TimestampMs::from_epoch_ms(5_000),
            },
            max_rounds
        ),
        Err(WorkOrderTransitionError::BossAuthorityRequired)
    );

    let ruled = transition_work_order(
        &r3.updated,
        WorkOrderEvent::SupersededByBoss {
            sender: SenderIdentity::boss(BossTrigger::ConflictRuling, None),
            ruling_summary: NonEmptyText::parse("Extract generic modifier; +1 round approved")
                .unwrap(),
            at: TimestampMs::from_epoch_ms(5_000),
        },
        max_rounds,
    )
    .unwrap();
    assert!(matches!(
        ruled.updated.state(),
        OrderState::SupersededByBoss { .. }
    ));
    assert!(ruled.updated.state().is_terminal());
}

#[test]
fn charter_compiler_produces_structured_brief_and_clamps_handoff() {
    let tree = build_deep_tree();
    let inv_id = NodeId::parse("source/game-core/inventory").unwrap();
    let long_handoff = (1..=15)
        .map(|i| format!("Line {i}: state detail"))
        .collect::<Vec<_>>()
        .join("\n");

    let brief = compile_charter_brief(
        &tree,
        &CharterInput {
            project_name: NonEmptyText::parse("AGame").unwrap(),
            node_id: inv_id.clone(),
            global_standards: "Parse at boundary. Valid by construction.".to_owned(),
            ancestor_charters: vec![(
                NodeId::parse("source").unwrap(),
                "Keep Source modules acyclic.".to_owned(),
            )],
            node_charter: "Own item bags and equipment cleanly.".to_owned(),
            recent_decisions: vec!["D-08: Generic modifier approved by BOSS.".to_owned()],
            handoff_summary: Some(long_handoff),
            external_git_diff_summary: Some(
                "2 files changed in Source/GameCore/Inventory".to_owned(),
            ),
            mellos_command: "\"C:/Mellos/mellos.exe\"".to_owned(),
            boss: mellos_core::data::boss_profile::BossProfile {
                language: Some(mellos_core::data::language::BossLanguage::SimplifiedChinese),
                familiarity: Some(
                    mellos_core::data::boss_profile::BossFamiliarity::from_percent(0).unwrap(),
                ),
            },
        },
    )
    .expect("compiled brief");

    assert!(brief.markdown.contains("Four-Level Identity Discipline"));
    assert!(
        brief
            .markdown
            .contains("Anti-Demo, Anti-Hardcode & Anti-Generality-Erosion")
    );
    assert!(brief.markdown.contains("Parse at boundary"));
    assert!(brief.markdown.contains("Keep Source modules acyclic"));
    assert!(brief.markdown.contains("Line 10: state detail"));
    assert!(!brief.markdown.contains("Line 11: state detail"));
    assert!(
        brief
            .markdown
            .contains(&format!("<= {MAX_HANDOFF_LINES} lines"))
    );
    assert!(brief.markdown.contains("`\"C:/Mellos/mellos.exe\" tools`"));
    assert!(
        brief
            .markdown
            .contains("The BOSS's language is Simplified Chinese")
    );
    assert!(brief.markdown.contains("know about 0% of this project"));
    assert!(
        brief
            .markdown
            .contains("Cold-Start External Git Diff Summary")
    );
}

#[test]
fn voice_policy_respects_participation_strips_raw_code_and_bounds_length() {
    let cfg = VoiceConfig {
        enabled: true,
        announce_policy: VoiceAnnouncePolicy::RedAndWatched,
        tts_provider: TtsProvider::WinRt,
        tts_http: None,
        asr_provider: AsrProvider::None,
        asr_http: None,
        ptt_hotkey: NonEmptyText::parse("Alt+Space").unwrap(),
    };
    let inv_id = NodeId::parse("source/game-core/inventory").unwrap();

    // Note is always silent
    assert_eq!(
        evaluate_voice_policy(
            &cfg,
            ParticipationMode::CoCreate,
            &VoiceEvent::ThoughtPosted {
                node_id: inv_id.clone(),
                display_name: NonEmptyText::parse("Inventory").unwrap(),
                level: ThoughtLevel::Note,
                summary: NonEmptyText::parse("Just a progress note").unwrap(),
                node_watched: true,
            }
        ),
        VoiceDecision::Silent
    );

    // Unwatched Yellow is silent under RedAndWatched
    assert_eq!(
        evaluate_voice_policy(
            &cfg,
            ParticipationMode::Lead,
            &VoiceEvent::ThoughtPosted {
                node_id: inv_id.clone(),
                display_name: NonEmptyText::parse("Inventory").unwrap(),
                level: ThoughtLevel::Yellow,
                summary: NonEmptyText::parse("Design tradeoff").unwrap(),
                node_watched: false,
            }
        ),
        VoiceDecision::Silent
    );

    // Watched Yellow speaks in Lead, silent in Focus
    assert!(matches!(
        evaluate_voice_policy(
            &cfg,
            ParticipationMode::Lead,
            &VoiceEvent::ThoughtPosted {
                node_id: inv_id.clone(),
                display_name: NonEmptyText::parse("Inventory").unwrap(),
                level: ThoughtLevel::Yellow,
                summary: NonEmptyText::parse("Design tradeoff").unwrap(),
                node_watched: true,
            }
        ),
        VoiceDecision::Speak {
            priority: VoicePriority::WatchedYellow,
            ..
        }
    ));
    assert_eq!(
        evaluate_voice_policy(
            &cfg,
            ParticipationMode::Focus,
            &VoiceEvent::ThoughtPosted {
                node_id: inv_id.clone(),
                display_name: NonEmptyText::parse("Inventory").unwrap(),
                level: ThoughtLevel::Yellow,
                summary: NonEmptyText::parse("Design tradeoff").unwrap(),
                node_watched: true,
            }
        ),
        VoiceDecision::Silent
    );

    // Red strips raw code snippets and enforces max length
    let long_code_summary = format!(
        "Patching `fn equip(bag: &mut Bag) {{ panic!() }}` across Source/GameCore/Inventory; {}",
        "a".repeat(200)
    );
    let decision = evaluate_voice_policy(
        &cfg,
        ParticipationMode::Focus,
        &VoiceEvent::ThoughtPosted {
            node_id: inv_id,
            display_name: NonEmptyText::parse("Inventory").unwrap(),
            level: ThoughtLevel::Red,
            summary: NonEmptyText::parse(&long_code_summary).unwrap(),
            node_watched: false,
        },
    );
    match decision {
        VoiceDecision::Speak {
            priority,
            spoken_text,
            ..
        } => {
            assert_eq!(priority, VoicePriority::Red);
            assert!(spoken_text.as_str().starts_with("Inventory red alert:"));
            assert!(!spoken_text.as_str().contains("fn equip"));
            assert!(!spoken_text.as_str().contains('{'));
            assert!(spoken_text.as_str().chars().count() <= MAX_SPOKEN_SUMMARY_CHARS);
        }
        VoiceDecision::Silent => panic!("Red alert must speak"),
    }
}

#[test]
fn build_attribution_separates_self_contract_cross_node_and_sandbox_errors() {
    let tree = build_deep_tree();
    let inv_id = NodeId::parse("source/game-core/inventory").unwrap();

    let diagnostics = vec![
        BuildDiagnostic {
            file: RelFilePath::parse("Source/GameCore/Inventory/Slot.cpp").unwrap(),
            line: Some(42),
            column: Some(10),
            severity: DiagnosticSeverity::Error,
            message: NonEmptyText::parse("missing semicolon").unwrap(),
        },
        BuildDiagnostic {
            file: RelFilePath::parse("Source/Shared/Attributes.h").unwrap(),
            line: Some(12),
            column: None,
            severity: DiagnosticSeverity::Error,
            message: NonEmptyText::parse("signature mismatch").unwrap(),
        },
        BuildDiagnostic {
            file: RelFilePath::parse("Source/Rendering/Hud.cpp").unwrap(),
            line: Some(88),
            column: None,
            severity: DiagnosticSeverity::Error,
            message: NonEmptyText::parse("unknown member on ItemDto").unwrap(),
        },
        BuildDiagnostic {
            file: RelFilePath::parse("Prototypes/PhysicsTest.cpp").unwrap(),
            line: Some(5),
            column: None,
            severity: DiagnosticSeverity::Error,
            message: NonEmptyText::parse("leaked prototype reference").unwrap(),
        },
    ];

    let report = attribute_build_errors(&tree, &inv_id, &diagnostics);
    assert_eq!(report.self_errors.len(), 1);
    assert_eq!(report.contract_breakages.len(), 1);
    assert_eq!(report.cross_node_breakages.len(), 1);
    assert_eq!(report.sandbox_leaks.len(), 1);
    assert!(report.has_cross_node_impact());
    assert_eq!(report.total_diagnostics(), 4);
    assert_eq!(
        report.affected_external_nodes(),
        vec![
            NodeId::parse("prototypes").unwrap(),
            NodeId::parse("source/rendering").unwrap(),
            NodeId::parse("source/shared").unwrap(),
        ]
    );
}
