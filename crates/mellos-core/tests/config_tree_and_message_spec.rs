use mellos_core::data::identity::Envelope;
use mellos_core::data::language::BossLanguage;
use mellos_core::data::message::{
    Message, MessageContent, MessageDirection, MessageError, MessageId,
};
use mellos_core::data::node::{ManagedNode, NodeId, UnitRole};
use mellos_core::data::paths::{AUDITOR_REL_DIR, PathError, RelDirPath};
use mellos_core::data::text::NonEmptyText;
use mellos_core::data::timestamp::TimestampMs;
use mellos_core::data::tree::{TreeError, TreeTopology};
use mellos_core::parse::node_parser::{NodeParseError, parse_node_toml};
use mellos_core::parse::project_parser::{
    ProjectParseError, parse_project_toml, render_project_toml,
};
use mellos_core::rules::charter_compiler::{BriefError, BriefInput, compile_session_brief};
use mellos_core::rules::path_ownership::resolve_dir_owner;

fn unit(dir: &str, id: &str) -> ManagedNode {
    let text = format!(
        "schema_version = 1\nid = \"{id}\"\ndisplay_name = \"Unit {id}\"\nagent = \"claude\"\n"
    );
    parse_node_toml(RelDirPath::parse(dir).unwrap(), &text).unwrap()
}

#[test]
fn only_the_root_is_listed_in_the_codex_app_unless_the_unit_file_says_otherwise() {
    use mellos_core::data::node::CodexAppListing;
    use mellos_core::parse::node_parser::render_node_toml;

    assert_eq!(
        unit("", "root").codex_app_listing(),
        CodexAppListing::Listed
    );
    let sim = unit("Source/Sim", "sim");
    assert_eq!(sim.codex_app_listing(), CodexAppListing::Unlisted);
    assert!(!render_node_toml(&sim).contains("listed_in_codex_app"));

    let listed = sim.with_codex_app_listing(CodexAppListing::Listed);
    let saved = render_node_toml(&listed);
    assert!(saved.contains("listed_in_codex_app = true"), "{saved}");
    assert_eq!(
        parse_node_toml(RelDirPath::parse("Source/Sim").unwrap(), &saved).unwrap(),
        listed
    );
}

#[test]
fn unit_model_round_trips_in_node_toml_and_rejects_flag_injection_or_control_chars() {
    use mellos_core::data::node::{ModelName, ModelNameError};
    use mellos_core::parse::node_parser::render_node_toml;

    assert_eq!(ModelName::parse("   "), Err(ModelNameError::Empty));
    assert_eq!(
        ModelName::parse("--dangerously-skip-permissions"),
        Err(ModelNameError::StartsWithDash)
    );
    assert_eq!(
        ModelName::parse("sonnet\n--other"),
        Err(ModelNameError::ControlChar)
    );
    assert!(matches!(
        ModelName::parse(&"a".repeat(200)),
        Err(ModelNameError::TooLong { .. })
    ));

    let base = unit("Source/Sim", "sim");
    assert_eq!(base.model(), None);
    assert!(!render_node_toml(&base).contains("model ="));

    let model = ModelName::parse("gemini-4-carbon-medium").unwrap();
    let overridden = base.with_model(Some(model.clone()));
    let saved = render_node_toml(&overridden);
    assert!(
        saved.contains("model = \"gemini-4-carbon-medium\""),
        "{saved}"
    );
    assert_eq!(
        parse_node_toml(RelDirPath::parse("Source/Sim").unwrap(), &saved).unwrap(),
        overridden
    );

    let invalid = parse_node_toml(
        RelDirPath::root(),
        "schema_version = 1\nid = \"root\"\ndisplay_name = \"Root\"\nagent = \"agy\"\nmodel = \"--bad\"\n",
    );
    assert!(matches!(invalid, Err(NodeParseError::InvalidModel { .. })));
}

fn id(raw: &str) -> NodeId {
    NodeId::parse(raw).unwrap()
}

