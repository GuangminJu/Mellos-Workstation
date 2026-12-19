use std::fs;
use std::path::PathBuf;

use mellos_adapters::adapter::{
    AdapterError, AgentAdapter, HeadlessReviewRequest, LaunchRequest, LoopbackDaemonUrl,
    SecretEnvVar, SessionStartMode, resolve_adapter,
};
use mellos_adapters::agy::AgyAdapter;
use mellos_adapters::claude::ClaudeAdapter;
use mellos_adapters::codex::{CodexAdapter, resolve_windows_codex_command};
use mellos_adapters::generic::{AgentsConfigError, CustomAgentRegistry};
use mellos_adapters::handoff::{
    FailoverTrigger, HandoffContext, HandoffDocument, HandoffError, plan_failover_hotswap,
};
use mellos_adapters::session_launcher::write_handoff_file;
use mellos_core::data::node::{AgentKind, NodeId};
use mellos_core::data::text::NonEmptyText;
use tempfile::TempDir;

fn request(start_mode: SessionStartMode, sandbox: bool) -> LaunchRequest {
    LaunchRequest {
        node_id: NodeId::parse("source/game-core").unwrap(),
        launch_id: NonEmptyText::parse("launch_01").unwrap(),
        working_dir: PathBuf::from("C:/Projects/AGame/Source/GameCore"),
        daemon_url: LoopbackDaemonUrl::parse("http://127.0.0.1:47890").unwrap(),
        start_mode,
        additional_dirs: Vec::new(),
        model_override: None,
        sandbox,
    }
}

