use std::path::Path;
use std::time::Instant;

use clap::Parser;
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use mellos_adapters::adapter::LoopbackDaemonUrl;
use mellos_core::data::paths::RelDirPath;
use mellos_core::data::tree::TreeTopology;
use mellos_core::parse::node_parser::parse_node_toml;
use mellos_core::parse::project_parser::parse_project_toml;
use mellos_core::parse::waiver_parser::parse_waivers_toml;

use mellos_cli::attach_cmd::{
    AttachError, KeyAction, LocalInputEvent, attach_pty, drive_pty_ws_stream, encode_key_event,
};
use mellos_cli::credentials::{
    DaemonRuntimePaths, RedactedDaemonKey, RedactedSessionToken, RedactedWsTicket,
};
use mellos_cli::daemon_client::{
    AgentDaemonClient, BossDaemonClient, DaemonClientError, DaemonDiscovery, OpenOutcomeKind,
    OpenPathResponse,
};
use mellos_cli::hook_cmd::{parse_hook_stdin_request, run_hook_command};
use mellos_cli::init_cmd::{InitError, InitOptions, run_init_command};
use mellos_cli::mcp_catalog::GOVERNANCE_TOOL_NAMES;
use mellos_cli::mcp_server::run_mcp_stdio_loop;
use mellos_cli::open_cmd::{
    OpenCommandOutcome, OpenOptions, build_desktop_launch_args, normalize_open_path,
    run_open_command,
};
use mellos_cli::shell_cmds::{IdeTarget, run_ide_snippet};
use mellos_cli::tool_cmds::{OrderAction, ToolCommandError, ToolInvocation, execute_tool_invocation};
use mellos_cli::{Cli, CliCommand};
use serde_json::{Value, json};
use tempfile::tempdir;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