/// root -> sim (Source/Sim) -> physics (Source/Sim/Physics), root -> ui (Source/UI).
fn sample_tree() -> TreeTopology {
    TreeTopology::build(vec![
        unit("", "root"),
        unit("Source/Sim", "sim"),
        unit("Source/Sim/Physics", "physics"),
        unit("Source/UI", "ui"),
    ])
    .unwrap()
}

fn content(body: &str) -> MessageContent {
    MessageContent {
        id: MessageId::parse("msg_1").unwrap(),
        body: NonEmptyText::parse(body).unwrap(),
        created_at: TimestampMs::from_epoch_ms(1_700_000_000_000),
    }
}

#[test]
fn config_files_parse_to_the_documented_keys_and_reject_any_other_key_by_name() {
    let project = parse_project_toml("schema_version = 1\nname = \"GTA7\"\n").unwrap();
    assert_eq!(project.name.as_str(), "GTA7");

    let node = unit("Source/Sim", "sim");
    assert_eq!(node.agent().as_str(), "claude");

    let with_section = parse_project_toml(
        "schema_version = 1\nname = \"GTA7\"\n\n[git]\ndefault_mode = \"single_worktree\"\n",
    );
    let Err(ProjectParseError::Toml { detail }) = with_section else {
        panic!("a [git] section must be rejected, got {with_section:?}");
    };
    assert!(detail.contains("`git`"), "{detail}");

    let with_key = parse_node_toml(
        RelDirPath::root(),
        "schema_version = 1\nid = \"root\"\ndisplay_name = \"Root\"\nagent = \"codex\"\nmode = \"unit\"\n",
    );
    let Err(NodeParseError::Toml { detail }) = with_key else {
        panic!("a mode key must be rejected, got {with_key:?}");
    };
    assert!(detail.contains("`mode`"), "{detail}");

    let without_agent = parse_node_toml(
        RelDirPath::root(),
        "schema_version = 1\nid = \"root\"\ndisplay_name = \"Root\"\n",
    );
    let Err(NodeParseError::Toml { detail }) = without_agent else {
        panic!("a unit without an agent must be rejected, got {without_agent:?}");
    };
    assert!(detail.contains("`agent`"), "{detail}");
}

#[test]
fn a_unit_reports_to_the_nearest_unit_above_its_directory() {
    let tree = sample_tree();
    assert_eq!(tree.root_id(), &id("root"));
    assert_eq!(tree.parent_of(&id("physics")), Some(&id("sim")));
    assert_eq!(tree.parent_of(&id("sim")), Some(&id("root")));
    assert_eq!(tree.children_of(&id("root")), [id("sim"), id("ui")]);
    assert_eq!(tree.ancestors_of(&id("physics")), [id("sim"), id("root")]);

    assert_eq!(
        TreeTopology::build(vec![unit("Source/Sim", "sim")]),
        Err(TreeError::MissingRoot)
    );
    assert_eq!(
        TreeTopology::build(vec![unit("", "root"), unit("Source", "root")]),
        Err(TreeError::DuplicateNodeId { id: id("root") })
    );
}

#[test]
fn a_message_goes_only_to_the_direct_superior_a_direct_subordinate_or_a_peer() {
    let tree = sample_tree();

    let up = Message::to_superior(&tree, &id("physics"), content("done")).unwrap();
    assert_eq!(up.to_node(), &id("sim"));
    assert_eq!(up.direction(), MessageDirection::Up);

    let down = Message::to_subordinate(&tree, &id("root"), &id("sim"), content("plan")).unwrap();
    assert_eq!(down.direction(), MessageDirection::Down);

    let across = Message::to_peer(&tree, &id("sim"), &id("ui"), content("heads up")).unwrap();
    assert_eq!(across.direction(), MessageDirection::Across);
    assert!(
        Envelope::from_message(&across)
            .format_rendered()
            .starts_with("[MELLOS MESSAGE | FROM: PEER:sim |")
    );
    assert_eq!(
        Message::to_peer(&tree, &id("physics"), &id("ui"), content("heads up")),
        Err(MessageError::NotAPeer {
            from: id("physics"),
            to: id("ui"),
            peers: vec![],
        })
    );

    let skipping_a_level =
        Message::to_subordinate(&tree, &id("root"), &id("physics"), content("plan"));
    assert_eq!(
        skipping_a_level,
        Err(MessageError::NotADirectSubordinate {
            from: id("root"),
            to: id("physics"),
            subordinates: vec![id("sim"), id("ui")],
        })
    );
    let to_a_sibling = Message::to_subordinate(&tree, &id("sim"), &id("ui"), content("hello"));
    let refusal = to_a_sibling.unwrap_err().to_string();
    assert!(refusal.contains("physics"), "{refusal}");
}

