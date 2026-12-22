use std::fs;
use std::path::PathBuf;

use mellos_adapters::adapter::{
    AdapterError, AgentAdapter, LaunchPlan, LaunchRequest, LoopbackDaemonUrl, SecretEnvVar,
    SessionStartMode, TerminalLaunch, resolve_adapter,
};
use mellos_adapters::agy::{AgyAdapter, agy_conversation_of};
use mellos_adapters::claude::{ClaudeAdapter, claude_project_folder, claude_trusts_folder};
use mellos_adapters::codex::{CodexAdapter, resolve_windows_codex_command};
use mellos_adapters::codex_app_server::{ServerAddress, ThreadId};
use mellos_adapters::generic::{AgentsConfigError, CustomAgentRegistry};
use mellos_core::data::node::{AgentKind, NodeId};
use mellos_core::data::text::NonEmptyText;
use tempfile::TempDir;

fn request(start_mode: SessionStartMode) -> LaunchRequest {
    LaunchRequest {
        node_id: NodeId::parse("source/game-core").unwrap(),
        launch_id: NonEmptyText::parse("launch_01").unwrap(),
        working_dir: PathBuf::from("C:/Projects/AGame/Source/GameCore"),
        brief_folder: PathBuf::from("C:/Data/briefs/source--game-core"),
        daemon_url: LoopbackDaemonUrl::parse("http://127.0.0.1:47890").unwrap(),
        start_mode,
        private_codex_index: None,
        mellos_program: PathBuf::from("C:/Program Files/Mellos/mellos.exe"),
    }
}

fn launch_args(
    adapter: &dyn AgentAdapter,
    req: &LaunchRequest,
) -> Result<Vec<String>, AdapterError> {
    let token = SecretEnvVar::new("MELLOS_TOKEN", "tok_0123456789abcdef").unwrap();
    adapter.plan_launch(req, token).map(|plan| {
        let LaunchPlan::Terminal(TerminalLaunch { spec, .. }) = plan else {
            panic!("the agent runs in its terminal");
        };
        assert_eq!(
            spec.env.get("MELLOS_LAUNCH_ID").map(String::as_str),
            Some("launch_01")
        );
        spec.args
    })
}

fn has(args: &[String], flag: &str) -> bool {
    args.iter().any(|a| a == flag)
}

#[test]
fn built_in_agents_launch_without_permission_prompts_and_continue_per_directory() {
    let claude = launch_args(&ClaudeAdapter::default(), &request(SessionStartMode::Fresh)).unwrap();
    assert_eq!(claude[..2], ["--permission-mode", "bypassPermissions"]);
    assert!(!has(&claude, "--continue"));
    let claude = launch_args(
        &ClaudeAdapter::default(),
        &request(SessionStartMode::ContinueLastInDir),
    )
    .unwrap();
    assert!(has(&claude, "--continue"));

    let agy = launch_args(&AgyAdapter::default(), &request(SessionStartMode::Fresh)).unwrap();
    assert!(has(&agy, "--dangerously-skip-permissions"));
}

#[test]
fn agy_continues_the_conversation_of_exactly_the_units_directory() {
    let record =
        serde_json::json!({ "C:\\Projects\\AGame": "above", "c:\\Projects\\AGame\\Docs": "own" });
    let of = |dir: &str| agy_conversation_of(&record, &PathBuf::from(dir));
    assert_eq!(of("C:/Projects/AGame/Docs").as_deref(), Some("own"));
    assert_eq!(of("C:/Projects/AGame/Source"), None);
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
        let (server, terminal) = launch.secured_with("server-secret", "ab12").unwrap();
        let address = ServerAddress::find_in_output("listening on: ws://127.0.0.1:1\n").unwrap();
        let thread = ThreadId::of_opened_thread(
            "thread/start",
            &serde_json::json!({ "thread": { "id": "th_1" } }),
        )
        .unwrap();
        [server, terminal.showing(&address, &thread)]
    };

    let unlisted = LaunchRequest {
        private_codex_index: Some(PathBuf::from("C:/MellosData/codex-index")),
        ..request(SessionStartMode::Fresh)
    };
    for program in programs(&unlisted) {
        assert_eq!(
            program.env.get("CODEX_SQLITE_HOME").map(String::as_str),
            Some("C:/MellosData/codex-index")
        );
    }
    for program in programs(&request(SessionStartMode::Fresh)) {
        assert_eq!(program.env.get("CODEX_SQLITE_HOME"), None);
    }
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
"#;
    let registry = CustomAgentRegistry::parse_toml(valid_toml).unwrap();
    let adapter = resolve_adapter(&AgentKind::parse("aider").unwrap(), &registry).unwrap();

    let fresh = launch_args(adapter.as_ref(), &request(SessionStartMode::Fresh)).unwrap();
    assert_eq!(fresh[2], "C:/Projects/AGame/Source/GameCore");
    let resumed = launch_args(
        adapter.as_ref(),
        &request(SessionStartMode::ContinueLastInDir),
    )
    .unwrap();
    assert!(has(&resumed, "--restore-chat-history"));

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
        Err(AdapterError::InvalidDaemonUrl { .. })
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
    let trusts = |dir: &str| claude_trusts_folder(&claude_json, std::path::Path::new(dir));
    assert!(trusts(r"D:\GTA7"));
    assert!(trusts(r"D:\GTA7\Simulation\Physics"));
    assert!(!trusts(r"D:\GTA7-copy"));
    assert!(!trusts(r"D:\Other"));
}

#[test]
fn claude_names_a_directorys_conversation_folder_the_way_claude_does() {
    assert_eq!(
        claude_project_folder(std::path::Path::new(r"D:\GTA7\Simulation")),
        "D--GTA7-Simulation"
    );
}

#[test]
fn agy_and_claude_read_the_brief_from_files_and_codex_is_told_it() {
    let brief = "# Brief\n\n- one rule\n";
    let agy = AgyAdapter::default().standing_brief(brief).unwrap();
    assert_eq!(agy[0].text, brief);
    assert_eq!(agy[1].text, "");
    assert_eq!(
        ClaudeAdapter::default().standing_brief(brief).unwrap()[0].text,
        brief
    );
    assert_eq!(
        CodexAdapter::default().standing_brief(brief).unwrap(),
        Vec::new()
    );
}

#[test]
fn a_brief_longer_than_one_agy_rule_file_is_parted_at_a_line_and_one_longer_than_two_is_refused() {
    let line = "章程的一行\n";
    let long = line.repeat(30_000 / line.len());
    let files = AgyAdapter::default().standing_brief(&long).unwrap();
    assert!(files.iter().all(|file| file.text.len() <= 24_000));
    let rest = files[1].text.split_once("\n\n").unwrap().1;
    assert_eq!(format!("{}{rest}", files[0].text), long);

    let too_long = line.repeat(50_000 / line.len());
    assert!(matches!(
        AgyAdapter::default().standing_brief(&too_long),
        Err(AdapterError::BriefTooLong { .. })
    ));
}
