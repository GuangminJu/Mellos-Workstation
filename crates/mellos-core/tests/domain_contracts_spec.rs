use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use mellos_core::data::daemon_location::{InvalidDaemonUrl, LoopbackDaemonUrl, UNIT_DIR_ENV};
use mellos_core::data::language::{BossLanguage, UnsupportedLanguage};
use mellos_core::data::node::{
    AgentKind, AgentKindError, CustomAgentName, ManagedNode, NodeId, NodeIdError,
};
use mellos_core::data::paths::RelDirPath;
use mellos_core::data::practice_layout::PracticeLayout;
use mellos_core::data::runtime::{NodeRuntimeState, ProgramActivity};
use mellos_core::data::text::{NonEmptyText, TextError};
use mellos_core::data::tree::TreeTopology;
use mellos_core::data::workspace::WorkspaceId;
use mellos_core::parse::node_parser::parse_node_toml;
use mellos_core::parse::project_parser::parse_project_toml;
use mellos_core::rules::unit_files::{
    AGY_CONVERSATION_FILE_NAME, CHARTER_FILE_NAME, CODEX_THREAD_FILE_NAME, INSTRUCTIONS_FILE_NAME,
    MELLOS_DIR_NAME, NODE_TOML_FILE_NAME, PROJECT_TOML_FILE_NAME, UnitText,
    derive_node_id_from_dir, is_workspace_config_file_name, new_workspace_files, unit_files,
};
use mellos_core::rules::unit_text_change::{
    changed_texts, charter_change_notice, instructions_change_notice,
};

#[test]
fn workspace_id_parses_trims_and_serializes_transparently() {
    let id = WorkspaceId::parse("  ws_agame_1234abcd  ").unwrap();
    assert_eq!(id.as_str(), "ws_agame_1234abcd");
    assert_eq!(id.to_string(), "ws_agame_1234abcd");
    assert_eq!(serde_json::to_string(&id).unwrap(), "\"ws_agame_1234abcd\"");

    assert_eq!(WorkspaceId::parse(""), Err(TextError::Empty));
    assert_eq!(WorkspaceId::parse("   \t\n "), Err(TextError::Empty));
}

#[test]
fn loopback_daemon_url_accepts_only_loopback_with_nonzero_port() {
    assert_eq!(UNIT_DIR_ENV, "MELLOS_UNIT_DIR");

    let url = LoopbackDaemonUrl::parse("  http://127.0.0.1:47890/  ").unwrap();
    assert_eq!(url.as_str(), "http://127.0.0.1:47890");
    assert_eq!(url.to_string(), "http://127.0.0.1:47890");
    assert_eq!(
        serde_json::to_string(&url).unwrap(),
        "\"http://127.0.0.1:47890\""
    );

    for bad in [
        "http://0.0.0.0:47890",
        "http://localhost:47890",
        "https://127.0.0.1:47890",
        "http://127.0.0.1:0",
        "http://127.0.0.1:99999",
        "http://127.0.0.1:",
        "http://127.0.0.1:47890 bad",
        "http://127.0.0.1:47890/a\nb",
    ] {
        assert_eq!(
            LoopbackDaemonUrl::parse(bad),
            Err(InvalidDaemonUrl {
                url: bad.to_owned()
            }),
            "expected '{bad}' to be rejected"
        );
    }
}

#[test]
fn practice_layout_derives_coding_and_mapping_paths_without_io() {
    let layout = PracticeLayout::beside(Path::new("C:/Apps/Mellos/mellos.exe"));
    assert_eq!(layout.root_dir(), Path::new("C:/Apps/Mellos/practice"));
    assert_eq!(
        layout.coding_cases_dir(),
        PathBuf::from("C:/Apps/Mellos/practice").join("coding")
    );
    assert_eq!(
        layout.map_server_path(),
        PathBuf::from("C:/Apps/Mellos/practice")
            .join("mapping")
            .join("dist")
            .join("server.mjs")
    );

    let from_root = PracticeLayout::from_root("D:/bundle/practice");
    assert_eq!(from_root.root_dir(), Path::new("D:/bundle/practice"));
}

