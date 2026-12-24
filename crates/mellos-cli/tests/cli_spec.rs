use std::collections::BTreeSet;
use std::path::Path;

use clap::{CommandFactory, Parser};
use mellos_core::data::daemon_location::LoopbackDaemonUrl;
use mellos_core::data::paths::RelDirPath;
use mellos_core::data::tree::TreeTopology;
use mellos_core::parse::node_parser::parse_node_toml;
use mellos_core::parse::project_parser::parse_project_toml;

use mellos_cli::credentials::{RedactedDaemonKey, RedactedSessionToken};
use mellos_cli::daemon_client::{
    AgentDaemonClient, AgentToolResponse, BossDaemonClient, DaemonClientError, DaemonDiscovery,
    OpenPathResponse,
};
use mellos_cli::init_cmd::{InitError, InitOptions, run_init_command};
use mellos_cli::open_cmd::{
    OpenCommandOutcome, OpenOptions, build_desktop_launch_args, normalize_open_path,
    run_open_command,
};
use mellos_cli::tool_catalog::all_tools;
use mellos_cli::tool_cmds::{ToolCommand, ToolInvocation, execute_tool_invocation};
use mellos_cli::{
    CLAUDE_READS_ERROR_OUTPUT, Cli, CliCommand, parse_agent_choice, render_agent_tool_response,
};
use serde_json::json;
use tempfile::tempdir;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

async fn spawn_one_shot_http_server(
    response_status: &'static str,
    response_body: String,
) -> (String, tokio::task::JoinHandle<String>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let handle = tokio::spawn(async move {
        let (mut socket, _) = listener.accept().await.unwrap();
        let mut buf = vec![0u8; 16 * 1024];
        let n = socket.read(&mut buf).await.unwrap();
        let captured = String::from_utf8_lossy(&buf[..n]).into_owned();
        let reply = format!(
            "HTTP/1.1 {response_status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{response_body}",
            response_body.len()
        );
        socket.write_all(reply.as_bytes()).await.unwrap();
        captured
    });
    (format!("http://{addr}"), handle)
}

#[derive(Debug, Parser)]
struct ToolOnlyCli {
    #[command(subcommand)]
    _tool: ToolCommand,
}

#[test]
fn credentials_redacted_and_discovery_enforces_loopback() {
    let key = RedactedDaemonKey::parse("daemon_key_0123456789abcdef").unwrap();
    assert_eq!(format!("{key:?}"), "RedactedDaemonKey([REDACTED])");
    assert!(!format!("{key:?}").contains("0123456789"));

    let tok = RedactedSessionToken::parse("session_tok_secret_987654").unwrap();
    assert_eq!(format!("{tok:?}"), "RedactedSessionToken([REDACTED])");
    assert!(!format!("{tok:?}").contains("987654"));

    let boss = BossDaemonClient::new(
        LoopbackDaemonUrl::parse("http://127.0.0.1:47890").unwrap(),
        key,
    )
    .unwrap();
    assert_eq!(boss.base_url().as_str(), "http://127.0.0.1:47890");

    let err = DaemonDiscovery::parse_json(
        r#"{"host":"0.0.0.0","port":47890,"pid":123,"protocol_version":"1.0"}"#,
    )
    .unwrap_err();
    assert!(matches!(err, DaemonClientError::NonLoopbackHost { .. }));

    let ok = DaemonDiscovery::parse_json(
        r#"{"host":"127.0.0.1","port":47890,"pid":42,"version":"1.0.0"}"#,
    )
    .unwrap();
    assert_eq!(ok.base_url.as_str(), "http://127.0.0.1:47890");
    assert_eq!(ok.pid, 42);
}

