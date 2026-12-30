use std::fs;
use std::path::{Path, PathBuf};

use mellos_adapters::adapter::{
    AdapterError, AgentAdapter, CallPath, InputReadiness, LaunchPlan, LaunchRequest,
    MidTurnDelivery, SecretEnvVar, SessionStartMode, TerminalLaunch, resolve_adapter,
};
use mellos_adapters::agy::{AgyAdapter, agy_conversation_of, is_input_line_ready};
use mellos_adapters::claude::{ClaudeAdapter, claude_project_folder, claude_trusts_folder};
use mellos_adapters::codex::{CodexAdapter, PrivateCodexIndex, resolve_windows_codex_command};
use mellos_adapters::codex_app_server::{ServerAddress, ThreadId};
use mellos_adapters::generic::{AgentsConfigError, CustomAgentRegistry};
use mellos_adapters::transcripts::{
    ConversationEntry, ConversationRole, StructuredReply, agy_transcript_full_path,
    claude_transcript_path, extract_agy_conversation, extract_agy_replies,
    extract_claude_conversation, extract_claude_replies, extract_codex_conversation,
    extract_codex_replies, find_codex_rollout_path, upgrade_agy_transcript_path,
};
use mellos_adapters::translator::{
    StreamJsonError, StreamJsonEvent, StreamJsonUsage, TRANSLATOR_AGENT_MARKDOWN,
    TRANSLATOR_AGENT_NAME, TRANSLATOR_AGENT_REL_PATH, cleanup_conversation_launch,
    encode_stream_json_prompt, parse_stream_json_line, translator_worker_launch,
};
use mellos_core::data::daemon_location::{
    InvalidDaemonUrl, LoopbackDaemonUrl, UNIT_DIR_ENV, translator_dir,
};
use mellos_core::data::node::{AgentKind, ModelName, NodeId};
use mellos_core::data::text::NonEmptyText;
use mellos_core::rules::translation::TRANSLATOR_MODEL_ID;
use mellos_core::rules::unit_files::{AGY_CONVERSATION_FILE_NAME, MELLOS_DIR_NAME};
use tempfile::TempDir;

fn request(start_mode: SessionStartMode) -> LaunchRequest {
    LaunchRequest {
        node_id: NodeId::parse("source/game-core").unwrap(),
        launch_id: NonEmptyText::parse("launch_01").unwrap(),
        working_dir: PathBuf::from("C:/Projects/AGame/Source/GameCore"),
        brief_folder: PathBuf::from("C:/Data/briefs/source--game-core"),
        daemon_url: LoopbackDaemonUrl::parse("http://127.0.0.1:47890").unwrap(),
        start_mode,
        model: None,
        private_codex_index: None,
        mellos_program: PathBuf::from("C:/Program Files/Mellos/mellos.exe"),
    }
}

fn launch_terminal(
    adapter: &dyn AgentAdapter,
    req: &LaunchRequest,
) -> Result<TerminalLaunch, AdapterError> {
    let token = SecretEnvVar::new("MELLOS_TOKEN", "tok_0123456789abcdef").unwrap();
    adapter.plan_launch(req, token).map(|plan| {
        let LaunchPlan::Terminal(terminal) = plan else {
            panic!("the agent runs in its terminal");
        };
        assert_eq!(
            terminal
                .spec
                .env
                .get("MELLOS_LAUNCH_ID")
                .map(String::as_str),
            Some("launch_01")
        );
        assert_eq!(
            terminal.spec.env.get(UNIT_DIR_ENV).map(String::as_str),
            Some(req.working_dir.display().to_string().as_str())
        );
        terminal
    })
}

fn launch_args(
    adapter: &dyn AgentAdapter,
    req: &LaunchRequest,
) -> Result<Vec<String>, AdapterError> {
    launch_terminal(adapter, req).map(|terminal| terminal.spec.args)
}

fn has(args: &[String], flag: &str) -> bool {
    args.iter().any(|a| a == flag)
}

fn flag_value<'a>(args: &'a [String], flag: &str) -> &'a str {
    let pos = args
        .iter()
        .position(|arg| arg == flag)
        .unwrap_or_else(|| panic!("missing flag {flag} in {args:?}"));
    args[pos + 1].as_str()
}

#[test]
fn built_in_agents_pass_model_only_when_configured() {
    let claude = ClaudeAdapter::new(PathBuf::from("claude"), None);
    let claude_default = launch_args(&claude, &request(SessionStartMode::Fresh)).unwrap();
    assert!(!has(&claude_default, "--model"));
    let claude_with_model = launch_args(
        &claude,
        &LaunchRequest {
            model: Some(ModelName::parse("sonnet").unwrap()),
            ..request(SessionStartMode::Fresh)
        },
    )
    .unwrap();
    assert_eq!(flag_value(&claude_with_model, "--model"), "sonnet");

    let agy = AgyAdapter::new(PathBuf::from("agy"), None);
    let agy_default = launch_args(&agy, &request(SessionStartMode::Fresh)).unwrap();
    assert!(!has(&agy_default, "--model"));
    let agy_with_model = launch_args(
        &agy,
        &LaunchRequest {
            model: Some(ModelName::parse("gemini-4-carbon-medium").unwrap()),
            ..request(SessionStartMode::Fresh)
        },
    )
    .unwrap();
    assert_eq!(
        flag_value(&agy_with_model, "--model"),
        "gemini-4-carbon-medium"
    );
}

