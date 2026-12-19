use std::fs;
use std::path::PathBuf;

use mellos_adapters::adapter::{
    AdapterError, AgentAdapter, HeadlessReviewRequest, LaunchRequest, LoopbackDaemonUrl,
    McpBridgeConfig, SecretEnvVar, SessionStartMode, resolve_adapter,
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
        mcp_bridge: None,
    }
}

fn launch_args(adapter: &dyn AgentAdapter, req: &LaunchRequest) -> Result<Vec<String>, AdapterError> {
    let token = SecretEnvVar::new("MELLOS_TOKEN", "tok_0123456789abcdef").unwrap();
    adapter.build_interactive_launch(req, token).map(|spec| {
        assert!(spec.ephemeral_files.is_empty(), "an interactive launch writes no agent config");
        assert_eq!(spec.env.get("MELLOS_LAUNCH_ID").map(String::as_str), Some("launch_01"));
        spec.args
    })
}

fn has(args: &[String], flag: &str) -> bool {
    args.iter().any(|a| a == flag)
}

#[test]
fn built_in_agents_launch_without_permission_prompts_and_continue_per_directory() {
    let claude = launch_args(&ClaudeAdapter::default(), &request(SessionStartMode::Fresh, false)).unwrap();
    assert_eq!(claude[..2], ["--permission-mode", "bypassPermissions"]);
    assert!(!has(&claude, "--continue"));
    let claude = launch_args(&ClaudeAdapter::default(), &request(SessionStartMode::ContinueLastInDir, false)).unwrap();
    assert!(has(&claude, "--continue"));

    let agy = launch_args(&AgyAdapter::default(), &request(SessionStartMode::ContinueLastInDir, false)).unwrap();
    assert!(has(&agy, "--dangerously-skip-permissions"));
    assert!(has(&agy, "--continue"));
    assert!(!has(&agy, "--sandbox"));

    let codex = launch_args(&CodexAdapter::default(), &request(SessionStartMode::ContinueLastInDir, false)).unwrap();
    assert_eq!(codex[..2], ["resume", "--last"]);
    assert!(has(&codex, "--dangerously-bypass-approvals-and-sandbox"));
}

