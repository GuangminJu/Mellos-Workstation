use std::fs;
use std::path::PathBuf;

use mellos_adapters::adapter::{
    AdapterError, AgentAdapter, HeadlessReviewRequest, HookVerdict, LaunchRequest,
    LoopbackDaemonUrl, SecretEnvVar, SessionStartMode, evaluate_bare_run_passthrough,
    render_hook_output, resolve_adapter,
};
use mellos_adapters::agy::AgyAdapter;
use mellos_adapters::capabilities::{HookDecisionFormat, ImageDeliveryMode};
use mellos_adapters::claude::ClaudeAdapter;
use mellos_adapters::codex::{CodexAdapter, resolve_windows_codex_command};
use mellos_adapters::generic::{AgentsConfigError, CustomAgentRegistry};
use mellos_adapters::handoff::{
    FailoverTrigger, HandoffContext, HandoffDocument, HandoffError, plan_failover_hotswap,
};
use mellos_adapters::session_launcher::{
    format_envelope_image_attachments, materialize_runtime_files, runtime_dir_for_session,
    write_handoff_file,
};
use mellos_core::data::node::{AgentKind, BoundaryLevel, GitMode, NodeId};
use mellos_core::data::text::NonEmptyText;
use tempfile::TempDir;

fn base_request(runtime_dir: PathBuf, work_dir: PathBuf) -> LaunchRequest {
    LaunchRequest {
        node_id: NodeId::parse("source/game-core").unwrap(),
        mellos_session_id: NonEmptyText::parse("sess_01").unwrap(),
        working_dir: work_dir,
        runtime_dir,
        mellos_bin: PathBuf::from("C:/Tools/mellos.exe"),
        daemon_url: LoopbackDaemonUrl::parse("http://127.0.0.1:47890").unwrap(),
        start_mode: SessionStartMode::Fresh,
        initial_prompt: Some("Check open work orders".to_owned()),
        system_prompt_appendix: Some("Follow Mellos Coding strictly.".to_owned()),
        additional_dirs: vec![PathBuf::from("C:/Projects/AGame/Source/Shared")],
        image_attachments: vec![PathBuf::from("C:/Temp/clip_01.png")],
        model_override: None,
        use_native_sandbox: true,
        bypass_hook_trust: true,
    }
}

#[test]
fn agy_adapter_uses_verified_flags_and_envelope_screenshot_fallback() {
    let tmp = TempDir::new().unwrap();
    let mut req = base_request(tmp.path().join("rt"), tmp.path().join("work"));
    req.start_mode = SessionStartMode::ResumeById(NonEmptyText::parse("conv_abc").unwrap());

    let adapter = AgyAdapter::default();
    let caps = adapter.capabilities();
    assert_eq!(caps.hook_format, HookDecisionFormat::AgyExit0Json);
    assert_eq!(caps.image_delivery_mode(), ImageDeliveryMode::EnvelopePathReference);
    assert_eq!(
        caps.effective_boundary_level(GitMode::SingleWorktree),
        BoundaryLevel::Strict
    );

    let token = SecretEnvVar::new("MELLOS_TOKEN", "tok_secret_0123456789").unwrap();
    let spec = adapter.build_interactive_launch(&req, token).unwrap();

    assert!(spec.args.contains(&"--no-server".to_owned()));
    assert!(spec.args.contains(&"--settings".to_owned()));
    assert!(spec.args.contains(&"--sandbox".to_owned()));
    assert!(spec.args.contains(&"--add-dir".to_owned()));
    assert!(spec.args.contains(&"--conversation".to_owned()));
    assert!(spec.args.contains(&"conv_abc".to_owned()));
    assert!(spec.args.contains(&"--prompt-interactive".to_owned()));
    assert!(!spec.args.contains(&"--image".to_owned()));
    assert_eq!(spec.image_attachments_via_envelope.len(), 1);
    assert_eq!(spec.env.get("MELLOS_MODULE_ID").map(String::as_str), Some("source/game-core"));
    assert_eq!(spec.env.get("MELLOS_SESSION_ID").map(String::as_str), Some("sess_01"));
    assert_eq!(
        spec.env.get("MELLOS_DAEMON_URL").map(String::as_str),
        Some("http://127.0.0.1:47890")
    );
    assert!(!format!("{spec:?}").contains("tok_secret_0123456789"));
}