#[test]
fn built_in_agents_launch_without_permission_prompts_and_continue_per_directory() {
    let claude = ClaudeAdapter::new(PathBuf::from("claude"), None);
    let fresh = launch_terminal(&claude, &request(SessionStartMode::Fresh)).unwrap();
    assert_eq!(
        fresh.spec.args[..2],
        ["--permission-mode", "bypassPermissions"]
    );
    assert_eq!(
        flag_value(&fresh.spec.args, "--append-system-prompt-file"),
        PathBuf::from("C:/Data/briefs/source--game-core")
            .join("BRIEF.md")
            .display()
            .to_string()
    );
    assert_eq!(
        flag_value(&fresh.spec.args, "--system-prompt-snapshot"),
        "off"
    );
    assert_eq!(
        fresh
            .spec
            .env
            .get("CLAUDE_CODE_RESUME_TOKEN_THRESHOLD")
            .map(String::as_str),
        Some("1000000000")
    );
    assert!(!has(&fresh.spec.args, "--continue"));
    assert!(!fresh.starts_at_prompt);
    assert_eq!(fresh.call_path, CallPath::Waiter);
    assert!(!fresh.starts_alone);

    let resumed = launch_terminal(&claude, &request(SessionStartMode::ContinueLastInDir)).unwrap();
    assert!(has(&resumed.spec.args, "--continue"));
    assert!(resumed.starts_at_prompt);

    let agy = AgyAdapter::new(PathBuf::from("agy"), None);
    let mut agy_req = request(SessionStartMode::Fresh);
    agy_req.mellos_program = PathBuf::from("C:/Program Files/Mellos Workstation/mellos.exe");
    let agy_fresh = launch_terminal(&agy, &agy_req).unwrap();
    assert!(has(&agy_fresh.spec.args, "--no-server"));
    assert!(has(&agy_fresh.spec.args, "--dangerously-skip-permissions"));
    assert_eq!(
        flag_value(&agy_fresh.spec.args, "--add-dir"),
        "C:/Data/briefs/source--game-core"
    );
    let settings: serde_json::Value =
        serde_json::from_str(flag_value(&agy_fresh.spec.args, "--settings")).unwrap();
    assert_eq!(
        settings["trustedWorkspaces"],
        serde_json::json!([
            r"C:\Projects\AGame\Source\GameCore",
            r"C:\Data\briefs\source--game-core"
        ])
    );
    assert_eq!(
        settings["title"],
        serde_json::json!({
            "type": "command",
            "command": r#""C:\Program Files\Mellos Workstation\mellos.exe" report-agy-state"#
        })
    );
    assert!(
        settings.get("queuedMessages").is_none(),
        "AgyAdapter must not override the user's queuedMessages preference"
    );
    assert_eq!(
        agy_fresh
            .spec
            .env
            .get("AGY_CLI_OSC7501")
            .map(String::as_str),
        Some("on")
    );
    assert_eq!(
        agy_fresh
            .spec
            .env
            .get("AGY_CLI_OSC7501_MESSAGES")
            .map(String::as_str),
        Some("brief")
    );
    assert_eq!(
        agy_fresh
            .spec
            .env
            .get("AGY_CLI_DISABLE_AUTO_UPDATE")
            .map(String::as_str),
        Some("1")
    );
    assert!(agy_fresh.starts_at_prompt);
    assert!(!agy_fresh.starts_alone);
    assert_eq!(
        agy_fresh.call_path,
        CallPath::Typed {
            readiness: InputReadiness::AgyInputLine,
            mid_turn: MidTurnDelivery::Hooks,
        }
    );
}

#[test]
fn agy_continues_the_conversation_of_exactly_the_units_directory() {
    let record =
        serde_json::json!({ "C:\\Projects\\AGame": "above", "c:\\Projects\\AGame\\Docs": "own" });
    let of = |dir: &str| agy_conversation_of(&record, &PathBuf::from(dir));
    assert_eq!(of("C:/Projects/AGame/Docs").as_deref(), Some("own"));
    assert_eq!(of("C:/Projects/AGame/Source"), None);

    let home = TempDir::new().unwrap();
    let cache_dir = home.path().join(".gemini/antigravity-cli/cache");
    fs::create_dir_all(&cache_dir).unwrap();
    fs::write(
        cache_dir.join("last_conversations.json"),
        serde_json::json!({
            r"C:\Projects\AGame": "parent-conv",
            r"c:\Projects\AGame\Source\GameCore": "unit-conv-42"
        })
        .to_string(),
    )
    .unwrap();

    let adapter = AgyAdapter::with_home(home.path().to_path_buf());
    let own_dir = Path::new("C:/Projects/AGame/Source/GameCore");
    let sibling_dir = Path::new("C:/Projects/AGame/Source/Other");
    assert!(adapter.has_conversation_to_continue(own_dir, false));
    assert!(!adapter.has_conversation_to_continue(sibling_dir, true));

    let resumed = launch_args(&adapter, &request(SessionStartMode::ContinueLastInDir)).unwrap();
    assert_eq!(flag_value(&resumed, "--conversation"), "unit-conv-42");

    let mut sibling_req = request(SessionStartMode::ContinueLastInDir);
    sibling_req.working_dir = sibling_dir.to_path_buf();
    assert_eq!(
        launch_args(&adapter, &sibling_req),
        Err(AdapterError::ContinueUnsupported {
            agent: AgentKind::Agy,
        })
    );
}

#[test]
fn agy_prefers_recorded_unit_conversation_file_and_falls_back_when_missing_or_blank() {
    let tmp = TempDir::new().unwrap();
    let unit_dir = tmp.path().join("unit");
    let home = tmp.path().join("home");
    let mellos_dir = unit_dir.join(MELLOS_DIR_NAME);
    let cache_dir = home.join(".gemini/antigravity-cli/cache");
    fs::create_dir_all(&mellos_dir).unwrap();
    fs::create_dir_all(&cache_dir).unwrap();
    fs::write(
        cache_dir.join("last_conversations.json"),
        serde_json::json!({
            unit_dir.display().to_string(): "cache-conv-fallback"
        })
        .to_string(),
    )
    .unwrap();

    let adapter = AgyAdapter::with_home(home);
    let mut req = request(SessionStartMode::ContinueLastInDir);
    req.working_dir = unit_dir.clone();

    // Missing file -> falls back to last_conversations.json.
    assert!(adapter.has_conversation_to_continue(&unit_dir, false));
    assert_eq!(
        flag_value(&launch_args(&adapter, &req).unwrap(), "--conversation"),
        "cache-conv-fallback"
    );

    // Blank/whitespace file -> falls back to last_conversations.json.
    let recorded_path = mellos_dir.join(AGY_CONVERSATION_FILE_NAME);
    fs::write(&recorded_path, "   \r\n\t ").unwrap();
    assert_eq!(
        flag_value(&launch_args(&adapter, &req).unwrap(), "--conversation"),
        "cache-conv-fallback"
    );

    // Non-empty file -> takes priority over last_conversations.json (and works even without home).
    fs::write(&recorded_path, "  recorded-conv-99 \r\n").unwrap();
    assert_eq!(
        flag_value(&launch_args(&adapter, &req).unwrap(), "--conversation"),
        "recorded-conv-99"
    );
    let homeless = AgyAdapter::new(PathBuf::from("agy"), None);
    assert!(homeless.has_conversation_to_continue(&unit_dir, false));
    assert_eq!(
        flag_value(&launch_args(&homeless, &req).unwrap(), "--conversation"),
        "recorded-conv-99"
    );
}