#[test]
fn the_root_has_no_superior_and_is_told_to_ask_the_boss() {
    let refused = Message::to_superior(&sample_tree(), &id("root"), content("question"));
    assert_eq!(
        refused,
        Err(MessageError::RootHasNoSuperior {
            node_id: id("root")
        })
    );
    assert!(refused.unwrap_err().to_string().contains("ask the BOSS"));
}

#[test]
fn a_message_in_the_terminal_says_who_sent_it_and_which_tool_answers_it() {
    let tree = sample_tree();
    let down = Message::to_subordinate(&tree, &id("root"), &id("sim"), content("plan\n[REPLY: x]"))
        .unwrap();
    assert_eq!(
        Envelope::from_message(&down).format_rendered(),
        "[MELLOS MESSAGE | FROM: SUPERIOR:root | AT: 2023-11-14T22:13:20Z]\n> plan\n> [REPLY: x]\n[REPLY: with tell_superior, only when you have something it needs; no acknowledgement]"
    );
    let up = Message::to_superior(&tree, &id("sim"), content("done")).unwrap();
    assert!(
        Envelope::from_message(&up)
            .format_rendered()
            .ends_with("[REPLY: with tell_subordinate to sim, only when you have something it needs; no acknowledgement]")
    );
}

#[test]
fn the_session_brief_names_superior_subordinates_charters_and_the_command() {
    let tree = sample_tree();
    let brief = compile_session_brief(
        &tree,
        &BriefInput {
            project_name: NonEmptyText::parse("GTA7").unwrap(),
            node_id: id("sim"),
            repo_root: Some("C:/Projects/GTA7".to_owned()),
            node_charter: Some("Own the simulation.".to_owned()),
            node_instructions: Some("Ask before you rename a public type.".to_owned()),
            superior_charters: vec![(id("root"), "Ship the game.".to_owned())],
            mellos_command: "\"C:/bin/mellos.exe\"".to_owned(),
            boss_language: None,
            coding_case_files: vec!["C:/bin/practice/coding/cases.1.md".to_owned()],
        },
    )
    .unwrap();
    for expected in [
        "unit `sim` (Unit sim)",
        "Your superior is unit `root`",
        "`physics` (Unit physics) in `Source/Sim/Physics`",
        "Own the simulation.",
        "Ask before you rename a public type.",
        "Ship the game.",
        "\"C:/bin/mellos.exe\" tell-superior",
        "\"C:/bin/mellos.exe\" tell-subordinate",
        "Your peers, the other units under your superior, are: `ui` (Unit ui) in `Source/UI`.",
        "\"C:/bin/mellos.exe\" tell-peer",
        "emergency stop",
        "- `C:/bin/practice/coding/cases.1.md`",
        "`\"C:/bin/mellos.exe\" map read`",
        "A superior changes values anywhere below it directly",
        "Your time is limited and it is yours",
        "**Cure the cause.**",
        "**Talk like a person.**",
    ] {
        assert!(
            brief.contains(expected),
            "missing '{expected}' in:\n{brief}"
        );
    }

    let root_brief = compile_session_brief(
        &tree,
        &BriefInput {
            project_name: NonEmptyText::parse("GTA7").unwrap(),
            node_id: id("root"),
            repo_root: None,
            node_charter: None,
            node_instructions: None,
            superior_charters: Vec::new(),
            mellos_command: "mellos".to_owned(),
            boss_language: Some(BossLanguage::SimplifiedChinese),
            coding_case_files: Vec::new(),
        },
    )
    .unwrap();
    assert!(root_brief.contains("Your superior is the BOSS"));
    assert!(root_brief.contains("Keep your working communication in English:"));
    assert!(!root_brief.contains("tell-superior"));
    assert!(!root_brief.contains("Mellos Coding"));

    let leaf_brief = compile_session_brief(
        &tree,
        &BriefInput {
            project_name: NonEmptyText::parse("GTA7").unwrap(),
            node_id: id("physics"),
            repo_root: None,
            node_charter: None,
            node_instructions: None,
            superior_charters: Vec::new(),
            mellos_command: "mellos".to_owned(),
            boss_language: None,
            coding_case_files: Vec::new(),
        },
    )
    .unwrap();
    assert!(leaf_brief.contains("You have no subordinates."));
    assert!(!leaf_brief.contains("tell-subordinate"));
    assert!(!leaf_brief.contains("read-screen"));

    assert_eq!(
        compile_session_brief(
            &tree,
            &BriefInput {
                project_name: NonEmptyText::parse("GTA7").unwrap(),
                node_id: id("missing"),
                repo_root: None,
                node_charter: None,
                node_instructions: None,
                superior_charters: Vec::new(),
                mellos_command: "mellos".to_owned(),
                boss_language: None,
                coding_case_files: Vec::new(),
            },
        ),
        Err(BriefError::NodeNotFound {
            node_id: id("missing")
        })
    );
}