#[test]
fn agy_hook_deny_exits_zero_with_fail_open_json_and_bare_run_passes_through() {
    let passthrough = evaluate_bare_run_passthrough(None).unwrap();
    assert_eq!(passthrough.exit_code, 0);
    assert_eq!(passthrough.stdout, "");
    assert!(evaluate_bare_run_passthrough(Some("tok_live_1234567890")).is_none());

    let deny = HookVerdict::Deny {
        reason: NonEmptyText::parse("Outside GameCore subtree").unwrap(),
        suggested_tool: Some(NonEmptyText::parse("open_work_order").unwrap()),
        suggested_to_node: Some(NodeId::parse("source/rendering").unwrap()),
    };

    let agy_out = render_hook_output(HookDecisionFormat::AgyExit0Json, &deny);
    assert_eq!(agy_out.exit_code, 0);
    let parsed: serde_json::Value = serde_json::from_str(&agy_out.stdout).unwrap();
    assert_eq!(parsed["decision"], "deny");
    assert_eq!(parsed["reason"], "Outside GameCore subtree");
    assert_eq!(parsed["suggested_action"]["tool"], "open_work_order");
    assert_eq!(parsed["suggested_action"]["to_node"], "source/rendering");

    let strict_out = render_hook_output(HookDecisionFormat::Exit2OrJson, &deny);
    assert_eq!(strict_out.exit_code, 2);
}