#[test]
fn agy_input_line_readiness_checks_prompt_and_only_the_row_directly_above_the_box() {
    assert!(!is_input_line_ready(&[""; 0], 0));
    assert!(!is_input_line_ready(&["> "], 3));
    assert!(!is_input_line_ready(&["   "], 0));

    let loading = [
        "⣷ Loading conversation...",
        "──────",
        "> ",
        "──────",
        "? for shortcuts",
    ];
    assert!(!is_input_line_ready(&loading, 2));
    assert!(!InputReadiness::AgyInputLine.is_ready(&loading, 2));

    let ready = ["  OK", "──────", "> ", "──────", "? for shortcuts"];
    assert!(is_input_line_ready(&ready, 2));
    assert!(InputReadiness::AgyInputLine.is_ready(&ready, 2));

    let mentioned_in_history = [
        "⣷ Loading conversation...",
        "  OK",
        "──────",
        "> ",
        "──────",
    ];
    assert!(is_input_line_ready(&mentioned_in_history, 3));

    let prompt_without_box = ["welcome", "> "];
    assert!(is_input_line_ready(&prompt_without_box, 1));

    assert!(InputReadiness::AgyInputLine.needs_screen());
    assert!(!InputReadiness::Immediate.needs_screen());
    assert!(InputReadiness::Immediate.is_ready(&[""; 0], 0));
}