#[test]
fn tool_catalog_matches_every_public_tool_command_and_required_arguments() {
    let catalog = all_tools();
    let names: Vec<&str> = catalog.iter().map(|tool| tool.name).collect();
    assert_eq!(
        names,
        [
            "inbox",
            "tell_superior",
            "tell_subordinate",
            "tell_peer",
            "read_screen",
            "press_keys",
            "confirm_started",
            "report_status",
            "create_unit",
            "set_agent",
            "get_tree"
        ]
    );

    let cmd = ToolOnlyCli::command();
    let mut public_cli_tools = BTreeSet::new();
    for sub in cmd.get_subcommands() {
        let cli_name = sub.get_name();
        let tool_name = cli_name.replace('-', "_");
        if sub.is_hide_set() {
            assert!(
                !catalog.iter().any(|entry| entry.name == tool_name),
                "hidden hook command '{cli_name}' must not appear in tool_catalog"
            );
            continue;
        }

        public_cli_tools.insert(tool_name.clone());
        let entry = catalog
            .iter()
            .find(|entry| entry.name == tool_name)
            .unwrap_or_else(|| {
                panic!("public ToolCommand '{cli_name}' is missing from tool_catalog")
            });
        assert!(
            entry.command.starts_with(&format!("mellos {cli_name}")),
            "tool_catalog command '{}' does not match CLI subcommand '{cli_name}'",
            entry.command
        );

        let cli_required: BTreeSet<String> = sub
            .get_arguments()
            .filter(|arg| arg.is_required_set())
            .map(|arg| arg.get_id().as_str().replace('-', "_"))
            .collect();
        let schema_required: BTreeSet<String> = entry.input_schema["required"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|v| v.as_str().map(str::to_owned))
            .collect();
        assert_eq!(
            cli_required, schema_required,
            "required fields drifted between ToolCommand and tool_catalog for '{tool_name}'"
        );
    }

    let catalog_set: BTreeSet<String> = catalog.iter().map(|t| t.name.to_owned()).collect();
    assert_eq!(catalog_set, public_cli_tools);

    let press_keys = catalog
        .iter()
        .find(|tool| tool.name == "press_keys")
        .unwrap();
    assert!(
        press_keys.description.contains("text to type"),
        "press_keys description should document text-to-type support: {}",
        press_keys.description
    );
}

#[test]
fn removed_subcommands_and_flags_are_rejected_by_cli() {
    assert!(Cli::try_parse_from(["mellos", "attach", "pty_01"]).is_err());
    assert!(Cli::try_parse_from(["mellos", "ide-snippet", "vscode"]).is_err());
    assert!(Cli::try_parse_from(["mellos", "open", ".", "--terminal"]).is_err());
}

#[tokio::test]
async fn a_tool_command_is_forwarded_to_the_daemon_with_the_agent_token() {
    let parsed = Cli::try_parse_from([
        "mellos",
        "tell-subordinate",
        "--to",
        "source/game-core",
        "--body",
        "Add the dodge roll.",
    ])
    .unwrap();
    let invocation: ToolInvocation = match parsed.command {
        CliCommand::Tool(command) => command.into(),
        other => panic!("unexpected command {other:?}"),
    };
    assert_eq!(invocation.tool_name, "tell_subordinate");
    assert_eq!(invocation.payload["to"], "source/game-core");

    assert!(Cli::try_parse_from(["mellos", "report-program-activity", "blocked"]).is_err());

    let reply = json!({
        "ok": true,
        "tool": "tell_subordinate",
        "result": { "message": { "id": "msg_cli_1" } }
    })
    .to_string();
    let (daemon_url, server_handle) = spawn_one_shot_http_server("200 OK", reply).await;
    let client = AgentDaemonClient::new(
        LoopbackDaemonUrl::parse(&daemon_url).unwrap(),
        RedactedSessionToken::parse("tok_cli_subcmd_01").unwrap(),
    )
    .unwrap();
    let resp = execute_tool_invocation(&client, &invocation).await.unwrap();
    assert!(resp.ok);
    assert_eq!(resp.result["message"]["id"], "msg_cli_1");
    let captured = server_handle.await.unwrap();
    assert!(captured.contains("POST /api/v1/agent/tool/tell_subordinate"));
    assert!(
        captured
            .to_ascii_lowercase()
            .contains("authorization: bearer tok_cli_subcmd_01")
    );
}