#[test]
fn codex_adapter_uses_native_image_flag_isolated_codex_home_and_ps1_shim_resolution() {
    let tmp = TempDir::new().unwrap();
    let user_codex = tmp.path().join("user_codex");
    fs::create_dir_all(&user_codex).unwrap();
    fs::write(user_codex.join("auth.json"), r#"{"token":"ok"}"#).unwrap();

    // Test .ps1 fallback to powershell.exe when no sibling .cmd exists
    let ps1_only = tmp.path().join("codex.ps1");
    fs::write(&ps1_only, "# shim").unwrap();
    let (prog, prefix) = resolve_windows_codex_command(&ps1_only);
    assert_eq!(prog, PathBuf::from("powershell.exe"));
    assert!(prefix.contains(&"-NoProfile".to_owned()));
    assert!(prefix.contains(&"-File".to_owned()));

    // Test sibling .cmd preferred when present
    let cmd_sibling = tmp.path().join("codex.cmd");
    fs::write(&cmd_sibling, "@echo off").unwrap();
    let (prog2, prefix2) = resolve_windows_codex_command(&ps1_only);
    assert_eq!(prog2, cmd_sibling);
    assert_eq!(prefix2, Vec::<String>::new());

    let runtime_dir = runtime_dir_for_session(tmp.path(), &NonEmptyText::parse("sess_01").unwrap()).unwrap();
    let mut req = base_request(runtime_dir.clone(), tmp.path().join("work"));
    req.start_mode = SessionStartMode::ResumeById(NonEmptyText::parse("uuid-1234").unwrap());

    let adapter = CodexAdapter::new(ps1_only, Some(user_codex));
    assert_eq!(
        adapter.capabilities().image_delivery_mode(),
        ImageDeliveryMode::CliImageFlag
    );

    let token = SecretEnvVar::new("MELLOS_TOKEN", "tok_codex_9876543210").unwrap();
    let spec = adapter.build_interactive_launch(&req, token).unwrap();

    assert_eq!(spec.args[0], "resume");
    assert!(spec.args.contains(&"--no-daemon".to_owned()));
    assert!(spec.args.contains(&"-C".to_owned()));
    assert!(spec.args.contains(&"-i".to_owned()));
    assert!(spec.args.contains(&"C:/Temp/clip_01.png".to_owned()));
    // `--` MUST separate variadic `-i <FILE>...` from positional `uuid-1234` and prompt
    let sep_pos = spec.args.iter().position(|a| a == "--").unwrap();
    let img_pos = spec.args.iter().position(|a| a == "-i").unwrap();
    let id_pos = spec.args.iter().position(|a| a == "uuid-1234").unwrap();
    assert!(img_pos < sep_pos && sep_pos < id_pos);
    assert_eq!(spec.image_attachments_via_envelope, Vec::<PathBuf>::new());
    assert!(spec.env.contains_key("CODEX_HOME"));

    let materialized = materialize_runtime_files(&runtime_dir, &spec).unwrap();
    assert_eq!(materialized.written_files.len(), 2);
    assert!(materialized.copied_auth_seed.is_some());
    assert!(runtime_dir.join("codex_home").join("auth.json").is_file());
    assert!(runtime_dir.join("codex_home").join("hooks.json").is_file());
    assert!(runtime_dir.join("codex_home").join("config.toml").is_file());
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
    assert!(codex_spec.args.contains(&"-s".to_owned()));
    assert!(codex_spec.args.contains(&"read-only".to_owned()));
    assert!(codex_spec.args.contains(&"--json".to_owned()));
    assert!(codex_spec.args.contains(&"--ephemeral".to_owned()));

    let claude_spec = ClaudeAdapter::default().build_headless_review(&review_req).unwrap();
    assert!(claude_spec.args.contains(&"--print".to_owned()));
    assert!(claude_spec.args.contains(&"--no-session-persistence".to_owned()));
    assert!(claude_spec.args.contains(&"--tools".to_owned()));
    assert!(claude_spec.args.contains(&"Read,Grep,Glob".to_owned()));
}

#[test]
fn claude_adapter_injects_ephemeral_settings_mcp_and_append_system_prompt() {
    let tmp = TempDir::new().unwrap();
    let mut req = base_request(tmp.path().join("rt"), tmp.path().join("work"));
    req.start_mode = SessionStartMode::ResumeLast;

    let adapter = ClaudeAdapter::new(PathBuf::from("claude"), true);
    assert_eq!(
        adapter.capabilities().effective_boundary_level(GitMode::SingleWorktree),
        BoundaryLevel::Guarded
    );
    assert_eq!(
        adapter.capabilities().effective_boundary_level(GitMode::PerNodeWorktree),
        BoundaryLevel::Strict
    );

    let token = SecretEnvVar::new("MELLOS_TOKEN", "tok_claude_1234567890").unwrap();
    let spec = adapter.build_interactive_launch(&req, token).unwrap();

    assert!(spec.args.contains(&"--settings".to_owned()));
    assert!(spec.args.contains(&"--mcp-config".to_owned()));
    assert!(spec.args.contains(&"--append-system-prompt".to_owned()));
    assert!(spec.args.contains(&"--system-prompt-snapshot".to_owned()));
    assert!(spec.args.contains(&"off".to_owned()));
    assert!(spec.args.contains(&"--continue".to_owned()));
    assert_eq!(spec.image_attachments_via_envelope.len(), 1);
    let formatted = format_envelope_image_attachments(&spec.image_attachments_via_envelope);
    assert!(formatted.contains("[IMAGE_ATTACHMENT: C:/Temp/clip_01.png]"));

    // Fresh session with `--add-dir` + initial_prompt MUST emit `--` before prompt so variadic `--add-dir` cannot gobble it
    let fresh_req = base_request(tmp.path().join("rt2"), tmp.path().join("work2"));
    let fresh_tok = SecretEnvVar::new("MELLOS_TOKEN", "tok_claude_fresh_123456").unwrap();
    let fresh_spec = adapter.build_interactive_launch(&fresh_req, fresh_tok).unwrap();
    let add_dir_pos = fresh_spec.args.iter().position(|a| a == "--add-dir").unwrap();
    let sep_pos = fresh_spec.args.iter().position(|a| a == "--").unwrap();
    let prompt_pos = fresh_spec
        .args
        .iter()
        .position(|a| a == "Check open work orders")
        .unwrap();
    assert!(add_dir_pos < sep_pos && sep_pos < prompt_pos);
}

#[test]
fn generic_agents_toml_boundary_parser_validates_strictly_and_rejects_bad_configs() {
    let valid_toml = r#"
schema_version = 1

[agents.aider]
program = "aider"
start_args = ["--dir", "{dir}", "{prompt}"]
resume_args = ["--dir", "{dir}", "--restore", "{session_id}"]
supports_hooks = false
supports_mcp = false
env = { AIDER_DARK_MODE = "true" }
"#;

    let registry = CustomAgentRegistry::parse_toml(valid_toml).unwrap();
    assert_eq!(registry.len(), 1);
    let kind = AgentKind::parse("aider").unwrap();
    let adapter = resolve_adapter(&kind, &registry).unwrap();
    assert_eq!(
        adapter.capabilities().effective_boundary_level(GitMode::SingleWorktree),
        BoundaryLevel::Audited
    );

    let tmp = TempDir::new().unwrap();
    let req = base_request(tmp.path().join("rt"), tmp.path().join("work"));
    let token = SecretEnvVar::new("MELLOS_TOKEN", "tok_generic_12345678").unwrap();
    let spec = adapter.build_interactive_launch(&req, token).unwrap();
    assert_eq!(spec.program, PathBuf::from("aider"));
    assert_eq!(spec.env.get("AIDER_DARK_MODE").map(String::as_str), Some("true"));
    assert!(spec.env.contains_key("MELLOS_CLI_BIN"));

    // Reject reserved built-in override and MELLOS_* env spoofing
    let bad_builtin = r#"
schema_version = 1
[agents.codex]
program = "fake"
"#;
    assert!(matches!(
        CustomAgentRegistry::parse_toml(bad_builtin),
        Err(AgentsConfigError::InvalidAgentName { .. })
    ));

    let bad_env = r#"
schema_version = 1
[agents.mybot]
program = "mybot"
env = { MELLOS_TOKEN = "spoofed" }
"#;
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