#[test]
fn claude_hooks_match_bare_and_full_path_inbox_calls_and_shell_quote_program_path() {
    let claude = ClaudeAdapter::new(PathBuf::from("claude"), None);
    let mut req = request(SessionStartMode::Fresh);
    req.mellos_program = PathBuf::from(r#"C:\Users\O'Brien\Mellos$1\a"b`c\mellos.exe"#);

    let args = launch_args(&claude, &req).unwrap();
    let settings: serde_json::Value =
        serde_json::from_str(flag_value(&args, "--settings")).unwrap();
    let hooks = &settings["hooks"];

    let expected_program = r#"'C:/Users/O'\''Brien/Mellos$1/a"b`c/mellos.exe'"#;
    let session_start = hooks["SessionStart"].as_array().unwrap();
    assert_eq!(
        session_start[0]["hooks"][0]["command"].as_str(),
        Some(format!("{expected_program} wait-for-messages turn-ended").as_str())
    );
    assert_eq!(session_start[0]["hooks"][0]["asyncRewake"], true);
    assert_eq!(
        session_start[1]["hooks"][0]["command"].as_str(),
        Some(format!("{expected_program} report-program-activity at-input").as_str())
    );
    assert_eq!(
        session_start[2]["hooks"][0]["command"].as_str(),
        Some(format!("{expected_program} report-compaction").as_str())
    );

    let post_tool = &hooks["PostToolUse"][0];
    assert_eq!(post_tool["matcher"], "Bash|PowerShell");
    let post_hooks = post_tool["hooks"].as_array().unwrap();
    let rules: Vec<&str> = post_hooks
        .iter()
        .map(|entry| entry["if"].as_str().unwrap())
        .collect();
    assert_eq!(
        rules,
        vec!["Bash(*mellos* inbox*)", "PowerShell(*mellos* inbox*)"]
    );
    for entry in post_hooks {
        assert_eq!(
            entry["command"].as_str(),
            Some(format!("{expected_program} wait-for-messages turn-runs").as_str())
        );
        assert_eq!(entry["asyncRewake"], true);
    }

    assert_eq!(
        hooks["StopFailure"][1]["hooks"][0]["command"].as_str(),
        Some(format!("{expected_program} wait-for-messages turn-broken-off").as_str())
    );
}

#[test]
fn claude_detects_existing_conversations_and_prompt_readiness_from_injected_home() {
    let home = TempDir::new().unwrap();
    let adapter = ClaudeAdapter::with_home(home.path().to_path_buf());
    let working_dir = Path::new("C:/Projects/AGame/Source/GameCore");

    assert!(!adapter.has_conversation_to_continue(working_dir, true));
    assert!(
        !launch_terminal(&adapter, &request(SessionStartMode::Fresh))
            .unwrap()
            .starts_at_prompt
    );

    let project_dir = home
        .path()
        .join(".claude")
        .join("projects")
        .join(claude_project_folder(working_dir));
    fs::create_dir_all(&project_dir).unwrap();
    fs::write(project_dir.join("notes.txt"), "not a conversation").unwrap();
    assert!(!adapter.has_conversation_to_continue(working_dir, true));

    fs::write(project_dir.join("session.jsonl"), "{}\n").unwrap();
    assert!(adapter.has_conversation_to_continue(working_dir, false));

    fs::write(
        home.path().join(".claude").join("settings.json"),
        serde_json::json!({ "skipDangerousModePermissionPrompt": true }).to_string(),
    )
    .unwrap();
    assert!(
        !launch_terminal(&adapter, &request(SessionStartMode::Fresh))
            .unwrap()
            .starts_at_prompt,
        "bypass setting alone is not enough without folder trust"
    );

    fs::write(
        home.path().join(".claude.json"),
        serde_json::json!({
            "projects": {
                "C:/Projects/AGame": { "hasTrustDialogAccepted": true }
            }
        })
        .to_string(),
    )
    .unwrap();
    assert!(
        launch_terminal(&adapter, &request(SessionStartMode::Fresh))
            .unwrap()
            .starts_at_prompt
    );
}

#[test]
fn codex_runs_as_a_server_with_the_mellos_environment_and_a_terminal_attached_to_it() {
    let token = SecretEnvVar::new("MELLOS_TOKEN", "tok_0123456789abcdef").unwrap();
    let plan = CodexAdapter::default()
        .plan_launch(&request(SessionStartMode::Fresh), token)
        .unwrap();
    let LaunchPlan::CodexAppServer(launch) = plan else {
        panic!("Codex runs behind an app server");
    };
    let (server, terminal) = launch.secured_with("server-secret", "ab12").unwrap();
    assert_eq!(
        server.args[..3],
        ["app-server", "--listen", "ws://127.0.0.1:0"]
    );
    assert!(has(&server.args, "ab12"));
    assert!(!has(&server.args, "server-secret"));
    assert_eq!(
        server.env.get("MELLOS_LAUNCH_ID").map(String::as_str),
        Some("launch_01")
    );
    assert_eq!(
        server.env.get(UNIT_DIR_ENV).map(String::as_str),
        Some("C:/Projects/AGame/Source/GameCore")
    );
    assert_eq!(server.secret_env[0].key(), "MELLOS_TOKEN");

    let address = ServerAddress::find_in_output("  listening on: ws://127.0.0.1:50778\n").unwrap();
    let thread = ThreadId::of_opened_thread(
        "thread/start",
        &serde_json::json!({ "thread": { "id": "th_1" } }),
    )
    .unwrap();
    let terminal = terminal.showing(&address, &thread);
    assert_eq!(
        terminal.args[..4],
        ["resume", "th_1", "--remote", "ws://127.0.0.1:50778"]
    );
    assert!(has(&terminal.args, "--no-alt-screen"));
    assert!(!has(&terminal.args, "server-secret"));
    assert_eq!(terminal.secret_env.len(), 1);
}

#[test]
fn an_unlisted_codex_unit_keeps_its_conversation_list_in_the_private_folder() {
    let token = || SecretEnvVar::new("MELLOS_TOKEN", "tok_0123456789abcdef").unwrap();
    let programs = |request: &LaunchRequest| {
        let LaunchPlan::CodexAppServer(launch) = CodexAdapter::default()
            .plan_launch(request, token())
            .unwrap()
        else {
            panic!("Codex runs behind an app server");
        };
        let builder = launch.private_index().map(PrivateCodexIndex::builder);
        let (server, terminal) = launch.secured_with("server-secret", "ab12").unwrap();
        let address = ServerAddress::find_in_output("listening on: ws://127.0.0.1:1\n").unwrap();
        let thread = ThreadId::of_opened_thread(
            "thread/start",
            &serde_json::json!({ "thread": { "id": "th_1" } }),
        )
        .unwrap();
        (builder, [server, terminal.showing(&address, &thread)])
    };

    let unlisted = LaunchRequest {
        private_codex_index: Some(PathBuf::from("C:/MellosData/codex-index")),
        ..request(SessionStartMode::Fresh)
    };
    let (builder, unlisted_programs) = programs(&unlisted);
    let builder = builder.expect("unlisted unit exposes index builder");
    assert_eq!(
        builder.env.get("CODEX_SQLITE_HOME").map(String::as_str),
        Some("C:/MellosData/codex-index")
    );
    assert_eq!(
        builder.args[..3],
        ["app-server", "--listen", "ws://127.0.0.1:0"]
    );
    for program in unlisted_programs {
        assert_eq!(
            program.env.get("CODEX_SQLITE_HOME").map(String::as_str),
            Some("C:/MellosData/codex-index")
        );
    }

    let (listed_builder, listed_programs) = programs(&request(SessionStartMode::Fresh));
    assert!(listed_builder.is_none());
    for program in listed_programs {
        assert_eq!(program.env.get("CODEX_SQLITE_HOME"), None);
    }

    let LaunchPlan::CodexAppServer(launch) = CodexAdapter::default()
        .plan_launch(&request(SessionStartMode::Fresh), token())
        .unwrap()
    else {
        panic!("Codex runs behind an app server");
    };
    assert_eq!(
        launch.secured_with("bad token", "ab12").unwrap_err(),
        AdapterError::InvalidSessionToken
    );
}

#[test]
fn codex_ps1_shim_resolves_to_its_cmd_sibling_or_powershell() {
    let tmp = TempDir::new().unwrap();
    let ps1_only = tmp.path().join("codex.ps1");
    fs::write(&ps1_only, "# shim").unwrap();
    let (prog, prefix) = resolve_windows_codex_command(&ps1_only);
    assert_eq!(prog, PathBuf::from("powershell.exe"));
    assert!(prefix.contains(&"-File".to_owned()));

    let cmd_sibling = tmp.path().join("codex.cmd");
    fs::write(&cmd_sibling, "@echo off").unwrap();
    let (prog2, prefix2) = resolve_windows_codex_command(&ps1_only);
    assert_eq!(prog2, cmd_sibling);
    assert_eq!(prefix2, Vec::<String>::new());
}

#[test]
fn custom_agents_declare_start_and_continue_arguments() {
    let valid_toml = r#"
schema_version = 1

[agents.aider]
program = "aider"
start_args = ["--yes-always", "--dir", "{dir}"]
continue_args = ["--yes-always", "--dir", "{dir}", "--restore-chat-history"]
env = { AIDER_DARK_MODE = "true" }

[agents.freshonly]
program = "freshonly"
start_args = ["--run"]
"#;
    let registry = CustomAgentRegistry::parse_toml(valid_toml).unwrap();
    let adapter = resolve_adapter(&AgentKind::parse("aider").unwrap(), &registry).unwrap();

    let fresh = launch_terminal(adapter.as_ref(), &request(SessionStartMode::Fresh)).unwrap();
    assert_eq!(fresh.spec.args[2], "C:/Projects/AGame/Source/GameCore");
    assert_eq!(
        fresh.call_path,
        CallPath::Typed {
            readiness: InputReadiness::Immediate,
            mid_turn: MidTurnDelivery::Typed,
        }
    );
    assert!(!fresh.starts_at_prompt);
    assert!(!fresh.starts_alone);

    let resumed = launch_terminal(
        adapter.as_ref(),
        &request(SessionStartMode::ContinueLastInDir),
    )
    .unwrap();
    assert!(has(&resumed.spec.args, "--restore-chat-history"));
    assert!(resumed.starts_at_prompt);

    let fresh_only = resolve_adapter(&AgentKind::parse("freshonly").unwrap(), &registry).unwrap();
    assert!(!fresh_only.has_conversation_to_continue(Path::new("C:/Projects/AGame"), true));
    assert_eq!(
        launch_args(
            fresh_only.as_ref(),
            &request(SessionStartMode::ContinueLastInDir),
        ),
        Err(AdapterError::ContinueUnsupported {
            agent: AgentKind::parse("freshonly").unwrap(),
        })
    );

    let bad_builtin = "schema_version = 1\n[agents.codex]\nprogram = \"fake\"\n";
    assert!(matches!(
        CustomAgentRegistry::parse_toml(bad_builtin),
        Err(AgentsConfigError::InvalidAgentName { .. })
    ));
    let bad_env = "schema_version = 1\n[agents.mybot]\nprogram = \"mybot\"\nenv = { MELLOS_TOKEN = \"spoofed\" }\n";
    assert!(matches!(
        CustomAgentRegistry::parse_toml(bad_env),
        Err(AgentsConfigError::InvalidEnvKey { .. })
    ));
    assert!(matches!(
        LoopbackDaemonUrl::parse("http://0.0.0.0:47890"),
        Err(InvalidDaemonUrl { .. })
    ));
}

#[test]
fn claude_trusts_a_folder_it_accepted_and_the_folders_under_it() {
    let claude_json = serde_json::json!({
        "projects": {
            "d:/GTA7": { "hasTrustDialogAccepted": true },
            "D:/Other": { "hasTrustDialogAccepted": false }
        }
    });
    let trusts = |dir: &str| claude_trusts_folder(&claude_json, Path::new(dir));
    assert!(trusts(r"D:\GTA7"));
    assert!(trusts(r"D:\GTA7\Simulation\Physics"));
    assert!(!trusts(r"D:\GTA7-copy"));
    assert!(!trusts(r"D:\Other"));
}

#[test]
fn claude_names_a_directorys_conversation_folder_the_way_claude_does() {
    assert_eq!(
        claude_project_folder(Path::new(r"D:\GTA7\Simulation")),
        "D--GTA7-Simulation"
    );
}

#[test]
fn agy_and_claude_read_the_brief_from_files_and_codex_is_told_it() {
    let brief = "# Brief\n\n- one rule\n";
    let mellos_program = Path::new("C:/Program Files/Mellos Workstation/mellos.exe");
    let agy = AgyAdapter::new(PathBuf::from("agy"), None)
        .standing_brief(brief, mellos_program)
        .unwrap();
    assert_eq!(agy.len(), 3);
    assert_eq!(agy[0].rel_path, "AGENTS.md");
    assert_eq!(agy[0].text, brief);
    assert_eq!(agy[1].rel_path, "GEMINI.md");
    assert_eq!(agy[1].text, "");
    assert_eq!(agy[2].rel_path, ".agents/hooks.json");

    let hooks: serde_json::Value = serde_json::from_str(&agy[2].text).unwrap();
    assert_eq!(
        hooks,
        serde_json::json!({
            "mellos": {
                "PreInvocation": [{
                    "type": "command",
                    "command": r#""C:\Program Files\Mellos Workstation\mellos.exe" agy-hook pre-invocation"#,
                    "timeout": 5
                }],
                "Stop": [{
                    "type": "command",
                    "command": r#""C:\Program Files\Mellos Workstation\mellos.exe" agy-hook stop"#,
                    "timeout": 5
                }]
            }
        })
    );

    let claude = ClaudeAdapter::new(PathBuf::from("claude"), None)
        .standing_brief(brief, mellos_program)
        .unwrap();
    assert_eq!(claude.len(), 1);
    assert_eq!(claude[0].rel_path, "BRIEF.md");
    assert_eq!(claude[0].text, brief);
    assert_eq!(
        CodexAdapter::default()
            .standing_brief(brief, mellos_program)
            .unwrap(),
        Vec::new()
    );
}

#[test]
fn a_brief_longer_than_one_agy_rule_file_is_parted_at_a_line_and_one_longer_than_two_is_refused() {
    let agy = AgyAdapter::new(PathBuf::from("agy"), None);
    let mellos_program = Path::new("C:/Program Files/Mellos/mellos.exe");
    let line = "章程的一行\n";
    let long = line.repeat(30_000 / line.len());
    let files = agy.standing_brief(&long, mellos_program).unwrap();
    assert_eq!(files.len(), 3);
    assert!(files[..2].iter().all(|file| file.text.len() <= 24_000));
    let rest = files[1].text.split_once("\n\n").unwrap().1;
    assert_eq!(format!("{}{rest}", files[0].text), long);
    assert_eq!(files[2].rel_path, ".agents/hooks.json");

    let too_long = line.repeat(50_000 / line.len());
    assert!(matches!(
        agy.standing_brief(&too_long, mellos_program),
        Err(AdapterError::BriefTooLong { .. })
    ));
}

#[test]
fn agy_transcript_helpers_upgrade_compact_path_and_extract_clean_final_replies() {
    let home = Path::new("C:/Users/dev");
    let full = agy_transcript_full_path(home, "conv-123");
    assert_eq!(
        full,
        PathBuf::from("C:/Users/dev")
            .join(".gemini")
            .join("antigravity-cli")
            .join("brain")
            .join("conv-123")
            .join(".system_generated")
            .join("logs")
            .join("transcript_full.jsonl")
    );
    assert_eq!(
        upgrade_agy_transcript_path(&full.with_file_name("transcript.jsonl")),
        full
    );
    assert_eq!(upgrade_agy_transcript_path(&full), full);

    let jsonl = [
        r#"{"step_index":0,"source":"USER_EXPLICIT","type":"USER_INPUT","status":"DONE","created_at":"2026-12-25T01:00:00Z","content":"Check tests"}"#,
        r#"{"step_index":1,"source":"SYSTEM_SDK","type":"SYSTEM_MESSAGE","status":"DONE","created_at":"2026-12-25T01:00:01Z","content":"Hook note"}"#,
        r#"{"step_index":2,"source":"MODEL","type":"PLANNER_RESPONSE","status":"DONE","created_at":"2026-12-25T01:00:02Z","thinking":"thinking...","tool_calls":[{"name":"run_command"}],"content":"Running tests"}"#,
        r#"{"step_index":3,"source":"MODEL","type":"GENERIC","status":"DONE","created_at":"2026-12-25T01:00:03Z","content":"ok"}"#,
        r#"{"step_index":4,"source":"MODEL","type":"PLANNER_RESPONSE","status":"RUNNING","created_at":"2026-12-25T01:00:04Z","content":"partial"}"#,
        r#"{"step_index":5,"source":"MODEL","type":"PLANNER_RESPONSE","status":"DONE","created_at":"2026-12-25T01:00:05Z","thinking":"done","content":"All 22 tests passed.\n"}"#,
        r#"{"step_index":6,"type":"PLANNER_RESPONSE","truncated_partial_line"#,
    ]
    .join("\n");

    assert_eq!(
        extract_agy_replies(&jsonl),
        vec![StructuredReply {
            id: "agy-step-5".to_owned(),
            created_at: "2026-12-25T01:00:05Z".to_owned(),
            text: "All 22 tests passed.".to_owned(),
        }]
    );
}

#[test]
fn claude_transcript_helpers_aggregate_message_blocks_and_keep_only_end_turn_text() {
    let path = claude_transcript_path(
        Path::new("C:/Users/dev"),
        Path::new(r"D:\GTA7\Simulation"),
        "sess-42",
    );
    assert_eq!(
        path,
        PathBuf::from("C:/Users/dev")
            .join(".claude")
            .join("projects")
            .join("D--GTA7-Simulation")
            .join("sess-42.jsonl")
    );

    let jsonl = [
        r#"{"type":"user","isSidechain":false,"message":{"role":"user","content":"Check it"}}"#,
        r#"{"type":"api-request","sessionId":"sess-42"}"#,
        // Tool-calling turn split across multiple rows for msg_tool -> excluded (stop_reason == tool_use).
        r#"{"type":"assistant","isSidechain":false,"timestamp":"2026-12-25T01:01:00Z","message":{"id":"msg_tool","stop_reason":"tool_use","content":[{"type":"thinking","thinking":"let me inspect"}]}}"#,
        r#"{"type":"assistant","isSidechain":false,"timestamp":"2026-12-25T01:01:01Z","message":{"id":"msg_tool","stop_reason":"tool_use","content":[{"type":"text","text":"Let me run cargo test."}]}}"#,
        r#"{"type":"assistant","isSidechain":false,"timestamp":"2026-12-25T01:01:02Z","message":{"id":"msg_tool","stop_reason":"tool_use","content":[{"type":"tool_use","id":"tu1","name":"Bash","input":{}}]}}"#,
        // Sidechain subagent final reply -> excluded.
        r#"{"type":"assistant","isSidechain":true,"timestamp":"2026-12-25T01:01:03Z","message":{"id":"msg_sub","stop_reason":"end_turn","content":[{"type":"text","text":"Subagent answer"}]}}"#,
        // Main final reply split across thinking + two text rows -> aggregated cleanly.
        r#"{"type":"assistant","isSidechain":false,"timestamp":"2026-12-25T01:01:04Z","message":{"id":"msg_final","stop_reason":null,"content":[{"type":"thinking","thinking":"secret thoughts"}]}}"#,
        r#"{"type":"assistant","isSidechain":false,"timestamp":"2026-12-25T01:01:05Z","message":{"id":"msg_final","stop_reason":null,"content":[{"type":"text","text":"First paragraph."}]}}"#,
        r#"{"type":"assistant","isSidechain":false,"timestamp":"2026-12-25T01:01:06Z","message":{"id":"msg_final","stop_reason":"end_turn","content":[{"type":"text","text":"Second paragraph."}]}}"#,
    ]
    .join("\n");

    assert_eq!(
        extract_claude_replies(&jsonl),
        vec![StructuredReply {
            id: "msg_final".to_owned(),
            created_at: "2026-12-25T01:01:06Z".to_owned(),
            text: "First paragraph.\nSecond paragraph.".to_owned(),
        }]
    );
}

#[test]
fn codex_rollout_helpers_locate_thread_file_and_deduplicate_final_answers() {
    let home = TempDir::new().unwrap();
    let day1 = home.path().join(".codex/sessions/2026/12/24");
    let day2 = home.path().join(".codex/sessions/2026/12/25");
    fs::create_dir_all(&day1).unwrap();
    fs::create_dir_all(&day2).unwrap();
    let older = day1.join("rollout-2026-12-24T10-00-00-th-abc.jsonl");
    let newer = day2.join("rollout-2026-12-25T10-00-00-th-abc.jsonl");
    let other = day2.join("rollout-2026-12-25T11-00-00-th-other.jsonl");
    fs::write(&older, "").unwrap();
    fs::write(&other, "").unwrap();
    fs::write(&newer, "").unwrap();

    assert_eq!(find_codex_rollout_path(home.path(), "th-abc"), Some(newer));
    assert_eq!(find_codex_rollout_path(home.path(), "missing"), None);
    assert_eq!(find_codex_rollout_path(home.path(), "  "), None);

    let jsonl = [
        // Turn 1: has commentary + final_answer + task_complete with identical text -> emit once.
        r#"{"timestamp":"2026-12-25T02:00:00Z","type":"event_msg","payload":{"type":"task_started","turn_id":"u1"}}"#,
        r#"{"timestamp":"2026-12-25T02:00:01Z","type":"response_item","payload":{"type":"message","role":"developer","content":[{"type":"input_text","text":"system"}]}}"#,
        r#"{"timestamp":"2026-12-25T02:00:02Z","type":"response_item","payload":{"type":"message","role":"assistant","phase":"commentary","content":[{"type":"output_text","text":"Looking into it..."}]}}"#,
        r#"{"timestamp":"2026-12-25T02:00:03Z","type":"response_item","payload":{"id":"msg-1","type":"message","role":"assistant","phase":"final_answer","content":[{"type":"output_text","text":"Fixed the bug."}]}}"#,
        r#"{"timestamp":"2026-12-25T02:00:04Z","type":"event_msg","payload":{"type":"task_complete","turn_id":"u1","last_agent_message":"Fixed the bug."}}"#,
        // Turn 2: legacy model without phase -> falls back to task_complete.last_agent_message.
        r#"{"timestamp":"2026-12-25T02:01:00Z","type":"event_msg","payload":{"type":"task_started","turn_id":"u2"}}"#,
        r#"{"timestamp":"2026-12-25T02:01:02Z","type":"response_item","payload":{"type":"message","role":"assistant","content":[{"type":"output_text","text":"Legacy output."}]}}"#,
        r#"{"timestamp":"2026-12-25T02:01:03Z","type":"event_msg","payload":{"type":"task_complete","turn_id":"u2","last_agent_message":"Legacy output."}}"#,
    ]
    .join("\n");

    assert_eq!(
        extract_codex_replies(&jsonl),
        vec![
            StructuredReply {
                id: "msg-1".to_owned(),
                created_at: "2026-12-25T02:00:03Z".to_owned(),
                text: "Fixed the bug.".to_owned(),
            },
            StructuredReply {
                id: "codex-turn-u2".to_owned(),
                created_at: "2026-12-25T02:01:03Z".to_owned(),
                text: "Legacy output.".to_owned(),
            },
        ]
    );
}

#[test]
fn translator_worker_and_cleanup_specs_isolate_agy_without_mellos_credentials() {
    assert_eq!(TRANSLATOR_AGENT_NAME, "mellos-translator");
    assert_eq!(
        TRANSLATOR_AGENT_REL_PATH,
        ".agents/agents/mellos-translator.md"
    );
    assert!(TRANSLATOR_AGENT_MARKDOWN.contains("name: mellos-translator"));
    assert!(TRANSLATOR_AGENT_MARKDOWN.contains("excludeDefaultComponents: true"));
    assert!(TRANSLATOR_AGENT_MARKDOWN.contains("tools: []"));

    let dir = translator_dir(Path::new("C:/MellosData"));
    let worker = translator_worker_launch(&dir);
    assert_eq!(worker.agent, AgentKind::Agy);
    assert_eq!(worker.program, PathBuf::from("agy"));
    assert_eq!(worker.working_dir, dir);
    assert_eq!(
        worker.args,
        vec![
            "--no-server",
            "--model",
            TRANSLATOR_MODEL_ID,
            "--agent",
            "mellos-translator",
            "--input-format",
            "stream-json",
            "--output-format",
            "stream-json",
            "--disable-slash-commands",
        ]
    );
    assert!(!has(&worker.args, "--dangerously-skip-permissions"));
    assert_eq!(
        worker
            .env
            .get("AGY_CLI_DISABLE_AUTO_UPDATE")
            .map(String::as_str),
        Some("1")
    );
    assert!(worker.env.keys().all(|key| !key.starts_with("MELLOS_")));
    assert!(worker.secret_env.is_empty());

    let cleanup = cleanup_conversation_launch(&dir, "9ca32c2c-54e1-4c6a-99e0-6bf5d207c880")
        .expect("valid uuid");
    assert_eq!(
        cleanup.args,
        vec![
            "conversations",
            "clean",
            "--yes",
            "9ca32c2c-54e1-4c6a-99e0-6bf5d207c880",
        ]
    );
    assert!(cleanup.env.keys().all(|key| !key.starts_with("MELLOS_")));
    assert!(cleanup.secret_env.is_empty());
    assert!(cleanup_conversation_launch(&dir, "").is_none());
    assert!(cleanup_conversation_launch(&dir, "--older-than").is_none());
    assert!(cleanup_conversation_launch(&dir, "bad id").is_none());
}

#[test]
fn translator_stream_json_codec_encodes_prompts_and_parses_events() {
    let encoded = encode_stream_json_prompt("Translate: hello\nworld");
    assert!(encoded.ends_with('\n'));
    assert_eq!(encoded.lines().count(), 1);
    let parsed_in: serde_json::Value = serde_json::from_str(encoded.trim()).unwrap();
    assert_eq!(
        parsed_in,
        serde_json::json!({
            "event": "user",
            "message": { "content": "Translate: hello\nworld" }
        })
    );

    assert_eq!(
        parse_stream_json_line(
            r#"{"event":"init","conversation_id":"conv-99","init":{"cwd":"C:/MellosData/translator"}}"#
        ),
        Ok(StreamJsonEvent::Init {
            conversation_id: "conv-99".to_owned(),
        })
    );
    assert_eq!(
        parse_stream_json_line(
            r#"{"event":"step_update","step_update":{"conversation_id":"conv-99","step_type":"agent_response","state":"ACTIVE","text_delta":"你好"}}"#
        ),
        Ok(StreamJsonEvent::TextDelta {
            conversation_id: Some("conv-99".to_owned()),
            delta: "你好".to_owned(),
        })
    );
    assert_eq!(
        parse_stream_json_line(
            r#"{"event":"step_update","step_update":{"step_type":"user_input","state":"DONE"}}"#
        ),
        Ok(StreamJsonEvent::Other)
    );

    let ok_result = parse_stream_json_line(
        r#"{"event":"result","result":{"conversation_id":"conv-99","status":"SUCCESS","response":"你好，世界\n","num_turns":2,"usage":{"input_tokens":3030,"output_tokens":256,"thinking_tokens":183,"cache_read_tokens":1200,"total_tokens":3286}}}"#,
    )
    .expect("parses success result");
    let StreamJsonEvent::Result(res) = ok_result else {
        panic!("expected Result");
    };
    assert!(res.is_success());
    assert_eq!(res.conversation_id.as_deref(), Some("conv-99"));
    assert_eq!(res.response, "你好，世界\n");
    assert_eq!(res.error, None);
    assert_eq!(res.num_turns, 2);
    assert_eq!(
        res.usage,
        StreamJsonUsage {
            input_tokens: 3030,
            output_tokens: 256,
            thinking_tokens: 183,
            cache_read_tokens: 1200,
            total_tokens: 3286,
        }
    );

    let err_result = parse_stream_json_line(
        r#"{"event":"result","result":{"conversation_id":"conv-99","status":"ERROR","response":"","error":"model unavailable"}}"#,
    )
    .expect("parses error result");
    let StreamJsonEvent::Result(err_res) = err_result else {
        panic!("expected Result");
    };
    assert!(!err_res.is_success());
    assert_eq!(err_res.error.as_deref(), Some("model unavailable"));

    assert!(matches!(
        parse_stream_json_line("not-json"),
        Err(StreamJsonError::InvalidJson { .. })
    ));
    assert!(matches!(
        parse_stream_json_line(r#"{"event":"init"}"#),
        Err(StreamJsonError::MissingField {
            event: "init",
            field: "conversation_id"
        })
    ));
}

#[test]
fn agy_reads_recorded_conversation_directly_from_auditor_working_dir() {
    let tmp = TempDir::new().unwrap();
    let auditor_dir = tmp.path().join(".mellos").join("auditor");
    fs::create_dir_all(&auditor_dir).unwrap();
    fs::write(
        auditor_dir.join(AGY_CONVERSATION_FILE_NAME),
        "auditor-conv-77\n",
    )
    .unwrap();

    let adapter = AgyAdapter::new(PathBuf::from("agy"), None);
    let mut req = request(SessionStartMode::ContinueLastInDir);
    req.working_dir = auditor_dir.clone();

    assert!(adapter.has_conversation_to_continue(&auditor_dir, false));
    assert_eq!(
        flag_value(&launch_args(&adapter, &req).unwrap(), "--conversation"),
        "auditor-conv-77"
    );
}

#[test]
fn conversation_extractors_preserve_user_prompts_and_final_replies_for_all_builtin_agents() {
    let agy_jsonl = [
        r#"{"step_index":0,"type":"USER_INPUT","status":"DONE","created_at":"2026-12-25T01:00:00Z","content":"<ADDITIONAL_METADATA>x</ADDITIONAL_METADATA>\n<USER_REQUEST>\nAudit the resumes unit.\n</USER_REQUEST>"}"#,
        r#"{"step_index":1,"type":"PLANNER_RESPONSE","status":"DONE","created_at":"2026-12-25T01:00:02Z","tool_calls":[{"name":"run_command"}],"content":"Checking"}"#,
        r#"{"step_index":2,"type":"PLANNER_RESPONSE","status":"DONE","created_at":"2026-12-25T01:00:05Z","content":"Done checking."}"#,
    ]
    .join("\n");
    assert_eq!(
        extract_agy_conversation(&agy_jsonl),
        vec![
            ConversationEntry {
                id: "agy-step-0".to_owned(),
                role: ConversationRole::User,
                created_at: "2026-12-25T01:00:00Z".to_owned(),
                text: "Audit the resumes unit.".to_owned(),
            },
            ConversationEntry {
                id: "agy-step-2".to_owned(),
                role: ConversationRole::Assistant,
                created_at: "2026-12-25T01:00:05Z".to_owned(),
                text: "Done checking.".to_owned(),
            },
        ]
    );

    let claude_jsonl = [
        r#"{"type":"user","uuid":"u1","isSidechain":false,"timestamp":"2026-12-25T01:01:00Z","message":{"role":"user","content":"Check tests"}}"#,
        r#"{"type":"user","uuid":"u_tool","isSidechain":false,"timestamp":"2026-12-25T01:01:01Z","message":{"role":"user","content":[{"type":"tool_result","tool_use_id":"t1","content":"ok"}]}}"#,
        r#"{"type":"assistant","isSidechain":false,"timestamp":"2026-12-25T01:01:02Z","message":{"id":"m1","stop_reason":"end_turn","content":[{"type":"text","text":"Tests pass."}]}}"#,
    ]
    .join("\n");
    assert_eq!(
        extract_claude_conversation(&claude_jsonl),
        vec![
            ConversationEntry {
                id: "u1".to_owned(),
                role: ConversationRole::User,
                created_at: "2026-12-25T01:01:00Z".to_owned(),
                text: "Check tests".to_owned(),
            },
            ConversationEntry {
                id: "m1".to_owned(),
                role: ConversationRole::Assistant,
                created_at: "2026-12-25T01:01:02Z".to_owned(),
                text: "Tests pass.".to_owned(),
            },
        ]
    );

    let codex_jsonl = [
        r#"{"timestamp":"2026-12-25T02:00:00Z","type":"event_msg","payload":{"type":"task_started","turn_id":"t1"}}"#,
        r#"{"timestamp":"2026-12-25T02:00:01Z","type":"response_item","payload":{"id":"u-1","type":"message","role":"user","content":[{"type":"input_text","text":"Fix bug"}]}}"#,
        r#"{"timestamp":"2026-12-25T02:00:01Z","type":"event_msg","payload":{"type":"user_message","message":"Fix bug"}}"#,
        r#"{"timestamp":"2026-12-25T02:00:02Z","type":"response_item","payload":{"id":"a-1","type":"message","role":"assistant","phase":"final_answer","content":[{"type":"output_text","text":"Bug fixed."}]}}"#,
        r#"{"timestamp":"2026-12-25T02:00:03Z","type":"event_msg","payload":{"type":"task_complete","turn_id":"t1","last_agent_message":"Bug fixed."}}"#,
    ]
    .join("\n");
    assert_eq!(
        extract_codex_conversation(&codex_jsonl),
        vec![
            ConversationEntry {
                id: "u-1".to_owned(),
                role: ConversationRole::User,
                created_at: "2026-12-25T02:00:01Z".to_owned(),
                text: "Fix bug".to_owned(),
            },
            ConversationEntry {
                id: "a-1".to_owned(),
                role: ConversationRole::Assistant,
                created_at: "2026-12-25T02:00:02Z".to_owned(),
                text: "Bug fixed.".to_owned(),
            },
        ]
    );
}