#[test]
fn the_sandbox_is_the_agents_own_and_refused_where_it_has_none() {
    let agy = launch_args(&AgyAdapter::default(), &request(SessionStartMode::Fresh, true)).unwrap();
    assert!(has(&agy, "--sandbox") && has(&agy, "--dangerously-skip-permissions"));

    let codex = launch_args(&CodexAdapter::default(), &request(SessionStartMode::Fresh, true)).unwrap();
    assert!(!has(&codex, "--dangerously-bypass-approvals-and-sandbox"));
    let policy = codex.iter().position(|a| a == "-a").unwrap();
    assert_eq!(codex[policy + 1], "never");
    let mode = codex.iter().position(|a| a == "-s").unwrap();
    assert_eq!(codex[mode + 1], "workspace-write");

    assert!(matches!(
        launch_args(&ClaudeAdapter::default(), &request(SessionStartMode::Fresh, true)),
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

    let codex_spec = CodexAdapter::default().build_headless_review(&review_req).unwrap();
    assert_eq!(codex_spec.args[0], "exec");
    assert!(has(&codex_spec.args, "read-only"));
    assert!(has(&codex_spec.args, "--ephemeral"));

    let claude_spec = ClaudeAdapter::default().build_headless_review(&review_req).unwrap();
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
    let resumed = launch_args(adapter.as_ref(), &request(SessionStartMode::ContinueLastInDir, false)).unwrap();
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
        Err(HandoffError::TooManyLines { actual: 11, max: 10 })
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

#[test]
fn mcp_bridge_wires_claude_and_codex_without_hooks_or_codex_home_mutation() {
    let tmp = TempDir::new().unwrap();
    let runtime_dir = tmp.path().join("rt_launch_01");
    let mellos_bin = PathBuf::from(r"C:\Program Files\Mellos\mellos.exe");

    let mut req = request(SessionStartMode::Fresh, false);
    req.mcp_bridge = Some(McpBridgeConfig {
        mellos_bin: mellos_bin.clone(),
        runtime_dir: runtime_dir.clone(),
    });

    // Capabilities truthfully advertise MCP launch flag & bracketed paste support.
    let claude_caps = ClaudeAdapter::default().capabilities();
    assert!(claude_caps.mcp_via_launch_flag && claude_caps.supports_bracketed_paste);
    let codex_caps = CodexAdapter::default().capabilities();
    assert!(codex_caps.mcp_via_launch_flag && codex_caps.supports_bracketed_paste);
    let agy_caps = AgyAdapter::default().capabilities();
    assert!(!agy_caps.mcp_via_launch_flag && agy_caps.supports_bracketed_paste);

    // Claude emits ephemeral claude-mcp.json + --mcp-config (zero hooks).
    let claude_spec = ClaudeAdapter::default()
        .build_interactive_launch(
            &req,
            SecretEnvVar::new("MELLOS_TOKEN", "tok_claude_mcp_123").unwrap(),
        )
        .unwrap();
    let mcp_flag_idx = claude_spec
        .args
        .iter()
        .position(|a| a == "--mcp-config")
        .expect("Claude should pass --mcp-config when mcp_bridge is Some");
    assert_eq!(
        claude_spec.args[mcp_flag_idx + 1],
        runtime_dir.join("claude-mcp.json").display().to_string()
    );
    assert!(!has(&claude_spec.args, "--settings"));
    assert_eq!(claude_spec.ephemeral_files.len(), 1);
    assert_eq!(claude_spec.ephemeral_files[0].rel_path.as_str(), "claude-mcp.json");
    let mcp_json: serde_json::Value =
        serde_json::from_str(&claude_spec.ephemeral_files[0].content).unwrap();
    assert_eq!(
        mcp_json["mcpServers"]["mellos"]["command"],
        mellos_bin.display().to_string()
    );
    assert_eq!(
        mcp_json["mcpServers"]["mellos"]["args"],
        serde_json::json!(["mcp"])
    );

    // Codex passes -c mcp_servers.mellos.* with ZERO CODEX_HOME override and ZERO secret values on argv.
    let codex_spec = CodexAdapter::default()
        .build_interactive_launch(
            &req,
            SecretEnvVar::new("MELLOS_TOKEN", "tok_codex_secret_never_on_argv").unwrap(),
        )
        .unwrap();
    assert!(!codex_spec.env.contains_key("CODEX_HOME"));
    assert_eq!(codex_spec.ephemeral_files.len(), 0);
    assert!(codex_spec.args.iter().any(|a| {
        a == r"mcp_servers.mellos.command='C:\Program Files\Mellos\mellos.exe'"
    }));
    assert!(codex_spec.args.iter().any(|a| a == "mcp_servers.mellos.args=['mcp']"));
    assert!(
        codex_spec
            .args
            .iter()
            .any(|a| a.starts_with("mcp_servers.mellos.env_vars=[") && a.contains("'MELLOS_TOKEN'"))
    );
    assert!(
        !codex_spec
            .args
            .iter()
            .any(|a| a.contains("tok_codex_secret_never_on_argv"))
    );

    // Agy keeps zero ephemeral files and stays on `mellos tool`.
    let agy_spec = AgyAdapter::default()
        .build_interactive_launch(
            &req,
            SecretEnvVar::new("MELLOS_TOKEN", "tok_agy_123").unwrap(),
        )
        .unwrap();
    assert_eq!(agy_spec.ephemeral_files.len(), 0);
    assert!(!has(&agy_spec.args, "--mcp-config"));

    // Generic custom agents default supports_bracketed_paste = false, configurable to true.
    let custom_toml = r#"
schema_version = 1

[agents.plainbot]
program = "plainbot"
start_args = ["--dir", "{dir}"]

[agents.tuibot]
program = "tuibot"
start_args = ["--dir", "{dir}"]
supports_bracketed_paste = true
"#;
    let reg = CustomAgentRegistry::parse_toml(custom_toml).unwrap();
    let plain_caps = resolve_adapter(&AgentKind::parse("plainbot").unwrap(), &reg)
        .unwrap()
        .capabilities();
    assert!(!plain_caps.supports_bracketed_paste && !plain_caps.mcp_via_launch_flag);
    let tui_caps = resolve_adapter(&AgentKind::parse("tuibot").unwrap(), &reg)
        .unwrap()
        .capabilities();
    assert!(tui_caps.supports_bracketed_paste && !tui_caps.mcp_via_launch_flag);
}
