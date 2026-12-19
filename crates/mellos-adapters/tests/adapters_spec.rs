use std::fs;
use std::path::PathBuf;

use mellos_adapters::adapter::{
    AdapterError, AgentAdapter, LaunchRequest, LoopbackDaemonUrl, SecretEnvVar, SessionStartMode,
    resolve_adapter,
};
use mellos_adapters::agy::AgyAdapter;
use mellos_adapters::claude::{ClaudeAdapter, claude_project_folder, claude_trusts_folder};
use mellos_adapters::codex::{CodexAdapter, resolve_windows_codex_command};
use mellos_adapters::generic::{AgentsConfigError, CustomAgentRegistry};
use mellos_core::data::node::{AgentKind, NodeId};
use mellos_core::data::text::NonEmptyText;
use tempfile::TempDir;

fn request(start_mode: SessionStartMode) -> LaunchRequest {
    LaunchRequest {
        node_id: NodeId::parse("source/game-core").unwrap(),
        launch_id: NonEmptyText::parse("launch_01").unwrap(),
        working_dir: PathBuf::from("C:/Projects/AGame/Source/GameCore"),
        brief_file: PathBuf::from("C:/Projects/AGame/Source/GameCore/.mellos/BRIEF.md"),
        daemon_url: LoopbackDaemonUrl::parse("http://127.0.0.1:47890").unwrap(),
        start_mode,
    }
}

fn launch_args(
    adapter: &dyn AgentAdapter,
    req: &LaunchRequest,
) -> Result<Vec<String>, AdapterError> {
    let token = SecretEnvVar::new("MELLOS_TOKEN", "tok_0123456789abcdef").unwrap();
    adapter.build_interactive_launch(req, token).map(|spec| {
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

    let agy = launch_args(
        &AgyAdapter::default(),
        &request(SessionStartMode::ContinueLastInDir),
    )
    .unwrap();
    assert!(has(&agy, "--dangerously-skip-permissions"));
    assert!(has(&agy, "--continue"));

    let codex_fresh =
        launch_args(&CodexAdapter::default(), &request(SessionStartMode::Fresh)).unwrap();
    assert!(has(&codex_fresh, "--no-daemon"));
    assert!(has(
        &codex_fresh,
        "--dangerously-bypass-approvals-and-sandbox"
    ));
    assert!(has(&codex_fresh, "check_for_update_on_startup=false"));

    let codex = launch_args(
        &CodexAdapter::default(),
        &request(SessionStartMode::ContinueLastInDir),
    )
    .unwrap();
    assert_eq!(codex[..2], ["resume", "--last"]);
    assert!(has(&codex, "--no-daemon"));
    assert!(has(&codex, "--dangerously-bypass-approvals-and-sandbox"));
    assert!(has(&codex, "check_for_update_on_startup=false"));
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