#[test]
fn mellos_file_contracts_and_unit_file_generators_stay_consistent() {
    assert_eq!(MELLOS_DIR_NAME, ".mellos");
    assert_eq!(PROJECT_TOML_FILE_NAME, "project.toml");
    assert_eq!(NODE_TOML_FILE_NAME, "node.toml");
    assert_eq!(CHARTER_FILE_NAME, "CHARTER.md");
    assert_eq!(INSTRUCTIONS_FILE_NAME, "INSTRUCTIONS.md");
    assert_eq!(CODEX_THREAD_FILE_NAME, "codex-thread");
    assert_eq!(AGY_CONVERSATION_FILE_NAME, "agy-conversation");

    assert_eq!(UnitText::Charter.file_name(), "CHARTER.md");
    assert_eq!(UnitText::Instructions.file_name(), "INSTRUCTIONS.md");
    assert!(UnitText::is_file_name("CHARTER.md"));
    assert!(UnitText::is_file_name("INSTRUCTIONS.md"));
    assert!(!UnitText::is_file_name("node.toml"));

    for watched in ["project.toml", "node.toml", "CHARTER.md", "INSTRUCTIONS.md"] {
        assert!(is_workspace_config_file_name(watched), "{watched}");
    }
    assert!(!is_workspace_config_file_name(CODEX_THREAD_FILE_NAME));
    assert!(!is_workspace_config_file_name(AGY_CONVERSATION_FILE_NAME));
    assert!(!is_workspace_config_file_name("other.txt"));

    let name = NonEmptyText::parse("AGame").unwrap();
    let workspace = new_workspace_files(&name, AgentKind::Agy);
    let parsed_project = parse_project_toml(&workspace.project_toml).unwrap();
    assert_eq!(parsed_project.name, name);
    let parsed_root = parse_node_toml(RelDirPath::root(), &workspace.root.node_toml).unwrap();
    assert_eq!(parsed_root.id().as_str(), "root");
    assert_eq!(parsed_root.agent(), &AgentKind::Agy);
    assert!(workspace.root.charter_md.starts_with("# AGame\n\n"));

    let custom = ManagedNode::new(
        NodeId::parse("sim").unwrap(),
        NonEmptyText::parse("Simulation").unwrap(),
        RelDirPath::parse("Source/Sim").unwrap(),
        AgentKind::Claude,
    );
    let files = unit_files(&custom, "  Own simulation.  ");
    assert_eq!(files.charter_md, "# Simulation\n\nOwn simulation.\n");
    assert_eq!(
        parse_node_toml(RelDirPath::parse("Source/Sim").unwrap(), &files.node_toml).unwrap(),
        custom
    );
}

#[test]
fn derive_node_id_from_dir_slugifies_paths_and_returns_none_when_impossible() {
    let derived = |dir: &str| {
        derive_node_id_from_dir(&RelDirPath::parse(dir).unwrap()).map(|id| id.as_str().to_owned())
    };
    assert_eq!(
        derived("Source/GameCore").as_deref(),
        Some("source/game-core")
    );
    assert_eq!(
        derived("crates/mellos-core").as_deref(),
        Some("crates/mellos-core")
    );
    assert_eq!(derived("UI2/HUD_Panel").as_deref(), Some("ui2/hud-panel"));
    assert_eq!(derive_node_id_from_dir(&RelDirPath::root()), None);
    assert_eq!(derived("中文目录"), None);

    let too_long = "a".repeat(130);
    assert_eq!(derived(&too_long), None);
}

#[test]
fn unit_text_change_notices_reach_the_right_units() {
    let id = |raw: &str| NodeId::parse(raw).unwrap();
    let node = |name: &str, dir: &str| {
        ManagedNode::new(
            id(name),
            NonEmptyText::parse(name).unwrap(),
            RelDirPath::parse(dir).unwrap(),
            AgentKind::Claude,
        )
    };
    let tree = TreeTopology::build(vec![
        node("root", ""),
        node("source", "Source"),
        node("source/core", "Source/Core"),
        node("docs", "Docs"),
    ])
    .unwrap();

    let map = |entries: &[(&str, &str)]| -> BTreeMap<NodeId, String> {
        entries
            .iter()
            .map(|(k, v)| (id(k), (*v).to_owned()))
            .collect()
    };

    let before = map(&[("root", "a"), ("source", "b"), ("docs", "c")]);
    let after = map(&[("root", "a"), ("source", "B"), ("source/core", "d")]);
    assert_eq!(
        changed_texts(&before, &after),
        BTreeSet::from([id("source"), id("source/core"), id("docs")])
    );

    let now = map(&[("source", "Keep the engine small.")]);
    let changed = BTreeSet::from([id("source")]);
    let own = charter_change_notice(&tree, &now, &id("source"), &changed).unwrap();
    assert!(own.as_str().starts_with("Your charter was changed."));
    assert!(own.as_str().ends_with("Keep the engine small."));

    let below = charter_change_notice(&tree, &now, &id("source/core"), &changed).unwrap();
    assert!(below.as_str().starts_with("The charter of `source`"));
    assert!(charter_change_notice(&tree, &now, &id("docs"), &changed).is_none());
    assert!(charter_change_notice(&tree, &now, &id("root"), &changed).is_none());

    let removed = charter_change_notice(
        &tree,
        &BTreeMap::new(),
        &id("docs"),
        &BTreeSet::from([id("docs")]),
    )
    .unwrap();
    assert!(removed.as_str().ends_with("(this unit has no charter now)"));

    let instructions = map(&[("source", "Ask before renaming.")]);
    let own_instr = instructions_change_notice(&instructions, &id("source"), &changed).unwrap();
    assert!(own_instr.as_str().ends_with("Ask before renaming."));
    assert!(instructions_change_notice(&instructions, &id("source/core"), &changed).is_none());
    let removed_instr = instructions_change_notice(
        &BTreeMap::new(),
        &id("source"),
        &BTreeSet::from([id("source")]),
    )
    .unwrap();
    assert!(removed_instr.as_str().ends_with("(there are none now)"));
}