#[test]
fn the_session_brief_allows_explicitly_requested_non_english_deliverables() {
    let tree = sample_tree();
    let zh_brief = compile_session_brief(
        &tree,
        &BriefInput {
            project_name: NonEmptyText::parse("GTA7").unwrap(),
            node_id: id("root"),
            repo_root: None,
            node_charter: None,
            node_instructions: None,
            superior_charters: Vec::new(),
            mellos_command: "mellos".to_owned(),
            boss_language: Some(BossLanguage::SimplifiedChinese),
            coding_case_files: Vec::new(),
        },
    )
    .unwrap();
    assert!(zh_brief.contains("Keep your working communication in English:"));
    assert!(zh_brief.contains(
        "Mellos automatically translates these between English and Simplified Chinese (简体中文)"
    ));
    assert!(zh_brief.contains(
        "do not translate your replies or internal communication into Simplified Chinese (简体中文)"
    ));
    assert!(zh_brief.contains("write that artifact in the requested language"));
    assert!(!zh_brief.contains("Work strictly in English."));
    assert!(!zh_brief.contains("Write everything a person reads in Simplified Chinese"));
}

#[test]
fn tree_and_dir_owner_resolution_match_directories_case_insensitively() {
    let dup = TreeTopology::build(vec![
        unit("", "root"),
        unit("Source/Sim", "sim"),
        unit("source/sim", "sim-dup"),
    ]);
    assert_eq!(
        dup,
        Err(TreeError::DuplicateDirectoryPath {
            dir: RelDirPath::parse("source/sim").unwrap()
        })
    );

    let tree = TreeTopology::build(vec![
        unit("", "root"),
        unit("Source/Sim", "sim"),
        unit("source/sim/Physics", "physics"),
    ])
    .unwrap();
    assert_eq!(tree.parent_of(&id("physics")), Some(&id("sim")));
    assert_eq!(
        tree.get_by_dir(&RelDirPath::parse("SOURCE/SIM").unwrap())
            .map(ManagedNode::id),
        Some(&id("sim"))
    );

    let exact = resolve_dir_owner(&tree, &RelDirPath::parse("source/sim").unwrap());
    assert_eq!(exact.owner_id, id("sim"));
    assert_eq!(exact.owner_dir.as_str(), "Source/Sim");

    let nested = resolve_dir_owner(&tree, &RelDirPath::parse("SOURCE/SIM/Other/Sub").unwrap());
    assert_eq!(nested.owner_id, id("sim"));
    assert_eq!(nested.owner_dir.as_str(), "Source/Sim");

    let root_owned = resolve_dir_owner(&tree, &RelDirPath::parse("Docs/Guides").unwrap());
    assert_eq!(root_owned.owner_id, id("root"));
    assert!(root_owned.owner_dir.is_root());
}