#[test]
fn agent_tool_rendering_respects_hook_exit_codes_and_text_formats() {
    let wait_call = render_agent_tool_response(
        "wait_for_messages",
        &AgentToolResponse {
            ok: true,
            tool: "wait_for_messages".to_owned(),
            result: json!({ "call": "[MELLOS] run mellos inbox" }),
        },
    );
    assert_eq!(wait_call.exit_code, CLAUDE_READS_ERROR_OUTPUT);
    assert_eq!(wait_call.stdout, None);
    assert_eq!(
        wait_call.stderr.as_deref(),
        Some("[MELLOS] run mellos inbox")
    );

    let wait_replaced = render_agent_tool_response(
        "wait_for_messages",
        &AgentToolResponse {
            ok: true,
            tool: "wait_for_messages".to_owned(),
            result: json!({ "call": null }),
        },
    );
    assert_eq!(wait_replaced.exit_code, 0);
    assert_eq!(wait_replaced.stdout, None);
    assert_eq!(wait_replaced.stderr, None);

    let activity = render_agent_tool_response(
        "program_activity",
        &AgentToolResponse {
            ok: true,
            tool: "program_activity".to_owned(),
            result: json!({ "noted": true }),
        },
    );
    assert_eq!(activity.exit_code, 0);
    assert_eq!(activity.stdout, None);

    let compaction = render_agent_tool_response(
        "compaction",
        &AgentToolResponse {
            ok: true,
            tool: "compaction".to_owned(),
            result: json!({ "brief_change": "charter updated" }),
        },
    );
    assert_eq!(compaction.exit_code, 0);
    assert_eq!(compaction.stdout.as_deref(), Some("charter updated"));

    let inbox = render_agent_tool_response(
        "inbox",
        &AgentToolResponse {
            ok: true,
            tool: "inbox".to_owned(),
            result: json!({ "messages": ["msg one", "msg two"] }),
        },
    );
    assert_eq!(inbox.exit_code, 0);
    assert_eq!(inbox.stdout.as_deref(), Some("msg one\n\nmsg two"));
}

#[test]
fn init_writes_a_workspace_that_loads_and_console_choice_accepts_custom_agents() {
    let dir = tempdir().unwrap();
    let options = InitOptions {
        path: dir.path().to_path_buf(),
        name: Some("AGame".to_owned()),
        agent: "codex".to_owned(),
        force: false,
    };

    let outcome = run_init_command(&options).unwrap();
    assert_eq!(outcome.written_files.len(), 3);

    let project_text = std::fs::read_to_string(outcome.mellos_dir.join("project.toml")).unwrap();
    let node_text = std::fs::read_to_string(outcome.mellos_dir.join("node.toml")).unwrap();
    let project = parse_project_toml(&project_text).unwrap();
    assert_eq!(project.name.as_str(), "AGame");
    let root_node = parse_node_toml(RelDirPath::root(), &node_text).unwrap();
    assert_eq!(root_node.agent().as_str(), "codex");
    let topology = TreeTopology::build(vec![root_node]).unwrap();
    assert_eq!(topology.root_id().as_str(), "root");

    let second = run_init_command(&options);
    assert!(matches!(second, Err(InitError::AlreadyInitialized { .. })));

    assert_eq!(parse_agent_choice("").unwrap(), None);
    assert_eq!(parse_agent_choice("1").unwrap().as_deref(), Some("claude"));
    assert_eq!(parse_agent_choice("2").unwrap().as_deref(), Some("codex"));
    assert_eq!(parse_agent_choice("3").unwrap().as_deref(), Some("agy"));
    assert_eq!(
        parse_agent_choice("My-Custom_Agent").unwrap().as_deref(),
        Some("my-custom_agent")
    );
    assert!(parse_agent_choice("bad agent name!").is_err());
}