async fn spawn_one_shot_http_server(
    response_status: &'static str,
    response_body: String,
) -> (
    String,
    tokio::task::JoinHandle<String>,
) {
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

#[test]
fn credentials_redacted_and_discovery_enforces_loopback() {
    let key = RedactedDaemonKey::parse("daemon_key_0123456789abcdef").unwrap();
    assert_eq!(format!("{key:?}"), "RedactedDaemonKey([REDACTED])");
    assert!(!format!("{key:?}").contains("0123456789"));

    let tok = RedactedSessionToken::parse("session_tok_secret_987654").unwrap();
    assert_eq!(format!("{tok:?}"), "RedactedSessionToken([REDACTED])");
    assert!(!format!("{tok:?}").contains("987654"));

    let ticket = RedactedWsTicket::parse("wst_secret+slash/123").unwrap();
    assert_eq!(format!("{ticket:?}"), "RedactedWsTicket([REDACTED])");
    assert!(!format!("{ticket:?}").contains("slash"));

    let boss = BossDaemonClient::new(
        LoopbackDaemonUrl::parse("http://127.0.0.1:47890").unwrap(),
        key,
    )
    .unwrap();
    let pty_id = mellos_pty::protocol::PtyId::parse("pty_01").unwrap();
    let connect_url = boss.ws_pty_connect_url(&pty_id, &ticket);
    assert_eq!(
        connect_url,
        "ws://127.0.0.1:47890/ws/pty/pty_01?ticket=wst_secret%2Bslash%2F123"
    );
    let redacted_url = boss.ws_pty_redacted_url(&pty_id);
    assert_eq!(
        redacted_url,
        "ws://127.0.0.1:47890/ws/pty/pty_01?ticket=[REDACTED]"
    );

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

#[tokio::test]
async fn bare_run_hook_without_mellos_token_allows_immediately_with_zero_network() {
    let temp = tempdir().unwrap();
    let paths = DaemonRuntimePaths::from_dir(temp.path());

    let started = Instant::now();
    let rendered = run_hook_command(
        "agy",
        Some("pre_tool_use"),
        r#"{"tool_name":"WriteFile","tool_input":{"file_path":"C:/Projects/AGame/Source/Foo.cpp"}}"#,
        None,
        Some("http://127.0.0.1:1"),
        &paths,
    )
    .await;
    let elapsed = started.elapsed();

    assert_eq!(rendered.exit_code, 0);
    assert_eq!(rendered.stdout, "");
    assert_eq!(rendered.stderr, "");
    assert!(
        elapsed.as_millis() < 200,
        "bare-run passthrough should complete immediately without network; took {elapsed:?}"
    );
}

#[tokio::test]
async fn managed_hook_renders_agy_exit0_json_and_claude_exit2_against_mock_daemon() {
    let temp = tempdir().unwrap();
    let paths = DaemonRuntimePaths::from_dir(temp.path());
    let deny_body = json!({
        "decision": "deny",
        "reason": "Path 'Source/Rendering/Shader.cpp' belongs to node 'source/rendering'.",
        "suggested_action": {
            "tool": "open_work_order",
            "to_node": "source/rendering"
        },
        "prompt_prefix": null
    })
    .to_string();

    // 1. agy 1.6.0 fail-open hook MUST exit 0 and print {"decision":"deny",...} on stdout.
    let (agy_url, agy_srv) = spawn_one_shot_http_server("200 OK", deny_body.clone()).await;
    let stdin_json = r#"{"tool_name":"WriteFile","tool_input":{"file_path":"C:/AGame/Source/Rendering/Shader.cpp"}}"#;
    let agy_out = run_hook_command(
        "agy",
        Some("pre_tool_use"),
        stdin_json,
        Some("tok_agy_managed_123456"),
        Some(&agy_url),
        &paths,
    )
    .await;
    let captured_agy = agy_srv.await.unwrap();
    assert!(
        captured_agy
            .to_ascii_lowercase()
            .contains("authorization: bearer tok_agy_managed_123456")
    );
    assert!(captured_agy.contains("POST /api/v1/agent/hook"));
    assert!(captured_agy.contains("C:/AGame/Source/Rendering/Shader.cpp"));
    assert_eq!(agy_out.exit_code, 0);
    let agy_stdout_json: Value = serde_json::from_str(&agy_out.stdout).unwrap();
    assert_eq!(agy_stdout_json["decision"], "deny");
    assert_eq!(
        agy_stdout_json["suggested_action"]["to_node"],
        "source/rendering"
    );

    // 2. claude 2.1.312 hook MUST exit 2 with JSON on stdout and reason on stderr.
    let (claude_url, claude_srv) = spawn_one_shot_http_server("200 OK", deny_body).await;
    let claude_out = run_hook_command(
        "claude",
        None,
        r#"{"hook_event_name":"PreToolUse","tool_name":"Edit","tool_input":{"file_path":"Source/Rendering/Shader.cpp"}}"#,
        Some("tok_claude_managed_7890"),
        Some(&claude_url),
        &paths,
    )
    .await;
    let _ = claude_srv.await.unwrap();
    assert_eq!(claude_out.exit_code, 2);
    assert!(claude_out.stderr.contains("source/rendering"));
    let claude_stdout_json: Value = serde_json::from_str(&claude_out.stdout).unwrap();
    assert_eq!(claude_stdout_json["decision"], "deny");

    // 3. Verify parser extracts command_line and multiple paths cleanly.
    let parsed = parse_hook_stdin_request(
        "codex",
        None,
        r#"{"event":"PreToolUse","tool":"Bash","tool_input":{"command":"git reset --hard","paths":["a.rs","b.rs"]}}"#,
    );
    assert_eq!(parsed.event, "pre_tool_use");
    assert_eq!(parsed.command_line.as_deref(), Some("git reset --hard"));
    assert_eq!(parsed.target_paths, vec!["a.rs", "b.rs"]);
}

#[tokio::test]
async fn mcp_server_handles_initialize_tools_list_all_13_and_tools_call_forwarding() {
    let tool_reply = json!({
        "ok": true,
        "tool": "share_thought",
        "result": {
            "thought_id": "tht_01",
            "pulse_color": "red",
            "soft_paused": true,
            "voice_queued": true
        }
    })
    .to_string();
    let (daemon_url, server_handle) = spawn_one_shot_http_server("200 OK", tool_reply).await;

    let client = AgentDaemonClient::new(
        LoopbackDaemonUrl::parse(&daemon_url).unwrap(),
        RedactedSessionToken::parse("tok_mcp_bearer_secret").unwrap(),
    )
    .unwrap();

    let input = concat!(
        r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}"#,
        "\n",
        r#"{"jsonrpc":"2.0","method":"notifications/initialized","params":{}}"#,
        "\n",
        r#"{"jsonrpc":"2.0","id":2,"method":"ping","params":{}}"#,
        "\n",
        r#"{"jsonrpc":"2.0","id":3,"method":"tools/list","params":{}}"#,
        "\n",
        r#"{"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"share_thought","arguments":{"level":"red","category":"generality_erosion","summary":"Special-case branches piling up","evidence":["Source/GameCore/Combat.cpp"]}}}"#,
        "\n",
    );

    let mut output_bytes = Vec::new();
    run_mcp_stdio_loop(input.as_bytes(), &mut output_bytes, &client)
        .await
        .unwrap();

    let captured_http = server_handle.await.unwrap();
    assert!(captured_http.contains("POST /api/v1/agent/tool/share_thought"));
    assert!(
        captured_http
            .to_ascii_lowercase()
            .contains("authorization: bearer tok_mcp_bearer_secret")
    );

    let lines: Vec<Value> = String::from_utf8(output_bytes)
        .unwrap()
        .lines()
        .map(|l| serde_json::from_str::<Value>(l).unwrap())
        .collect();
    // Notification emits no response, so exactly 4 responses for IDs 1, 2, 3, 4.
    assert_eq!(lines.len(), 4);
    assert_eq!(lines[0]["id"], 1);
    assert_eq!(lines[0]["result"]["serverInfo"]["name"], "mellos-mcp");
    assert_eq!(lines[1]["id"], 2);

    // tools/list must expose all 13 canonical governance tools with exact names and required fields.
    let listed_tools = lines[2]["result"]["tools"].as_array().unwrap();
    assert_eq!(listed_tools.len(), 13);
    let listed_names: Vec<&str> = listed_tools
        .iter()
        .map(|t| t["name"].as_str().unwrap())
        .collect();
    for expected in GOVERNANCE_TOOL_NAMES {
        assert!(
            listed_names.contains(expected),
            "missing expected MCP tool '{expected}'"
        );
    }
    let share_schema = listed_tools
        .iter()
        .find(|t| t["name"] == "share_thought")
        .unwrap();
    assert_eq!(
        share_schema["inputSchema"]["required"],
        json!(["level", "category", "summary", "evidence"])
    );

    // tools/call returned the daemon payload cleanly.
    assert_eq!(lines[3]["id"], 4);
    assert_eq!(lines[3]["result"]["isError"], false);
    let content_text = lines[3]["result"]["content"][0]["text"].as_str().unwrap();
    assert!(content_text.contains("tht_01"));
}

#[tokio::test]
async fn isomorphic_cli_subcommands_validate_rejection_and_forward_to_daemon() {
    // Incomplete rejection is caught at the CLI boundary.
    let incomplete = ToolInvocation::from_order(OrderAction::Respond {
        order_id: "ord_12".to_owned(),
        action: "reject".to_owned(),
        reason: "Too many special cases".to_owned(),
        violated_rule: Some("CHARTER §4".to_owned()),
        alternative: None,
        tradeoff: None,
    });
    assert!(matches!(incomplete, Err(ToolCommandError::IncompleteRejection)));

    // Clap parses ergonomic `mellos thought share ...` identically to MCP `share_thought`.
    let parsed = Cli::try_parse_from([
        "mellos",
        "thought",
        "share",
        "--level",
        "yellow",
        "--category",
        "design_tradeoff",
        "--summary",
        "Considering ring-buffer alignment",
        "--evidence",
        "crates/mellos-pty/src/ring_buffer.rs",
    ])
    .unwrap();
    let invocation = match parsed.command {
        CliCommand::Thought { action } => ToolInvocation::from_thought(action).unwrap(),
        other => panic!("unexpected command {other:?}"),
    };
    assert_eq!(invocation.tool_name, "share_thought");
    assert_eq!(invocation.payload["level"], "yellow");

    let reply = json!({
        "ok": true,
        "tool": "share_thought",
        "result": { "thought_id": "tht_cli_1" }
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
    assert_eq!(resp.result["thought_id"], "tht_cli_1");
    let captured = server_handle.await.unwrap();
    assert!(captured.contains("POST /api/v1/agent/tool/share_thought"));
}

#[test]
fn init_command_generates_valid_mellos_toml_parsed_by_mellos_core() {
    let dir = tempdir().unwrap();
    let options = InitOptions {
        path: dir.path().to_path_buf(),
        name: Some("AGame".to_owned()),
        agent: "codex".to_owned(),
        git_mode: "single_worktree".to_owned(),
        force: false,
    };

    let outcome = run_init_command(&options).unwrap();
    assert_eq!(outcome.written_files.len(), 5);

    let project_text = std::fs::read_to_string(outcome.mellos_dir.join("project.toml")).unwrap();
    let node_text = std::fs::read_to_string(outcome.mellos_dir.join("node.toml")).unwrap();
    let waivers_text = std::fs::read_to_string(outcome.mellos_dir.join("waivers.toml")).unwrap();

    let project = parse_project_toml(&project_text).unwrap();
    assert_eq!(project.name.as_str(), "AGame");
    assert!(!project.git.auto_push());

    let root_node = parse_node_toml(RelDirPath::root(), &node_text).unwrap();
    assert_eq!(root_node.id().as_str(), "root");
    assert_eq!(root_node.agent().unwrap().as_str(), "codex");

    let waivers = parse_waivers_toml(&waivers_text).unwrap();
    assert_eq!(waivers.len(), 0);

    let topology = TreeTopology::build(vec![root_node]).unwrap();
    assert_eq!(topology.root_id().as_str(), "root");

    // Re-running without --force refuses to clobber existing governance files.
    let second = run_init_command(&options);
    assert!(matches!(second, Err(InitError::AlreadyInitialized { .. })));
}

#[tokio::test]
async fn open_command_routes_unmanaged_directory_and_key_encoder_handles_detach() {
    let dir = tempdir().unwrap();
    let normalized = normalize_open_path(dir.path()).unwrap();
    assert!(!normalized.contains('\\'));
    assert!(!normalized.starts_with(r"\\?\"));

    let unmanaged_reply = json!({
        "outcome": "unmanaged_directory",
        "workspace_id": null,
        "branch": null,
        "node_id": null,
        "clicked_rel_path": null,
        "agent": null,
        "pty_id": null,
        "session_id": null,
        "popup_url": null
    })
    .to_string();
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
            terminal: false,
            agent: None,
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
    assert!(matches!(
        outcome,
        OpenCommandOutcome::UnmanagedDirectory { .. }
    ));

    // Verify desktop launch args strictly match apps/desktop/src-tauri/src/window_launch.rs.
    let live_resp = OpenPathResponse {
        outcome: OpenOutcomeKind::AttachedLive,
        workspace_id: Some("ws_agame".to_owned()),
        branch: Some("main".to_owned()),
        node_id: Some("source/game-core".to_owned()),
        clicked_rel_path: Some("Source/GameCore/Combat".to_owned()),
        agent: Some("agy".to_owned()),
        pty_id: Some("pty_01".to_owned()),
        session_id: Some("sess_01".to_owned()),
        popup_url: Some(
            "index.html?mode=popup&workspace=ws_agame&node=source%2Fgame-core&clicked_path=Source%2FGameCore%2FCombat"
                .to_owned(),
        ),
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

    // Verify terminal raw key encoding for attach mode.
    assert_eq!(
        encode_key_event(KeyEvent::new(KeyCode::Char(']'), KeyModifiers::CONTROL)),
        KeyAction::Detach
    );
    assert_eq!(
        encode_key_event(KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL)),
        KeyAction::SendBytes(vec![0x03])
    );
    assert_eq!(
        encode_key_event(KeyEvent::new(KeyCode::Up, KeyModifiers::NONE)),
        KeyAction::SendBytes(b"\x1b[A".to_vec())
    );
}

#[test]
fn shell_commands_generate_ide_snippets_and_install_uninstall_on_scratch_key() {
    // Verify bare `--popup` flag parses cleanly via clap.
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

    let exe = Path::new(r"C:\Tools\Mellos\mellos.exe");
    let snippets = run_ide_snippet(exe, IdeTarget::All).unwrap();
    assert_eq!(snippets.len(), 3);
    assert!(snippets[0].content.contains("--popup"));
    assert!(snippets[1].content.contains("$FileDir$"));
    assert!(snippets[2].content.contains("$(ItemDir)"));

    #[cfg(windows)]
    {
        use mellos_cli::shell_cmds::{run_shell_install, run_shell_status, run_shell_uninstall};
        use winreg::RegKey;
        use winreg::enums::HKEY_CURRENT_USER;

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

        let installed = run_shell_install(exe, true, Some(&scratch_base)).unwrap();
        assert_eq!(installed.installed_subkeys.len(), 8);

        let status = run_shell_status(exe, true, Some(&scratch_base)).unwrap();
        assert!(status.fully_installed);

        let removed = run_shell_uninstall(Some(&scratch_base)).unwrap();
        assert_eq!(removed.removed_subkeys.len(), 4);
    }
}

#[tokio::test]
async fn attach_ws_driver_streams_binary_replay_resize_input_and_exit_frame() {
    use futures_util::{SinkExt, StreamExt};
    use mellos_pty::protocol::{PtyDimensions, PtyId, PtyServerControlFrame};
    use tokio_tungstenite::tungstenite::Message;

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();

    let server_task = tokio::spawn(async move {
        let (stream, _) = listener.accept().await.unwrap();
        let mut ws = tokio_tungstenite::accept_async(stream).await.unwrap();

        // Expect initial Resize control frame.
        let resize_msg = ws.next().await.unwrap().unwrap();
        let resize_text = resize_msg.into_text().unwrap();
        assert!(resize_text.contains(r#""type":"Resize""#));
        assert!(resize_text.contains(r#""cols":100"#));

        // Send ReplayBegin -> binary replay -> ReplayEnd.
        let begin = serde_json::to_string(&PtyServerControlFrame::ReplayBegin {
            bytes: 12,
            truncated: false,
        })
        .unwrap();
        ws.send(Message::Text(begin.into())).await.unwrap();
        ws.send(Message::Binary(b"REPLAY_LINE\n".to_vec().into()))
            .await
            .unwrap();
        let end = serde_json::to_string(&PtyServerControlFrame::ReplayEnd {
            cols: 100,
            rows: 30,
            live: true,
        })
        .unwrap();
        ws.send(Message::Text(end.into())).await.unwrap();

        // Receive binary keystrokes from client and echo back, then emit PtyExited.
        let input_msg = ws.next().await.unwrap().unwrap();
        let input_bytes = input_msg.into_data();
        assert_eq!(input_bytes.as_ref(), b"ls\r");

        ws.send(Message::Binary(b"LIVE_OUT\n".to_vec().into()))
            .await
            .unwrap();
        let exited = serde_json::to_string(&PtyServerControlFrame::PtyExited {
            exit_code: Some(0),
            reason: "process_exited".to_owned(),
        })
        .unwrap();
        ws.send(Message::Text(exited.into())).await.unwrap();
    });

    let ws_url = format!("ws://{addr}/ws/pty/pty_ws_test?ticket=wst_demo");
    let (ws_stream, _) = tokio_tungstenite::connect_async(&ws_url).await.unwrap();
    let (tx, rx) = tokio::sync::mpsc::channel(8);
    tx.send(LocalInputEvent::Bytes(b"ls\r".to_vec()))
        .await
        .unwrap();

    let mut rendered_stdout = Vec::new();
    let outcome = drive_pty_ws_stream(
        &PtyId::parse("pty_ws_test").unwrap(),
        ws_stream,
        rx,
        &mut rendered_stdout,
        Some(PtyDimensions::clamped(100, 30)),
    )
    .await
    .unwrap();

    server_task.await.unwrap();
    assert!(!outcome.detached_by_user);
    assert_eq!(outcome.exit_code, Some(0));
    assert_eq!(outcome.exit_reason.as_deref(), Some("process_exited"));
    assert_eq!(rendered_stdout, b"REPLAY_LINE\nLIVE_OUT\n");
}

#[tokio::test]
async fn attach_pty_redacts_ws_ticket_when_websocket_connect_fails() {
    use mellos_pty::protocol::PtyId;

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();

    // Serve 1: POST /api/v1/auth/ws-ticket returning a secret ticket.
    // Serve 2: reject the WS upgrade with HTTP 403 so connect_async fails.
    let server = tokio::spawn(async move {
        let (mut s1, _) = listener.accept().await.unwrap();
        let mut buf = vec![0u8; 4096];
        let _ = s1.read(&mut buf).await.unwrap();
        let body = r#"{"ticket":"wst_super_secret_ticket_xyz","expires_at":"2026-12-19T04:00:00Z"}"#;
        let reply1 = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        );
        s1.write_all(reply1.as_bytes()).await.unwrap();

        let (mut s2, _) = listener.accept().await.unwrap();
        let _ = s2.read(&mut buf).await.unwrap();
        let reply2 = "HTTP/1.1 403 Forbidden\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
        s2.write_all(reply2.as_bytes()).await.unwrap();
    });

    let client = BossDaemonClient::new(
        LoopbackDaemonUrl::parse(&format!("http://{addr}")).unwrap(),
        RedactedDaemonKey::parse("boss_key_0123456789abcdef").unwrap(),
    )
    .unwrap();

    let err = attach_pty(&client, &PtyId::parse("pty_denied").unwrap())
        .await
        .unwrap_err();
    server.await.unwrap();

    let rendered = err.to_string();
    assert!(matches!(err, AttachError::WebSocketConnect { .. }));
    assert!(rendered.contains("ticket=[REDACTED]"), "got: {rendered}");
    assert!(
        !rendered.contains("wst_super_secret_ticket_xyz"),
        "ws ticket leaked into error message: {rendered}"
    );
}