#[test]
fn boss_language_and_runtime_states_enforce_invariants() {
    assert_eq!(BossLanguage::parse(" en ").unwrap(), BossLanguage::English);
    assert_eq!(
        BossLanguage::parse("zh-CN").unwrap(),
        BossLanguage::SimplifiedChinese
    );
    assert_eq!(BossLanguage::English.tag(), "en");
    assert_eq!(BossLanguage::SimplifiedChinese.tag(), "zh-CN");
    assert!(!BossLanguage::English.is_translation_active());
    assert!(BossLanguage::SimplifiedChinese.is_translation_active());
    assert_eq!(
        serde_json::to_string(&BossLanguage::SimplifiedChinese).unwrap(),
        "\"zh-CN\""
    );
    let zh_instruction = BossLanguage::SimplifiedChinese.agent_instruction();
    assert!(zh_instruction.contains("Keep your working communication in English:"));
    assert!(zh_instruction.contains("简体中文"));
    assert!(
        zh_instruction.contains("do not translate your replies or internal communication into")
    );
    assert!(zh_instruction.contains("write that artifact in the requested language"));
    assert!(!zh_instruction.contains("Work strictly in English."));
    let en_instruction = BossLanguage::English.agent_instruction();
    assert!(en_instruction.contains("Keep your working communication in English:"));
    assert!(en_instruction.contains("write that artifact in the requested language"));
    assert!(!en_instruction.contains("automatically translates"));
    assert_eq!(
        BossLanguage::parse("fr"),
        Err(UnsupportedLanguage {
            raw: "fr".to_owned()
        })
    );

    for state in [
        NodeRuntimeState::Dormant,
        NodeRuntimeState::Working,
        NodeRuntimeState::Waiting,
        NodeRuntimeState::Blocked,
        NodeRuntimeState::Failed,
        NodeRuntimeState::Crashed,
    ] {
        assert_eq!(NodeRuntimeState::parse(state.as_str()), Some(state));
    }
    assert_eq!(NodeRuntimeState::parse("Idle"), None);
    assert!(!NodeRuntimeState::Dormant.is_running());
    assert!(!NodeRuntimeState::Crashed.is_running());
    assert!(NodeRuntimeState::Working.is_running());
    assert!(NodeRuntimeState::Waiting.is_running());
    assert!(NodeRuntimeState::Blocked.is_running());
    assert!(NodeRuntimeState::Failed.is_running());

    assert_eq!(
        ProgramActivity::Working.runtime_state(),
        NodeRuntimeState::Working
    );
    assert_eq!(
        ProgramActivity::AtInput.runtime_state(),
        NodeRuntimeState::Waiting
    );
    assert_eq!(
        ProgramActivity::Blocked.runtime_state(),
        NodeRuntimeState::Blocked
    );
    assert_eq!(
        ProgramActivity::Failed.runtime_state(),
        NodeRuntimeState::Failed
    );
}

#[test]
fn non_empty_text_and_node_identifiers_enforce_invariants() {
    let unicode = NonEmptyText::parse_bounded("  你好世界  ", 4).unwrap();
    assert_eq!(unicode.as_str(), "你好世界");
    assert_eq!(
        NonEmptyText::parse_bounded("你好世界!", 4),
        Err(TextError::TooLong {
            max_chars: 4,
            actual_chars: 5
        })
    );

    assert_eq!(NodeId::parse(" "), Err(NodeIdError::Empty));
    assert!(matches!(
        NodeId::parse(&"a".repeat(129)),
        Err(NodeIdError::TooLong { max_len: 128 })
    ));
    assert!(matches!(
        NodeId::parse("/leading"),
        Err(NodeIdError::InvalidSegment { .. })
    ));
    assert!(matches!(
        NodeId::parse("a/../b"),
        Err(NodeIdError::InvalidSegment { .. })
    ));
    assert_eq!(
        NodeId::parse("Upper"),
        Err(NodeIdError::InvalidChar { ch: 'U' })
    );

    assert_eq!(
        CustomAgentName::parse("claude"),
        Err(AgentKindError::ReservedBuiltInName {
            name: "claude".to_owned()
        })
    );
    assert_eq!(CustomAgentName::parse(" "), Err(AgentKindError::Empty));
    assert!(matches!(
        CustomAgentName::parse(&"x".repeat(49)),
        Err(AgentKindError::TooLong { max_len: 48 })
    ));
    assert_eq!(
        AgentKind::parse("my-custom_1").unwrap().as_str(),
        "my-custom_1"
    );
    assert_eq!(
        serde_json::to_string(&AgentKind::Codex).unwrap(),
        "\"codex\""
    );
}