#[tokio::test]
async fn open_command_routes_unmanaged_directory_with_agent_flag_guidance() {
    let dir = tempdir().unwrap();
    let normalized = normalize_open_path(dir.path()).unwrap();
    assert!(!normalized.contains('\\'));
    assert!(!normalized.starts_with(r"\\?\"));

    let unmanaged_reply = json!({ "outcome": "unmanaged_directory" }).to_string();
    let (daemon_url, server_handle) = spawn_one_shot_http_server("200 OK", unmanaged_reply).await;
    let client = BossDaemonClient::new(
        LoopbackDaemonUrl::parse(&daemon_url).unwrap(),
        RedactedDaemonKey::parse("boss_key_0123456789abcdef").unwrap(),
    )
    .unwrap();

    let outcome = run_open_command(
        &client,
        &OpenOptions {
            path: dir.path().to_path_buf(),
            popup: false,
        },
        Path::new("mellos.exe"),
    )
    .await
    .unwrap();
    let captured = server_handle.await.unwrap();
    assert!(captured.contains("POST /api/v1/open"));
    assert!(
        captured
            .to_ascii_lowercase()
            .contains("x-mellos-key: boss_key_0123456789abcdef")
    );
    match outcome {
        OpenCommandOutcome::UnmanagedDirectory { guidance, .. } => {
            assert!(
                guidance.contains("--agent"),
                "unmanaged guidance must include required --agent flag: {guidance}"
            );
        }
        other => panic!("expected unmanaged directory outcome, got {other:?}"),
    }

    // Verify desktop launch args strictly match apps/desktop/src-tauri/src/window_launch.rs.
    let live_reply = json!({
        "outcome": "attached_live",
        "workspace_id": "ws_agame",
        "node_id": "source/game-core",
        "clicked_rel_path": "Source/GameCore/Combat",
        "agent": "agy",
        "pty_id": "pty_01",
        "session_id": "launch_01",
        "popup_url": "index.html?mode=popup&workspace=ws_agame&node=source%2Fgame-core"
    });
    let OpenPathResponse::AttachedLive(live_resp) = serde_json::from_value(live_reply).unwrap()
    else {
        panic!("an attached_live answer");
    };
    assert_eq!(
        build_desktop_launch_args(&live_resp, true),
        vec![
            "--popup",
            "--workspace",
            "ws_agame",
            "--node",
            "source/game-core",
            "--clicked-path",
            "Source/GameCore/Combat",
        ]
    );
    assert_eq!(
        build_desktop_launch_args(&live_resp, false),
        vec![
            "--workspace",
            "ws_agame",
            "--node",
            "source/game-core",
            "--clicked-path",
            "Source/GameCore/Combat",
        ]
    );
}

#[test]
fn shell_commands_install_icon_when_desktop_present_and_clean_up_on_scratch_key() {
    let parsed_install = Cli::try_parse_from(["mellos", "shell-install", "--popup"]).unwrap();
    assert!(matches!(
        parsed_install.command,
        CliCommand::ShellInstall { popup: true, .. }
    ));
    let parsed_default = Cli::try_parse_from(["mellos", "shell-install"]).unwrap();
    assert!(matches!(
        parsed_default.command,
        CliCommand::ShellInstall { popup: false, .. }
    ));

    #[cfg(windows)]
    {
        use mellos_cli::shell_cmds::{run_shell_install, run_shell_status, run_shell_uninstall};
        use winreg::RegKey;
        use winreg::enums::{HKEY_CURRENT_USER, KEY_READ};

        struct ScratchGuard(String);
        impl Drop for ScratchGuard {
            fn drop(&mut self) {
                let hkcu = RegKey::predef(HKEY_CURRENT_USER);
                let _ = hkcu.delete_subkey_all(&self.0);
            }
        }

        let scratch_base = format!(
            r"Software\MellosWorkstationTest\cli_pid_{}",
            std::process::id()
        );
        let _guard = ScratchGuard(scratch_base.clone());

        let missing_exe = Path::new(r"C:\Tools\Mellos\mellos.exe");
        assert!(run_shell_install(missing_exe, true, Some(&scratch_base)).is_err());

        let install_dir = tempfile::tempdir().unwrap();
        std::fs::write(install_dir.path().join("mellos-open.exe"), b"").unwrap();
        let exe = install_dir.path().join("mellos.exe");

        // Without sibling mellos-desktop.exe, Icon value is omitted.
        let installed = run_shell_install(&exe, false, Some(&scratch_base)).unwrap();
        assert_eq!(installed.installed_subkeys.len(), 4);
        let hkcu = RegKey::predef(HKEY_CURRENT_USER);
        let verb_key = hkcu
            .open_subkey_with_flags(
                format!(r"{scratch_base}\Directory\shell\MellosOpen"),
                KEY_READ,
            )
            .unwrap();
        assert!(verb_key.get_value::<String, _>("Icon").is_err());
        let status = run_shell_status(&exe, false, Some(&scratch_base)).unwrap();
        assert!(status.fully_installed);
        assert_eq!(status.stale_subkeys, Vec::<String>::new());

        // With sibling mellos-desktop.exe, Icon points to mellos-desktop.exe,0.
        let desktop_exe = install_dir.path().join("mellos-desktop.exe");
        std::fs::write(&desktop_exe, b"").unwrap();
        let installed = run_shell_install(&exe, true, Some(&scratch_base)).unwrap();
        assert_eq!(installed.installed_subkeys.len(), 8);
        let icon: String = verb_key.get_value("Icon").unwrap();
        assert_eq!(icon, format!("{},0", desktop_exe.display()));
        let status = run_shell_status(&exe, true, Some(&scratch_base)).unwrap();
        assert!(status.fully_installed);
        assert_eq!(status.stale_subkeys, Vec::<String>::new());

        let removed = run_shell_uninstall(Some(&scratch_base)).unwrap();
        assert_eq!(removed.removed_subkeys.len(), 4);
    }
}