fn launch_args(
    adapter: &dyn AgentAdapter,
    req: &LaunchRequest,
) -> Result<Vec<String>, AdapterError> {
    let token = SecretEnvVar::new("MELLOS_TOKEN", "tok_0123456789abcdef").unwrap();
    adapter.build_interactive_launch(req, token).map(|spec| {
        assert!(
            spec.ephemeral_files.is_empty(),
            "an interactive launch writes no agent config"
        );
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
    let claude = launch_args(
        &ClaudeAdapter::default(),
        &request(SessionStartMode::Fresh, false),
    )
    .unwrap();
    assert_eq!(claude[..2], ["--permission-mode", "bypassPermissions"]);
    assert!(!has(&claude, "--continue"));
    let claude = launch_args(
        &ClaudeAdapter::default(),
        &request(SessionStartMode::ContinueLastInDir, false),
    )
    .unwrap();
    assert!(has(&claude, "--continue"));

    let agy = launch_args(
        &AgyAdapter::default(),
        &request(SessionStartMode::ContinueLastInDir, false),
    )
    .unwrap();
    assert!(has(&agy, "--dangerously-skip-permissions"));
    assert!(has(&agy, "--continue"));
    assert!(!has(&agy, "--sandbox"));

    let codex_fresh = launch_args(
        &CodexAdapter::default(),
        &request(SessionStartMode::Fresh, false),
    )
    .unwrap();
    assert!(has(&codex_fresh, "--no-daemon"));
    assert!(has(
        &codex_fresh,
        "--dangerously-bypass-approvals-and-sandbox"
    ));
    assert!(has(&codex_fresh, "check_for_update_on_startup=false"));

    let codex = launch_args(
        &CodexAdapter::default(),
        &request(SessionStartMode::ContinueLastInDir, false),
    )
    .unwrap();
    assert_eq!(codex[..2], ["resume", "--last"]);
    assert!(has(&codex, "--no-daemon"));
    assert!(has(&codex, "--dangerously-bypass-approvals-and-sandbox"));
    assert!(has(&codex, "check_for_update_on_startup=false"));
}

#[test]
fn the_sandbox_is_the_agents_own_and_refused_where_it_has_none() {
    let agy = launch_args(
        &AgyAdapter::default(),
        &request(SessionStartMode::Fresh, true),
    )
    .unwrap();
    assert!(has(&agy, "--sandbox") && has(&agy, "--dangerously-skip-permissions"));

    let codex = launch_args(
        &CodexAdapter::default(),
        &request(SessionStartMode::Fresh, true),
    )
    .unwrap();
    assert!(!has(&codex, "--dangerously-bypass-approvals-and-sandbox"));
    let policy = codex.iter().position(|a| a == "-a").unwrap();
    assert_eq!(codex[policy + 1], "never");
    let mode = codex.iter().position(|a| a == "-s").unwrap();
    assert_eq!(codex[mode + 1], "workspace-write");

    assert!(matches!(
        launch_args(
            &ClaudeAdapter::default(),
            &request(SessionStartMode::Fresh, true)
        ),
        Err(AdapterError::SandboxUnsupported { .. })
    ));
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
fn codex_and_claude_headless_review_specs_are_strictly_read_only() {
    let tmp = TempDir::new().unwrap();
    let review_req = HeadlessReviewRequest {
        working_dir: tmp.path().to_path_buf(),
        runtime_dir: tmp.path().join("rt"),
        prompt: NonEmptyText::parse("Inspect diff for hardcodes").unwrap(),
        json_schema: NonEmptyText::parse(r#"{"type":"object"}"#).unwrap(),
        model_override: None,
    };

    let codex_spec = CodexAdapter::default()
        .build_headless_review(&review_req)
        .unwrap();
    assert_eq!(codex_spec.args[0], "exec");
    assert!(has(&codex_spec.args, "read-only"));
    assert!(has(&codex_spec.args, "--ephemeral"));

    let claude_spec = ClaudeAdapter::default()
        .build_headless_review(&review_req)
        .unwrap();
    assert!(has(&claude_spec.args, "--no-session-persistence"));
    assert!(has(&claude_spec.args, "Read,Grep,Glob"));
}

#[test]
fn custom_agents_declare_continue_and_sandbox_arguments_or_refuse_them() {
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

    let fresh = launch_args(adapter.as_ref(), &request(SessionStartMode::Fresh, false)).unwrap();
    assert_eq!(fresh[2], "C:/Projects/AGame/Source/GameCore");
    let resumed = launch_args(
        adapter.as_ref(),
        &request(SessionStartMode::ContinueLastInDir, false),
    )
    .unwrap();
    assert!(has(&resumed, "--restore-chat-history"));
    assert!(matches!(
        launch_args(adapter.as_ref(), &request(SessionStartMode::Fresh, true)),
        Err(AdapterError::SandboxUnsupported { .. })
    ));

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
fn handoff_enforces_ten_line_cap_and_failover_hotswap_selects_backup() {
    let eleven: Vec<String> = (1..=11).map(|i| format!("Line {i}")).collect();
    assert!(matches!(
        HandoffDocument::from_strict_lines(&eleven),
        Err(HandoffError::TooManyLines {
            actual: 11,
            max: 10
        })
    ));
    assert!(matches!(
        HandoffDocument::from_strict_lines(&["   ".to_owned()]),
        Err(HandoffError::EmptySummary)
    ));

    let ctx = HandoffContext {
        node_id: NodeId::parse("source/game-core").unwrap(),
        reason: NonEmptyText::parse("rate_limit_429").unwrap(),
        current_objective: Some("Extract generic attribute modifier".to_owned()),
        open_orders: vec!["ord_12: Adopt IAttributeSet v2".to_owned()],
        active_thoughts: vec!["tht_01: Generality erosion on slot 3".to_owned()],
        changed_files: vec![
            "Source/GameCore/A.cpp".to_owned(),
            "Source/GameCore/B.cpp".to_owned(),
            "Source/GameCore/C.cpp".to_owned(),
            "Source/GameCore/D.cpp".to_owned(),
            "Source/GameCore/E.cpp".to_owned(),
        ],
        extra_notes: (0..10).map(|i| format!("Extra note {i}")).collect(),
    };

    let plan = plan_failover_hotswap(
        &AgentKind::Claude,
        &[AgentKind::Codex, AgentKind::Agy],
        None,
        FailoverTrigger::RateLimit429,
        &ctx,
    )
    .unwrap();
    assert_eq!(plan.target_agent, AgentKind::Codex);
    assert!(plan.handoff.lines().len() <= 10);

    let tmp = TempDir::new().unwrap();
    let written = write_handoff_file(tmp.path(), &plan.handoff).unwrap();
    assert!(written.ends_with(".mellos\\HANDOFF.md") || written.ends_with(".mellos/HANDOFF.md"));
    assert!(fs::read_to_string(&written).unwrap().lines().count() <= 10);

    assert!(matches!(
        plan_failover_hotswap(
            &AgentKind::Claude,
            &[],
            None,
            FailoverTrigger::ProcessCrash,
            &ctx,
        ),
        Err(HandoffError::NoFallbackAgentAvailable { .. })
    ));
}