#[test]
fn project_and_node_parsers_roundtrip_and_report_schema_and_field_errors() {
    let project = parse_project_toml("schema_version = 1\nname = \"GTA7\"\n").unwrap();
    let rendered = render_project_toml(&project);
    assert_eq!(parse_project_toml(&rendered).unwrap(), project);

    assert_eq!(
        parse_project_toml("schema_version = 2\nname = \"GTA7\"\n"),
        Err(ProjectParseError::UnsupportedSchemaVersion { version: 2 })
    );
    assert_eq!(
        parse_project_toml("schema_version = 1\nname = \"   \"\n"),
        Err(ProjectParseError::EmptyProjectName)
    );

    assert_eq!(
        parse_node_toml(
            RelDirPath::root(),
            "schema_version = 9\nid = \"root\"\ndisplay_name = \"Root\"\nagent = \"claude\"\n",
        ),
        Err(NodeParseError::UnsupportedSchemaVersion { version: 9 })
    );
    assert_eq!(
        parse_node_toml(
            RelDirPath::root(),
            "schema_version = 1\nid = \"root\"\ndisplay_name = \"  \"\nagent = \"claude\"\n",
        ),
        Err(NodeParseError::EmptyDisplayName)
    );
    assert!(matches!(
        parse_node_toml(
            RelDirPath::root(),
            "schema_version = 1\nid = \"Bad/ID\"\ndisplay_name = \"Root\"\nagent = \"claude\"\n",
        ),
        Err(NodeParseError::InvalidNodeId { .. })
    ));
    assert!(matches!(
        parse_node_toml(
            RelDirPath::root(),
            "schema_version = 1\nid = \"root\"\ndisplay_name = \"Root\"\nagent = \"Bad Agent\"\n",
        ),
        Err(NodeParseError::InvalidAgent { .. })
    ));
}

fn sample_tree_with_auditor() -> TreeTopology {
    let auditor_node = parse_node_toml(
        RelDirPath::auditor(),
        "schema_version = 1\nid = \"auditor\"\ndisplay_name = \"Auditor\"\nagent = \"agy\"\n",
    )
    .unwrap();
    TreeTopology::build(vec![
        unit("", "root"),
        unit("Source/Sim", "sim"),
        unit("Source/Sim/Physics", "physics"),
        unit("Source/UI", "ui"),
        auditor_node,
    ])
    .unwrap()
}

#[test]
fn auditor_unit_lives_outside_hierarchy_and_directory_ownership() {
    assert_eq!(
        RelDirPath::parse(AUDITOR_REL_DIR),
        Err(PathError::ReservedControlDir {
            segment: ".mellos".to_owned(),
        })
    );
    let auditor_dir = RelDirPath::auditor();
    assert!(auditor_dir.is_auditor());
    assert_eq!(auditor_dir.as_str(), ".mellos/auditor");

    let tree = sample_tree_with_auditor();
    let auditor = tree.auditor().expect("auditor node");
    assert_eq!(auditor.role(), UnitRole::Auditor);
    assert!(auditor.is_auditor());

    assert_eq!(tree.auditor_id(), Some(&id("auditor")));
    assert!(tree.is_auditor(&id("auditor")));
    assert!(!tree.is_auditor(&id("root")));
    assert_eq!(tree.parent_of(&id("auditor")), None);
    assert_eq!(tree.children_of(&id("auditor")), &[]);
    assert_eq!(tree.peers_of(&id("auditor")), &[]);
    assert_eq!(tree.ancestors_of(&id("auditor")), Vec::<NodeId>::new());
    assert_eq!(tree.children_of(&id("root")), [id("sim"), id("ui")]);
    assert_eq!(tree.peers_of(&id("sim")), [id("ui")]);
    assert_eq!(
        resolve_dir_owner(&tree, &RelDirPath::parse("Source/Sim/Physics").unwrap()).owner_id,
        id("physics")
    );
    assert_eq!(
        resolve_dir_owner(&tree, &RelDirPath::root()).owner_id,
        id("root")
    );
}

#[test]
fn auditor_sends_one_way_corrections_and_rejects_incoming_unit_messages() {
    let tree = sample_tree_with_auditor();

    let to_root = Message::from_auditor(
        &tree,
        &id("auditor"),
        &id("root"),
        content("Fix the charter drift"),
    )
    .unwrap();
    assert_eq!(to_root.direction(), MessageDirection::Audit);
    assert_eq!(to_root.to_node(), &id("root"));
    let rendered = Envelope::from_message(&to_root).format_rendered();
    assert!(
        rendered.starts_with("[MELLOS MESSAGE | FROM: AUDITOR:auditor |"),
        "{rendered}"
    );
    assert!(
        rendered.contains("the auditor does not accept replies from units"),
        "{rendered}"
    );

    let to_physics = Message::from_auditor(
        &tree,
        &id("auditor"),
        &id("physics"),
        content("Run tests first"),
    )
    .unwrap();
    assert_eq!(to_physics.direction(), MessageDirection::Audit);
    assert_eq!(to_physics.to_node(), &id("physics"));

    assert_eq!(
        Message::from_auditor(&tree, &id("root"), &id("physics"), content("nope")),
        Err(MessageError::NotAnAuditor {
            node_id: id("root")
        })
    );
    assert_eq!(
        Message::from_auditor(&tree, &id("auditor"), &id("auditor"), content("self")),
        Err(MessageError::CannotMessageSelf {
            node_id: id("auditor")
        })
    );
    assert_eq!(
        Message::from_auditor(&tree, &id("auditor"), &id("ghost"), content("who")),
        Err(MessageError::UnknownRecipient {
            node_id: id("ghost")
        })
    );
    assert_eq!(
        Message::to_superior(&tree, &id("auditor"), content("up")),
        Err(MessageError::AuditorCannotUseHierarchyMessaging {
            node_id: id("auditor")
        })
    );
    assert_eq!(
        Message::to_subordinate(&tree, &id("auditor"), &id("sim"), content("down")),
        Err(MessageError::AuditorCannotUseHierarchyMessaging {
            node_id: id("auditor")
        })
    );
    assert_eq!(
        Message::to_peer(&tree, &id("auditor"), &id("sim"), content("across")),
        Err(MessageError::AuditorCannotUseHierarchyMessaging {
            node_id: id("auditor")
        })
    );
    assert_eq!(
        Message::to_subordinate(&tree, &id("root"), &id("auditor"), content("hi")),
        Err(MessageError::AuditorCannotReceiveUnitMessages { to: id("auditor") })
    );
    assert_eq!(
        Message::to_peer(&tree, &id("sim"), &id("auditor"), content("hi")),
        Err(MessageError::AuditorCannotReceiveUnitMessages { to: id("auditor") })
    );
}

#[test]
fn auditor_session_brief_lists_oversight_commands_and_omits_hierarchy_commands() {
    let tree = sample_tree_with_auditor();
    let brief = compile_session_brief(
        &tree,
        &BriefInput {
            project_name: NonEmptyText::parse("GTA7").unwrap(),
            node_id: id("auditor"),
            repo_root: Some("C:/Projects/GTA7".to_owned()),
            node_charter: Some("Maintain operating quality.".to_owned()),
            node_instructions: None,
            superior_charters: Vec::new(),
            mellos_command: "mellos".to_owned(),
            boss_language: Some(BossLanguage::SimplifiedChinese),
            coding_case_files: Vec::new(),
        },
    )
    .unwrap();
    for expected in [
        "independent auditor unit `auditor`",
        "project root: `C:/Projects/GTA7`",
        "Only the BOSS can talk to you in this terminal",
        "mellos get-tree",
        "mellos read-conversation",
        "mellos read-messages",
        "mellos read-screen",
        "mellos tell-unit",
        "Maintain operating quality.",
    ] {
        assert!(
            brief.contains(expected),
            "missing '{expected}' in:\n{brief}"
        );
    }
    for forbidden in ["tell-superior", "tell-subordinate", "tell-peer"] {
        assert!(
            !brief.contains(forbidden),
            "auditor brief must not mention '{forbidden}':\n{brief}"
        );
    }
}
