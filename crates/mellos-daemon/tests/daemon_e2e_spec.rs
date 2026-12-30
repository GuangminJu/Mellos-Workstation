#![forbid(unsafe_code)]

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use mellos_adapters::generic::{CustomAgentRegistry, CustomAgentSpec};
use mellos_core::data::node::{CustomAgentName, NodeId};
use mellos_core::data::runtime::NodeRuntimeState;
use mellos_core::data::text::NonEmptyText;
use mellos_core::data::workspace::WorkspaceId;
use mellos_daemon::id_gen::generate_prefixed_id;
use mellos_daemon::security::{AgentPrincipal, HEADER_MELLOS_KEY};
use mellos_daemon::server::{DaemonHandle, DaemonOptions, start_daemon};
use mellos_store::db::StoreConnection;
use mellos_store::sessions::{SessionRecord, SessionRepository};
use reqwest::{Client, StatusCode};
use serde_json::{Value, json};
use tokio::time::timeout;
use tokio_tungstenite::connect_async;
use tokio_tungstenite::tungstenite::Message as WsMessage;

struct TestFixture {
    root_dir: PathBuf,
    repo_dir: PathBuf,
    data_dir: PathBuf,
    daemon_key: String,
    daemon: Option<DaemonHandle>,
    client: Client,
    workspace_id: String,
}

impl Drop for TestFixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root_dir);
    }
}

fn build_test_custom_agents() -> CustomAgentRegistry {
    let mut registry = CustomAgentRegistry::empty();
    // Stands in for an agent CLI: it turns bracketed paste on, as a CLI does at its prompt
    // (Mellos types a message only into a terminal that has it on), then shows what it is sent.
    let (program, start_args) = if cfg!(windows) {
        (
            PathBuf::from("cmd.exe"),
            vec![
                "/Q".to_owned(),
                "/C".to_owned(),
                "echo \u{1b}[?2004h&findstr /R .*".to_owned(),
            ],
        )
    } else {
        (
            PathBuf::from("sh"),
            vec!["-c".to_owned(), "printf '\\033[?2004h'; cat".to_owned()],
        )
    };
    registry.insert(CustomAgentSpec {
        name: CustomAgentName::parse("test-shell").expect("valid custom agent"),
        program,
        start_args,
        continue_args: None,
        extra_env: BTreeMap::new(),
    });
    registry
}

fn init_sample_agame_repo(repo_dir: &Path) {
    fs::create_dir_all(repo_dir.join("Source/GameCore/Combat/Skills")).expect("fixture dir");
    fs::create_dir_all(repo_dir.join("Source/LegacyScratch")).expect("fixture dir");
    write_file(
        &repo_dir.join(".mellos/project.toml"),
        "schema_version = 1\nname = \"AGame\"\n",
    );
    for (dir, id, name, charter) in [
        ("", "root", "AGame", "# Root\nOwn the whole game.\n"),
        (
            "Source",
            "source",
            "Source",
            "# Source\nCoordinate the modules.\n",
        ),
        (
            "Source/GameCore",
            "source/game-core",
            "GameCore",
            "# GameCore\nOwn the gameplay rules.\n",
        ),
        (
            "Source/Rendering",
            "source/rendering",
            "Rendering",
            "# Rendering\nOwn the shaders.\n",
        ),
    ] {
        let mellos_dir = repo_dir.join(dir).join(".mellos");
        write_file(&mellos_dir.join("node.toml"), &node_toml(id, name));
        write_file(&mellos_dir.join("CHARTER.md"), charter);
    }
}

fn node_toml(id: &str, display_name: &str) -> String {
    format!(
        "schema_version = 1\nid = \"{id}\"\ndisplay_name = \"{display_name}\"\nagent = \"test-shell\"\n"
    )
}

fn write_file(path: &Path, content: &str) {
    fs::create_dir_all(path.parent().expect("file has a directory")).expect("create dir");
    fs::write(path, content).expect("write fixture file");
}

async fn start_test_daemon(data_dir: &Path) -> DaemonHandle {
    start_daemon(DaemonOptions {
        data_dir: Some(data_dir.to_path_buf()),
        port: 0,
        fallback_ephemeral_port: true,
        write_discovery_file: true,
        custom_agents: Some(build_test_custom_agents()),
        ..DaemonOptions::default()
    })
    .await
    .expect("start loopback mellosd")
}

async fn boot_fixture() -> TestFixture {
    let root_dir = std::env::temp_dir().join(generate_prefixed_id("mellos_e2e"));
    let repo_dir = root_dir.join("AGame");
    let data_dir = root_dir.join("daemon_data");
    fs::create_dir_all(&repo_dir).expect("repo dir");
    fs::create_dir_all(&data_dir).expect("data dir");

    init_sample_agame_repo(&repo_dir);

    let daemon = start_test_daemon(&data_dir).await;
    assert_eq!(daemon.addr().ip().to_string(), "127.0.0.1");
    assert!(daemon.paths().daemon_json_path.exists());
    let daemon_key = fs::read_to_string(&daemon.paths().daemon_key_path)
        .expect("read daemon.key")
        .trim()
        .to_owned();

    let client = Client::new();
    let open_resp = client
        .post(format!("{}/api/v1/workspaces/open", daemon.base_url()))
        .header(HEADER_MELLOS_KEY, &daemon_key)
        .json(&json!({
            "repo_root": repo_dir.to_string_lossy().replace('\\', "/")
        }))
        .send()
        .await
        .expect("open workspace");
    assert_eq!(open_resp.status(), StatusCode::OK);
    let open_json: Value = open_resp.json().await.expect("open json");
    let workspace_id = open_json["workspace"]["id"]
        .as_str()
        .expect("workspace id")
        .to_owned();

    TestFixture {
        root_dir,
        repo_dir,
        data_dir,
        daemon_key,
        daemon: Some(daemon),
        client,
        workspace_id,
    }
}

impl TestFixture {
    fn base_url(&self) -> String {
        self.daemon.as_ref().expect("daemon running").base_url()
    }

    fn ws_base_url(&self) -> String {
        self.daemon.as_ref().expect("daemon running").ws_base_url()
    }

    fn workspace_url(&self, rest: &str) -> String {
        format!(
            "{}/api/v1/workspaces/{}/{rest}",
            self.base_url(),
            self.workspace_id
        )
    }

    fn issue_agent_token(&self, node_id: &str) -> String {
        self.daemon
            .as_ref()
            .expect("daemon running")
            .orchestrator()
            .auth()
            .agent_tokens()
            .issue(AgentPrincipal {
                workspace_id: WorkspaceId::parse(&self.workspace_id).expect("ws"),
                node_id: NodeId::parse(node_id).expect("node"),
                launch_id: NonEmptyText::parse("sess_e2e").expect("sess"),
            })
            .expect("issue agent token")
    }

    async fn fetch_ws_ticket(&self) -> String {
        let resp = self
            .client
            .post(format!("{}/api/v1/auth/ws-ticket", self.base_url()))
            .header(HEADER_MELLOS_KEY, &self.daemon_key)
            .json(&json!({}))
            .send()
            .await
            .expect("ws-ticket");
        assert_eq!(resp.status(), StatusCode::OK);
        let body: Value = resp.json().await.expect("ticket json");
        body["ticket"].as_str().expect("ticket str").to_owned()
    }

    async fn get_json(&self, rest: &str) -> Value {
        self.client
            .get(self.workspace_url(rest))
            .header(HEADER_MELLOS_KEY, &self.daemon_key)
            .send()
            .await
            .expect("GET")
            .json()
            .await
            .expect("GET json")
    }

    async fn send_json(&self, method: reqwest::Method, path: &str, body: Value) -> Value {
        let resp = self
            .client
            .request(method, self.workspace_url(path))
            .header(HEADER_MELLOS_KEY, &self.daemon_key)
            .json(&body)
            .send()
            .await
            .expect("request");
        assert!(
            resp.status().is_success(),
            "{path} answered {}",
            resp.status()
        );
        resp.json().await.expect("response json")
    }

    async fn node(&self, node_id: &str) -> Value {
        let tree = self.get_json("tree").await;
        tree["nodes"]
            .as_array()
            .expect("nodes")
            .iter()
            .find(|node| node["id"] == node_id)
            .unwrap_or_else(|| panic!("unit '{node_id}' is in the tree"))
            .clone()
    }

    /// The unit once its agent, started in the background, has a terminal.
    async fn node_once_started(&self, node_id: &str) -> Value {
        timeout(Duration::from_secs(10), async {
            loop {
                let node = self.node(node_id).await;
                if !node["active_pty_id"].is_null() {
                    return node;
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .unwrap_or_else(|_| panic!("unit '{node_id}' starts"))
    }

    /// What the unit's terminal has shown once `needle` appears in it.
    async fn terminal_text_until(&self, node_id: &str, needle: &str) -> String {
        let pty_id = self.node(node_id).await["active_pty_id"]
            .as_str()
            .unwrap_or_else(|| panic!("unit '{node_id}' has a terminal"))
            .to_owned();
        let ticket = self.fetch_ws_ticket().await;
        let url = format!("{}/ws/pty/{pty_id}?ticket={ticket}", self.ws_base_url());
        let (mut ws, _) = connect_async(&url).await.expect("connect ws/pty");
        let text = collect_binary_until(&mut ws, needle).await;
        let _ = ws.close(None).await;
        text
    }

    async fn shutdown_daemon(&mut self) {
        if let Some(d) = self.daemon.take() {
            d.shutdown().await;
        }
    }
}

#[tokio::test]
async fn auth_fail_closed_origin_and_channel_isolation() {
    let mut fx = boot_fixture().await;

    // 1. Unauthenticated health succeeds without secrets.
    let health = fx
        .client
        .get(format!("{}/api/v1/health", fx.base_url()))
        .send()
        .await
        .expect("health");
    assert_eq!(health.status(), StatusCode::OK);
    let hjson: Value = health.json().await.expect("health json");
    assert_eq!(hjson["protocol_version"], "1.0");

    // 2. Missing or bad X-Mellos-Key returns 401 UNAUTHORIZED.
    let missing_key = fx
        .client
        .get(format!("{}/api/v1/workspaces", fx.base_url()))
        .send()
        .await
        .expect("missing key");
    assert_eq!(missing_key.status(), StatusCode::UNAUTHORIZED);
    let err_json: Value = missing_key.json().await.expect("err json");
    assert_eq!(err_json["error"]["code"], "UNAUTHORIZED");

    let bad_key = fx
        .client
        .get(format!("{}/api/v1/workspaces", fx.base_url()))
        .header(HEADER_MELLOS_KEY, "wrong_key_0000000000000000")
        .send()
        .await
        .expect("bad key");
    assert_eq!(bad_key.status(), StatusCode::UNAUTHORIZED);

    // 3. Forbidden Origin returns 403 FORBIDDEN_ORIGIN even with valid key.
    let bad_origin = fx
        .client
        .get(format!("{}/api/v1/workspaces", fx.base_url()))
        .header(HEADER_MELLOS_KEY, &fx.daemon_key)
        .header("Origin", "https://evil.example")
        .send()
        .await
        .expect("bad origin");
    assert_eq!(bad_origin.status(), StatusCode::FORBIDDEN);
    let bo_json: Value = bad_origin.json().await.expect("bo json");
    assert_eq!(bo_json["error"]["code"], "FORBIDDEN_ORIGIN");

    // 4. Allowed Origin echoes exact origin (never '*').
    let good_origin = fx
        .client
        .get(format!("{}/api/v1/workspaces", fx.base_url()))
        .header(HEADER_MELLOS_KEY, &fx.daemon_key)
        .header("Origin", "http://localhost:1420")
        .send()
        .await
        .expect("good origin");
    assert_eq!(good_origin.status(), StatusCode::OK);
    assert_eq!(
        good_origin
            .headers()
            .get("access-control-allow-origin")
            .and_then(|v| v.to_str().ok()),
        Some("http://localhost:1420")
    );

    // 5. Cross-channel isolation: agent MELLOS_TOKEN -> 403 on BOSS routes; X-Mellos-Key -> 403 on /agent/*.
    let agent_tok = fx.issue_agent_token("source/game-core");
    let agent_on_boss = fx
        .client
        .get(format!("{}/api/v1/workspaces", fx.base_url()))
        .header("Authorization", format!("Bearer {agent_tok}"))
        .send()
        .await
        .expect("agent on boss");
    assert_eq!(agent_on_boss.status(), StatusCode::FORBIDDEN);

    let boss_on_agent = fx
        .client
        .post(format!("{}/api/v1/agent/tool/get_tree", fx.base_url()))
        .header(HEADER_MELLOS_KEY, &fx.daemon_key)
        .json(&json!({}))
        .send()
        .await
        .expect("boss on agent");
    assert_eq!(boss_on_agent.status(), StatusCode::FORBIDDEN);

    let spoofed_agent = fx
        .client
        .post(format!("{}/api/v1/agent/tool/get_tree", fx.base_url()))
        .header("Authorization", "Bearer spoofed_invalid_token_123456")
        .json(&json!({}))
        .send()
        .await
        .expect("spoofed agent");
    assert_eq!(spoofed_agent.status(), StatusCode::UNAUTHORIZED);

    fx.shutdown_daemon().await;
}

#[tokio::test]
async fn ws_ticket_is_single_use() {
    let mut fx = boot_fixture().await;

    // First connect succeeds + Ping->Pong; reuse fails.
    let ticket = fx.fetch_ws_ticket().await;
    let ws_url = format!("{}/ws/events?ticket={ticket}", fx.ws_base_url());
    let (mut ws, _) = connect_async(&ws_url).await.expect("first ws connect");
    ws.send(WsMessage::Text(r#"{"type":"Ping","ts":12345}"#.into()))
        .await
        .expect("send ping");
    let pong_msg = timeout(Duration::from_secs(3), ws.next())
        .await
        .expect("pong timeout")
        .expect("pong frame")
        .expect("pong ok");
    let pong_json: Value =
        serde_json::from_str(&pong_msg.into_text().expect("text")).expect("json");
    assert_eq!(pong_json["type"], "Pong");
    assert_eq!(pong_json["ts"], 12345);
    let _ = ws.close(None).await;

    let reuse = connect_async(&ws_url).await;
    assert!(
        reuse.is_err(),
        "reused single-use ws-ticket must be rejected"
    );

    fx.shutdown_daemon().await;
}

#[tokio::test]
async fn open_path_walkup_live_pty_reuse_and_direct_ws_pty_streaming() {
    let mut fx = boot_fixture().await;

    // POST /api/v1/open walks up Source/GameCore/Combat/Skills -> source/game-core.
    let nested_dir = fx.repo_dir.join("Source/GameCore/Combat/Skills");
    let open1: Value = fx
        .client
        .post(format!("{}/api/v1/open", fx.base_url()))
        .header(HEADER_MELLOS_KEY, &fx.daemon_key)
        .json(&json!({
            "abs_path": nested_dir.to_string_lossy()
        }))
        .send()
        .await
        .expect("open1")
        .json()
        .await
        .expect("open1 json");
    assert_eq!(open1["outcome"], "started_fresh");
    assert_eq!(open1["node_id"], "source/game-core");
    let pty_id = open1["pty_id"].as_str().expect("pty_id").to_owned();
    assert!(
        open1["popup_url"]
            .as_str()
            .expect("popup_url")
            .contains("node=source%2Fgame")
    );

    // Second open reuses live PTY idempotently (no duplicate spawn).
    let open2: Value = fx
        .client
        .post(format!("{}/api/v1/open", fx.base_url()))
        .header(HEADER_MELLOS_KEY, &fx.daemon_key)
        .json(&json!({
            "abs_path": fx.repo_dir.join("Source/GameCore/Combat").to_string_lossy()
        }))
        .send()
        .await
        .expect("open2")
        .json()
        .await
        .expect("open2 json");
    assert_eq!(open2["outcome"], "attached_live");
    assert_eq!(open2["pty_id"], pty_id);

    // Direct /ws/pty/:pty_id streaming (ReplayBegin -> ReplayEnd -> live binary I/O -> reconnect replay).
    let ticket1 = fx.fetch_ws_ticket().await;
    let pty_url1 = format!("{}/ws/pty/{pty_id}?ticket={ticket1}", fx.ws_base_url());
    let (mut ws1, _) = connect_async(&pty_url1).await.expect("connect ws/pty");

    let first_ctrl = read_next_text_json(&mut ws1).await;
    assert_eq!(first_ctrl["type"], "ReplayBegin");
    let end_ctrl = wait_for_pty_text_type(&mut ws1, "ReplayEnd").await;
    assert_eq!(end_ctrl["live"], true);

    ws1.send(WsMessage::Text(
        r#"{"type":"Resize","cols":120,"rows":36}"#.into(),
    ))
    .await
    .expect("resize");
    ws1.send(WsMessage::Binary(
        b"echo MELLOS_LIVE_STREAM_OK\r\n".to_vec().into(),
    ))
    .await
    .expect("stdin");

    let output = collect_binary_until(&mut ws1, "MELLOS_LIVE_STREAM_OK").await;
    assert!(output.contains("MELLOS_LIVE_STREAM_OK"));
    let _ = ws1.close(None).await;

    // Reconnect and confirm ring-buffer replay carries previous output.
    let ticket2 = fx.fetch_ws_ticket().await;
    let pty_url2 = format!("{}/ws/pty/{pty_id}?ticket={ticket2}", fx.ws_base_url());
    let (mut ws2, _) = connect_async(&pty_url2).await.expect("reconnect ws/pty");
    let rb = read_next_text_json(&mut ws2).await;
    assert_eq!(rb["type"], "ReplayBegin");
    assert!(rb["bytes"].as_u64().unwrap_or(0) > 0);
    let replay_text = collect_replay_until_end(&mut ws2).await;
    assert!(replay_text.contains("MELLOS_LIVE_STREAM_OK"));
    let _ = ws2.close(None).await;

    fx.shutdown_daemon().await;
}

#[tokio::test]
async fn open_path_handles_utf8_path_with_repeated_slashes() {
    let root_dir = std::env::temp_dir().join(generate_prefixed_id("mellos_e2e_utf8"));
    let repo_name = "中文工作区";
    let repo_dir = root_dir.join(repo_name);
    let data_dir = root_dir.join("daemon_data");
    fs::create_dir_all(&repo_dir).expect("repo dir");
    fs::create_dir_all(&data_dir).expect("data dir");

    init_sample_agame_repo(&repo_dir);
    let nested_rel = "Source/GameCore/中文子目录";
    fs::create_dir_all(repo_dir.join(nested_rel)).expect("utf8 nested dir");

    let daemon = start_test_daemon(&data_dir).await;
    let daemon_key = fs::read_to_string(&daemon.paths().daemon_key_path)
        .expect("read daemon.key")
        .trim()
        .to_owned();
    let client = Client::new();

    // Insert repeated slashes before the multi-byte UTF-8 workspace directory and inside the
    // relative path to exercise segment-based prefix stripping over HTTP.
    let root_slash = root_dir.to_string_lossy().replace('\\', "/");
    let raw_abs_path = format!(
        "{}//{}//Source//GameCore//中文子目录",
        root_slash.trim_end_matches('/'),
        repo_name
    );

    let resp = client
        .post(format!("{}/api/v1/open", daemon.base_url()))
        .header(HEADER_MELLOS_KEY, &daemon_key)
        .json(&json!({ "abs_path": raw_abs_path }))
        .send()
        .await
        .expect("open utf8 path");
    assert_eq!(resp.status(), StatusCode::OK);

    let body: Value = resp.json().await.expect("open utf8 json");
    assert_eq!(body["outcome"], "started_fresh");
    assert_eq!(body["node_id"], "source/game-core");
    assert_eq!(body["clicked_rel_path"], nested_rel);

    daemon.shutdown().await;
    let _ = fs::remove_dir_all(&root_dir);
}

async fn connect_pty_ws_after_initial_replay(fx: &TestFixture, pty_id: &str) -> WsStream {
    let ticket = fx.fetch_ws_ticket().await;
    let url = format!("{}/ws/pty/{pty_id}?ticket={ticket}", fx.ws_base_url());
    let (mut ws, _) = connect_async(url).await.expect("connect ws/pty");
    assert_eq!(read_next_text_json(&mut ws).await["type"], "ReplayBegin");
    let _ = collect_replay_until_end(&mut ws).await;
    ws
}

#[tokio::test]
async fn request_replay_during_flowing_output_does_not_duplicate_snapshot_bytes() {
    let mut fx = boot_fixture().await;

    let nested_dir = fx.repo_dir.join("Source/GameCore/Combat/Skills");
    let open: Value = fx
        .client
        .post(format!("{}/api/v1/open", fx.base_url()))
        .header(HEADER_MELLOS_KEY, &fx.daemon_key)
        .json(&json!({ "abs_path": nested_dir.to_string_lossy() }))
        .send()
        .await
        .expect("open")
        .json()
        .await
        .expect("open json");
    let pty_id = open["pty_id"].as_str().expect("pty_id").to_owned();

    // Connect two clients: `ws_replay` will request a replay while output is flowing, and
    // `ws_driver` feeds input and observes when the pre-replay burst has been echoed.
    let mut ws_replay = connect_pty_ws_after_initial_replay(&fx, &pty_id).await;
    let mut ws_driver = connect_pty_ws_after_initial_replay(&fx, &pty_id).await;

    // Emit pre-replay lines via `ws_driver` while `ws_replay` is not draining, ensuring
    // `ws_replay`'s original live subscription buffers these chunks.
    for idx in 0..20 {
        ws_driver
            .send(WsMessage::Binary(
                format!("PRE_REPLAY_MARKER_{idx:02}\n").into_bytes().into(),
            ))
            .await
            .expect("send pre-replay line");
    }
    ws_driver
        .send(WsMessage::Binary(
            b"PRE_REPLAY_FLUSH_DONE\n".to_vec().into(),
        ))
        .await
        .expect("send pre-replay flush marker");
    let driver_seen = collect_binary_until(&mut ws_driver, "PRE_REPLAY_FLUSH_DONE").await;
    assert!(driver_seen.contains("PRE_REPLAY_FLUSH_DONE"));

    // Keep output actively flowing while `ws_replay` requests a fresh replay snapshot.
    let writer_task = tokio::spawn(async move {
        for idx in 0..20 {
            ws_driver
                .send(WsMessage::Binary(
                    format!("POST_REPLAY_MARKER_{idx:02}\n").into_bytes().into(),
                ))
                .await
                .expect("send post-replay line");
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        ws_driver
            .send(WsMessage::Binary(
                b"POST_REPLAY_FINAL_DONE\n".to_vec().into(),
            ))
            .await
            .expect("send final marker");
        let _ = collect_binary_until(&mut ws_driver, "POST_REPLAY_FINAL_DONE").await;
        let _ = ws_driver.close(None).await;
    });

    ws_replay
        .send(WsMessage::Text(r#"{"type":"RequestReplay"}"#.into()))
        .await
        .expect("send RequestReplay");

    let begin_frame = wait_for_pty_text_type(&mut ws_replay, "ReplayBegin").await;
    assert!(begin_frame["bytes"].as_u64().unwrap_or(0) > 0);
    let replay_text = collect_replay_until_end(&mut ws_replay).await;
    let post_replay_live = collect_binary_until(&mut ws_replay, "POST_REPLAY_FINAL_DONE").await;

    for idx in 0..20 {
        let marker = format!("PRE_REPLAY_MARKER_{idx:02}");
        assert!(
            replay_text.contains(&marker),
            "replay snapshot missing {marker}: {replay_text}"
        );
        assert!(
            !post_replay_live.contains(&marker),
            "post-replay live output duplicated {marker} from snapshot: {post_replay_live}"
        );
    }
    assert!(
        !post_replay_live.contains("PRE_REPLAY_FLUSH_DONE"),
        "post-replay live output duplicated PRE_REPLAY_FLUSH_DONE: {post_replay_live}"
    );
    assert!(
        post_replay_live.contains("POST_REPLAY_FINAL_DONE"),
        "post-replay live output did not resume cleanly: {post_replay_live}"
    );

    writer_task.await.expect("writer task");
    let _ = ws_replay.close(None).await;
    fx.shutdown_daemon().await;
}

#[tokio::test]
async fn a_message_reaches_the_live_terminal_of_the_adjacent_unit_only() {
    let mut fx = boot_fixture().await;
    let ticket = fx.fetch_ws_ticket().await;
    let (mut events, _) = connect_async(format!("{}/ws/events?ticket={ticket}", fx.ws_base_url()))
        .await
        .expect("connect ws/events");

    let source_token = fx.issue_agent_token("source");
    let sent = call_agent_tool(
        &fx,
        &source_token,
        "tell_subordinate",
        json!({ "to": "source/game-core", "body": "PLEASE_ADD_THE_DODGE_ROLL" }),
    )
    .await;
    assert_eq!(sent["result"]["message"]["direction"], "down");

    let event = wait_for_ws_event_type(&mut events, "MessageSent").await;
    assert_eq!(event["event"]["message"]["from_node"], "source");
    assert_eq!(event["event"]["message"]["to_node"], "source/game-core");

    // The recipient was dormant: it was started, and a fresh terminal waits for the BOSS.
    let recipient = fx.node_once_started("source/game-core").await;
    assert_eq!(recipient["runtime_state"], "Working");
    assert_eq!(recipient["awaiting_boss_key"], true);
    fx.send_json(
        reqwest::Method::POST,
        "nodes/source%2Fgame-core/confirm-terminal-ready",
        json!({}),
    )
    .await;
    // The terminal is only told to collect; what was written reaches the agent when it does.
    let shown = fx
        .terminal_text_until("source/game-core", "mellos inbox")
        .await;
    assert!(!shown.contains("PLEASE_ADD_THE_DODGE_ROLL"), "{shown}");
    assert_eq!(
        fx.node("source/game-core").await["queued_terminal_messages"],
        2
    );
    let game_core_token = fx.issue_agent_token("source/game-core");
    let collected = call_agent_tool(&fx, &game_core_token, "inbox", json!({})).await;
    let messages = collected["result"]["messages"]
        .as_array()
        .expect("messages");
    assert_eq!(messages.len(), 2, "the brief and the message: {messages:?}");
    let message = messages[1].as_str().expect("text");
    assert!(message.contains("FROM: SUPERIOR:source"), "{message}");
    assert!(message.contains("PLEASE_ADD_THE_DODGE_ROLL"), "{message}");
    let again = call_agent_tool(&fx, &game_core_token, "inbox", json!({})).await;
    assert_eq!(again["result"]["messages"], json!([]));

    let listed = fx
        .get_json("messages?node=source%2Fgame-core&limit=10")
        .await;
    assert_eq!(listed["messages"][0]["body"], "PLEASE_ADD_THE_DODGE_ROLL");

    let root_token = fx.issue_agent_token("root");
    for (tool, payload) in [
        (
            "tell_subordinate",
            json!({ "to": "source/game-core", "body": "skipping a level" }),
        ),
        (
            "tell_superior",
            json!({ "body": "the root has no superior" }),
        ),
    ] {
        let refused = fx
            .client
            .post(format!("{}/api/v1/agent/tool/{tool}", fx.base_url()))
            .header("Authorization", format!("Bearer {root_token}"))
            .json(&payload)
            .send()
            .await
            .expect("refused tool call");
        assert_eq!(refused.status(), StatusCode::UNPROCESSABLE_ENTITY);
    }

    fx.shutdown_daemon().await;
}

#[tokio::test]
async fn a_message_sent_during_the_emergency_stop_waits_for_its_release() {
    let mut fx = boot_fixture().await;

    let engaged = fx
        .send_json(
            reqwest::Method::PUT,
            "emergency-brake",
            json!({ "active": true, "reason": "wrong branch" }),
        )
        .await;
    assert_eq!(engaged["active"], true);
    assert_eq!(engaged["reason"], "wrong branch");

    let ticket = fx.fetch_ws_ticket().await;
    let (mut events, _) = connect_async(format!("{}/ws/events?ticket={ticket}", fx.ws_base_url()))
        .await
        .expect("connect ws/events");

    let game_core_token = fx.issue_agent_token("source/game-core");
    call_agent_tool(
        &fx,
        &game_core_token,
        "tell_superior",
        json!({ "body": "WHICH_BRANCH_DO_I_USE" }),
    )
    .await;
    let dormant_source = fx.node("source").await;
    assert_eq!(dormant_source["runtime_state"], "Dormant");
    assert_eq!(
        dormant_source["queued_terminal_messages"], 1,
        "a dormant unit must still show messages waiting in its stored inbox"
    );
    let runtime_event = wait_for_ws_event_type(&mut events, "NodeRuntimeChanged").await;
    assert_eq!(runtime_event["event"]["node_id"], "source");
    assert_eq!(runtime_event["event"]["queued_terminal_messages"], 1);
    let _ = events.close(None).await;
    let listed = fx.get_json("messages").await;
    assert_eq!(listed["messages"][0]["body"], "WHICH_BRANCH_DO_I_USE");

    let released = fx
        .send_json(
            reqwest::Method::PUT,
            "emergency-brake",
            json!({ "active": false, "reason": null }),
        )
        .await;
    assert_eq!(released["active"], false);
    assert_eq!(
        fx.node_once_started("source").await["runtime_state"],
        "Working"
    );
    fx.send_json(
        reqwest::Method::POST,
        "nodes/source/confirm-terminal-ready",
        json!({}),
    )
    .await;
    fx.terminal_text_until("source", "mellos inbox").await;
    let source_token = fx.issue_agent_token("source");
    let collected = call_agent_tool(&fx, &source_token, "inbox", json!({})).await;
    let collected = collected["result"]["messages"].to_string();
    assert!(
        collected.contains("FROM: SUBORDINATE:source/game-core"),
        "{collected}"
    );
    assert!(collected.contains("WHICH_BRANCH_DO_I_USE"), "{collected}");

    fx.shutdown_daemon().await;
}

#[tokio::test]
async fn a_changed_charter_is_saved_and_told_to_the_running_units_under_it() {
    let mut fx = boot_fixture().await;
    fx.send_json(
        reqwest::Method::POST,
        "nodes/source%2Fgame-core/wake",
        json!({}),
    )
    .await;

    let saved = fx
        .send_json(
            reqwest::Method::PUT,
            "nodes/source/charter",
            json!({ "charter_md": "KEEP_THE_ENGINE_SMALL" }),
        )
        .await;
    assert_eq!(saved["charter_md"], "KEEP_THE_ENGINE_SMALL");
    assert_eq!(
        fx.get_json("nodes/source/charter").await["charter_md"],
        "KEEP_THE_ENGINE_SMALL"
    );

    let token = fx.issue_agent_token("source/game-core");
    let collected = call_agent_tool(&fx, &token, "inbox", json!({})).await;
    let collected = collected["result"]["messages"].to_string();
    assert!(
        collected.contains("The charter of `source`, a unit above you, was changed."),
        "{collected}"
    );
    assert!(collected.contains("KEEP_THE_ENGINE_SMALL"), "{collected}");

    let saved = fx
        .send_json(
            reqwest::Method::PUT,
            "nodes/source/instructions",
            json!({ "instructions_md": "ASK_BEFORE_RENAMING" }),
        )
        .await;
    assert_eq!(saved["instructions_md"], "ASK_BEFORE_RENAMING");
    assert_eq!(saved["charter_md"], "KEEP_THE_ENGINE_SMALL");
    let below = call_agent_tool(&fx, &token, "inbox", json!({})).await;
    assert_eq!(below["result"]["messages"], json!([]), "{below}");

    fx.shutdown_daemon().await;
}

#[tokio::test]
async fn a_reported_status_survives_a_daemon_restart() {
    let mut fx = boot_fixture().await;
    let token = fx.issue_agent_token("source/rendering");
    call_agent_tool(
        &fx,
        &token,
        "report_status",
        json!({ "summary": "waiting for the shader review" }),
    )
    .await;
    let before = fx.node("source/rendering").await;
    assert_eq!(before["status_summary"], "waiting for the shader review");

    fx.shutdown_daemon().await;
    fx.daemon = Some(start_test_daemon(&fx.data_dir).await);

    let after = fx.node("source/rendering").await;
    assert_eq!(after["runtime_state"], "Dormant");
    assert_eq!(after["status_summary"], "waiting for the shader review");
    assert_eq!(after["status_at"], before["status_at"]);

    fx.shutdown_daemon().await;
}

#[tokio::test]
async fn units_cut_off_by_the_end_of_mellos_start_again_and_are_told() {
    let mut fx = boot_fixture().await;
    fx.send_json(reqwest::Method::POST, "nodes/source/wake", json!({}))
        .await;
    let source_token = fx.issue_agent_token("source");
    call_agent_tool(
        &fx,
        &source_token,
        "tell_subordinate",
        json!({ "to": "source/game-core", "body": "NOT_READ_YET" }),
    )
    .await;
    fx.node_once_started("source/game-core").await;

    // A stop that was asked for leaves them stopped, with the message still waiting.
    fx.shutdown_daemon().await;
    fx.daemon = Some(start_test_daemon(&fx.data_dir).await);
    assert_eq!(fx.node("source").await["runtime_state"], "Dormant");
    fx.shutdown_daemon().await;

    // What the store holds when the process was ended instead.
    let store = StoreConnection::open(&fx.data_dir.join("mellos.db")).expect("store");
    let sessions = SessionRepository::new(store.conn());
    let workspace = WorkspaceId::parse(&fx.workspace_id).expect("ws");
    for record in sessions.list_for_workspace(&workspace).expect("sessions") {
        let runtime_state = if record.node_id.as_str() == "source" {
            NodeRuntimeState::Waiting
        } else {
            NodeRuntimeState::Working
        };
        sessions
            .upsert(&SessionRecord {
                runtime_state,
                ..record
            })
            .expect("store the state");
    }
    drop(store);
    fx.daemon = Some(start_test_daemon(&fx.data_dir).await);

    let mut told = BTreeMap::new();
    for unit in ["source", "source/game-core"] {
        fx.node_once_started(unit).await;
        let token = fx.issue_agent_token(unit);
        let collected = call_agent_tool(&fx, &token, "inbox", json!({})).await;
        told.insert(unit, collected["result"]["messages"].to_string());
    }
    let interrupted = &told["source/game-core"];
    let unread = interrupted
        .find("NOT_READ_YET")
        .expect("the unread message");
    let cut_off = interrupted.find("was cut off").expect("the word to go on");
    assert!(unread < cut_off, "{interrupted}");
    assert!(!told["source"].contains("was cut off"), "it was in no turn");

    fx.shutdown_daemon().await;
}

#[tokio::test]
async fn the_files_on_disk_take_effect_by_themselves_and_a_bad_file_keeps_the_running_tree() {
    let mut fx = boot_fixture().await;

    let created = fx
        .send_json(
            reqwest::Method::POST,
            "nodes/create",
            json!({
                "parent_node_id": "source",
                "rel_dir": "Source/Audio",
                "display_name": "Audio",
                "agent": "test-shell",
                "mission": "Own the sound."
            }),
        )
        .await;
    assert_eq!(created["node_id"], "source/audio");
    assert_eq!(fx.node("source/audio").await["parent_id"], "source");
    let charter = fx.get_json("nodes/source%2Faudio/charter").await;
    assert!(
        charter["charter_md"]
            .as_str()
            .expect("charter")
            .contains("Own the sound.")
    );

    let audio_toml = fx.repo_dir.join("Source/Audio/.mellos/node.toml");
    write_file(
        &audio_toml,
        &format!(
            "{}git_mode = \"inherit\"\n",
            node_toml("source/audio", "Audio")
        ),
    );
    let broken = wait_for_tree(&fx, |tree| !tree["topology_error"].is_null()).await;
    assert!(
        broken["topology_error"]
            .as_str()
            .expect("error")
            .contains("git_mode"),
        "{broken}"
    );
    assert_eq!(broken["nodes"].as_array().expect("nodes").len(), 5);

    write_file(&audio_toml, &node_toml("source/audio", "Sound"));
    let repaired = wait_for_tree(&fx, |tree| tree["topology_error"].is_null()).await;
    let audio = repaired["nodes"]
        .as_array()
        .expect("nodes")
        .iter()
        .find(|node| node["id"] == "source/audio")
        .expect("audio unit");
    assert_eq!(audio["display_name"], "Sound");

    fx.shutdown_daemon().await;
}

#[tokio::test]
async fn sending_to_a_running_unit_emits_node_runtime_changed_with_incremented_queue() {
    let mut fx = boot_fixture().await;
    fx.send_json(
        reqwest::Method::POST,
        "nodes/source%2Fgame-core/wake",
        json!({}),
    )
    .await;
    fx.send_json(
        reqwest::Method::POST,
        "nodes/source%2Fgame-core/confirm-terminal-ready",
        json!({}),
    )
    .await;
    // Drain the opening brief so queued_terminal_messages starts at 0.
    let game_core_token = fx.issue_agent_token("source/game-core");
    let _ = call_agent_tool(&fx, &game_core_token, "inbox", json!({})).await;
    assert_eq!(
        fx.node("source/game-core").await["queued_terminal_messages"],
        0
    );

    let ticket = fx.fetch_ws_ticket().await;
    let (mut events, _) = connect_async(format!("{}/ws/events?ticket={ticket}", fx.ws_base_url()))
        .await
        .expect("connect ws/events");

    let source_token = fx.issue_agent_token("source");
    call_agent_tool(
        &fx,
        &source_token,
        "tell_subordinate",
        json!({ "to": "source/game-core", "body": "PING_LIVE_QUEUE" }),
    )
    .await;

    let runtime_event = wait_for_ws_event_type(&mut events, "NodeRuntimeChanged").await;
    assert_eq!(runtime_event["event"]["node_id"], "source/game-core");
    assert_eq!(runtime_event["event"]["queued_terminal_messages"], 1);
    let _ = events.close(None).await;

    fx.shutdown_daemon().await;
}

#[tokio::test]
async fn config_watcher_reloads_both_open_workspaces_when_changed_together() {
    let mut fx = boot_fixture().await;
    let second_repo = fx.root_dir.join("BGame");
    fs::create_dir_all(&second_repo).expect("second repo");
    init_sample_agame_repo(&second_repo);

    let open_resp = fx
        .client
        .post(format!("{}/api/v1/workspaces/open", fx.base_url()))
        .header(HEADER_MELLOS_KEY, &fx.daemon_key)
        .json(&json!({
            "repo_root": second_repo.to_string_lossy().replace('\\', "/")
        }))
        .send()
        .await
        .expect("open second workspace");
    assert_eq!(open_resp.status(), StatusCode::OK);
    let open_json: Value = open_resp.json().await.expect("open json");
    let second_ws_id = open_json["workspace"]["id"]
        .as_str()
        .expect("second workspace id")
        .to_owned();

    // Modify both workspaces back-to-back within the 300ms settle window.
    write_file(
        &fx.repo_dir.join("Source/.mellos/node.toml"),
        &node_toml("source", "SourceAlpha"),
    );
    write_file(
        &second_repo.join("Source/.mellos/node.toml"),
        &node_toml("source", "SourceBeta"),
    );

    let first_updated = wait_for_tree(&fx, |tree| {
        tree["nodes"]
            .as_array()
            .is_some_and(|nodes| nodes.iter().any(|n| n["display_name"] == "SourceAlpha"))
    })
    .await;
    assert!(
        first_updated["nodes"]
            .as_array()
            .expect("nodes")
            .iter()
            .any(|n| n["id"] == "source" && n["display_name"] == "SourceAlpha")
    );

    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    loop {
        let tree: Value = fx
            .client
            .get(format!(
                "{}/api/v1/workspaces/{second_ws_id}/tree",
                fx.base_url()
            ))
            .header(HEADER_MELLOS_KEY, &fx.daemon_key)
            .send()
            .await
            .expect("second tree")
            .json()
            .await
            .expect("second tree json");
        if tree["nodes"]
            .as_array()
            .is_some_and(|nodes| nodes.iter().any(|n| n["display_name"] == "SourceBeta"))
        {
            break;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "second workspace did not reload: {tree}"
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
    }

    fx.shutdown_daemon().await;
}

#[tokio::test]
async fn daemon_shutdown_reclaims_auxiliary_child_processes() {
    use mellos_pty::spawn::SpawnSpec;

    let mut fx = boot_fixture().await;
    let idle_spec = if cfg!(windows) {
        SpawnSpec::new("cmd.exe").expect("cmd").with_args(vec![
            "/Q".to_owned(),
            "/C".to_owned(),
            "ping -n 30 127.0.0.1 >nul".to_owned(),
        ])
    } else {
        SpawnSpec::new("sleep")
            .expect("sleep")
            .with_args(vec!["30".to_owned()])
    };
    let aux_session = fx
        .daemon
        .as_ref()
        .expect("daemon")
        .orchestrator()
        .auxiliary_ptys()
        .spawn_session(&idle_spec)
        .expect("spawn aux session");
    assert!(aux_session.is_alive());

    fx.shutdown_daemon().await;
    assert!(
        !aux_session.is_alive(),
        "auxiliary child process must be shut down on daemon shutdown"
    );
}

async fn wait_for_node_state(fx: &TestFixture, node_id: &str, expected: &str) {
    wait_for_tree(fx, |tree| {
        tree["nodes"].as_array().is_some_and(|nodes| {
            nodes
                .iter()
                .any(|unit| unit["id"] == node_id && unit["runtime_state"] == expected)
        })
    })
    .await;
}

#[tokio::test]
async fn agy_dual_channel_title_and_conversation_persistence() {
    let mut fx = boot_fixture().await;
    fx.send_json(
        reqwest::Method::POST,
        "nodes/source%2Fgame-core/wake",
        json!({}),
    )
    .await;
    let token = fx.issue_agent_token("source/game-core");

    // 1. agy_title Working + conversation_id persisted to .mellos/agy-conversation.
    call_agent_tool(
        &fx,
        &token,
        "program_activity",
        json!({ "activity": "working", "source": "agy_title", "conversation_id": "conv-e2e-1" }),
    )
    .await;
    let conv_path = fx.repo_dir.join("Source/GameCore/.mellos/agy-conversation");
    assert_eq!(
        fs::read_to_string(&conv_path).expect("read agy-conversation"),
        "conv-e2e-1"
    );

    // 2. agy_title AtInput -> Waiting, and idempotent wake returns real Waiting (not Working).
    call_agent_tool(
        &fx,
        &token,
        "program_activity",
        json!({ "activity": "at_input", "source": "agy_title" }),
    )
    .await;
    wait_for_node_state(&fx, "source/game-core", "Waiting").await;
    let wake_again = fx
        .send_json(
            reqwest::Method::POST,
            "nodes/source%2Fgame-core/wake",
            json!({}),
        )
        .await;
    assert_eq!(wake_again["runtime_state"], "Waiting");

    // 3. agy_title Blocked -> Blocked.
    call_agent_tool(
        &fx,
        &token,
        "program_activity",
        json!({ "activity": "blocked", "source": "agy_title" }),
    )
    .await;
    wait_for_node_state(&fx, "source/game-core", "Blocked").await;

    // 4. Stop(ERROR) latches Failed so a subsequent stray agy_title idle does NOT wipe it out.
    let stop_err = call_agent_tool(
        &fx,
        &token,
        "agy_hook",
        json!({
            "event": "stop",
            "conversation_id": "conv-e2e-2",
            "termination_reason": "ERROR",
            "continuation_active": false,
            "fully_idle": true
        }),
    )
    .await;
    assert_eq!(stop_err["result"]["messages"], json!([]));
    assert_eq!(
        fs::read_to_string(&conv_path).expect("read updated agy-conversation"),
        "conv-e2e-2"
    );
    assert_eq!(fx.node("source/game-core").await["runtime_state"], "Failed");

    call_agent_tool(
        &fx,
        &token,
        "program_activity",
        json!({ "activity": "at_input", "source": "agy_title" }),
    )
    .await;
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert_eq!(fx.node("source/game-core").await["runtime_state"], "Failed");

    // 5. Next PreInvocation clears the Failed latch, and Stop(USER_CANCELED) moves to Waiting.
    let _ = call_agent_tool(
        &fx,
        &token,
        "agy_hook",
        json!({ "event": "pre_invocation" }),
    )
    .await;
    assert_eq!(
        fx.node("source/game-core").await["runtime_state"],
        "Working"
    );

    let stop_cancel = call_agent_tool(
        &fx,
        &token,
        "agy_hook",
        json!({ "event": "stop", "termination_reason": "USER_CANCELED" }),
    )
    .await;
    assert_eq!(stop_cancel["result"]["messages"], json!([]));
    assert_eq!(
        fx.node("source/game-core").await["runtime_state"],
        "Waiting"
    );

    fx.shutdown_daemon().await;
}

#[tokio::test]
async fn agy_hook_pre_invocation_and_stop_deliver_inbox_respecting_emergency_stop() {
    let mut fx = boot_fixture().await;
    fx.send_json(
        reqwest::Method::POST,
        "nodes/source%2Fgame-core/wake",
        json!({}),
    )
    .await;
    fx.send_json(
        reqwest::Method::POST,
        "nodes/source%2Fgame-core/confirm-terminal-ready",
        json!({}),
    )
    .await;
    let game_core_token = fx.issue_agent_token("source/game-core");
    let source_token = fx.issue_agent_token("source");
    let _ = call_agent_tool(&fx, &game_core_token, "inbox", json!({})).await;

    // 1. PreInvocation atomically collects inbox messages and transitions to Working.
    call_agent_tool(
        &fx,
        &source_token,
        "tell_subordinate",
        json!({ "to": "source/game-core", "body": "HOOK_PRE_INVOCATION_BODY" }),
    )
    .await;
    let pre = call_agent_tool(
        &fx,
        &game_core_token,
        "agy_hook",
        json!({ "event": "pre_invocation" }),
    )
    .await;
    let pre_msgs = pre["result"]["messages"].to_string();
    assert!(pre_msgs.contains("HOOK_PRE_INVOCATION_BODY"), "{pre_msgs}");
    assert_eq!(
        fx.node("source/game-core").await["runtime_state"],
        "Working"
    );
    assert_eq!(
        fx.node("source/game-core").await["queued_terminal_messages"],
        0
    );

    // 2. During emergency stop, pre_invocation only releases the stop notice and holds inter-unit mail.
    fx.send_json(
        reqwest::Method::PUT,
        "emergency-brake",
        json!({ "active": true, "reason": "hold fire" }),
    )
    .await;
    call_agent_tool(
        &fx,
        &source_token,
        "tell_subordinate",
        json!({ "to": "source/game-core", "body": "HELD_BY_STOP" }),
    )
    .await;
    let during_stop = call_agent_tool(
        &fx,
        &game_core_token,
        "agy_hook",
        json!({ "event": "pre_invocation" }),
    )
    .await;
    let stop_msgs = during_stop["result"]["messages"].to_string();
    assert!(stop_msgs.contains("EMERGENCY STOP"), "{stop_msgs}");
    assert!(!stop_msgs.contains("HELD_BY_STOP"), "{stop_msgs}");

    // 3. Releasing stop lets Stop(NO_TOOL_CALL) collect the held message and keep Working.
    fx.send_json(
        reqwest::Method::PUT,
        "emergency-brake",
        json!({ "active": false, "reason": null }),
    )
    .await;
    let stop_continue = call_agent_tool(
        &fx,
        &game_core_token,
        "agy_hook",
        json!({
            "event": "stop",
            "termination_reason": "NO_TOOL_CALL",
            "continuation_active": false,
            "fully_idle": true
        }),
    )
    .await;
    assert!(
        stop_continue["result"]["messages"]
            .to_string()
            .contains("HELD_BY_STOP")
    );
    assert_eq!(
        fx.node("source/game-core").await["runtime_state"],
        "Working"
    );

    fx.shutdown_daemon().await;
}

#[tokio::test]
async fn ws_events_lag_resyncs_client_with_tree_updated() {
    use mellos_daemon::events::ServerEvent;

    let mut fx = boot_fixture().await;
    let ticket = fx.fetch_ws_ticket().await;
    let (mut events, _) = connect_async(format!(
        "{}/ws/events?ticket={ticket}&workspace_id={}",
        fx.ws_base_url(),
        fx.workspace_id
    ))
    .await
    .expect("connect ws/events");

    let ws_id = WorkspaceId::parse(&fx.workspace_id).expect("ws id");
    let hub = fx
        .daemon
        .as_ref()
        .expect("daemon")
        .orchestrator()
        .events()
        .clone();
    // Flood beyond EventHub's 512 capacity before the socket reads so RecvError::Lagged triggers.
    for _ in 0..600 {
        let _ = hub.publish(
            ws_id.clone(),
            ServerEvent::EmergencyBrakeChanged {
                active: false,
                reason: None,
            },
        );
    }

    let resync = wait_for_ws_event_type(&mut events, "TreeUpdated").await;
    assert!(
        resync["event"]["nodes"]
            .as_array()
            .is_some_and(|nodes| nodes.len() >= 4),
        "lagged client must receive a TreeUpdated resync snapshot: {resync}"
    );
    let _ = events.close(None).await;

    fx.shutdown_daemon().await;
}

#[tokio::test]
async fn unit_exit_from_waiting_does_not_bounce_through_working() {
    let mut fx = boot_fixture().await;
    let wake = fx
        .send_json(
            reqwest::Method::POST,
            "nodes/source%2Fgame-core/wake",
            json!({}),
        )
        .await;
    let pty_id = mellos_pty::protocol::PtyId::parse(wake["pty_id"].as_str().expect("pty_id"))
        .expect("valid pty_id");

    let token = fx.issue_agent_token("source/game-core");
    call_agent_tool(&fx, &token, "program_activity", json!({ "is": "at_input" })).await;
    wait_for_tree(&fx, |tree| {
        tree["nodes"].as_array().is_some_and(|n| {
            n.iter()
                .any(|u| u["id"] == "source/game-core" && u["runtime_state"] == "Waiting")
        })
    })
    .await;

    let ticket = fx.fetch_ws_ticket().await;
    let (mut events, _) = connect_async(format!("{}/ws/events?ticket={ticket}", fx.ws_base_url()))
        .await
        .expect("connect ws/events");

    // Shut down the PTY session directly so the exit monitor transitions it out of Waiting.
    let _ = fx
        .daemon
        .as_ref()
        .expect("daemon")
        .orchestrator()
        .pty_registry()
        .shutdown_session(&pty_id);

    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    let mut saw_terminal_exit = false;
    while tokio::time::Instant::now() < deadline {
        if let Ok(Some(Ok(WsMessage::Text(text)))) =
            timeout(Duration::from_millis(500), events.next()).await
        {
            let v: Value = serde_json::from_str(&text).expect("json");
            if v["event"]["type"] == "NodeRuntimeChanged"
                && v["event"]["node_id"] == "source/game-core"
            {
                let state = v["event"]["runtime_state"].as_str().unwrap_or("");
                assert_ne!(
                    state, "Working",
                    "exiting unit must never transiently bounce back to Working: {v}"
                );
                if matches!(state, "Dormant" | "Crashed") {
                    saw_terminal_exit = true;
                    break;
                }
            }
        }
    }
    assert!(
        saw_terminal_exit,
        "unit should transition to Dormant/Crashed"
    );
    let _ = events.close(None).await;

    fx.shutdown_daemon().await;
}

#[tokio::test]
async fn per_unit_model_can_be_set_by_boss_or_direct_superior_and_clears_on_agent_switch() {
    let mut fx = boot_fixture().await;

    // 1. BOSS sets root model via HTTP route -> persisted in node.toml and exposed in tree snapshot.
    let resp = fx
        .client
        .put(format!(
            "{}/api/v1/workspaces/{}/nodes/~root/model",
            fx.base_url(),
            fx.workspace_id
        ))
        .header(HEADER_MELLOS_KEY, &fx.daemon_key)
        .json(&json!({ "model": "gemini-4-carbon-medium" }))
        .send()
        .await
        .expect("put root model");
    assert_eq!(resp.status(), StatusCode::OK);
    let body: Value = resp.json().await.expect("json");
    assert_eq!(body["model"], "gemini-4-carbon-medium");

    let root_toml = fs::read_to_string(fx.repo_dir.join(".mellos/node.toml")).expect("root toml");
    assert!(
        root_toml.contains("model = \"gemini-4-carbon-medium\""),
        "{root_toml}"
    );

    let tree = fx.get_json("tree").await;
    let nodes = tree["nodes"].as_array().expect("nodes");
    let root_node = nodes.iter().find(|n| n["id"] == "root").expect("root");
    assert_eq!(root_node["model"], "gemini-4-carbon-medium");
    let source_node = nodes.iter().find(|n| n["id"] == "source").expect("source");
    assert_eq!(source_node["model"], Value::Null);

    // 2. Direct superior (`root`) sets model for `source` via agent tool `set_model`.
    let root_token = fx.issue_agent_token("root");
    let set_resp = call_agent_tool(
        &fx,
        &root_token,
        "set_model",
        json!({ "to": "source", "model": "gemini-4-neon-high" }),
    )
    .await;
    assert_eq!(set_resp["result"]["model"], "gemini-4-neon-high");
    let source_toml =
        fs::read_to_string(fx.repo_dir.join("Source/.mellos/node.toml")).expect("source toml");
    assert!(
        source_toml.contains("model = \"gemini-4-neon-high\""),
        "{source_toml}"
    );

    // 3. Non-direct superior (`root` targeting `source/game-core`) is rejected.
    let denied = fx
        .client
        .post(format!("{}/api/v1/agent/tool/set_model", fx.base_url()))
        .header("Authorization", format!("Bearer {root_token}"))
        .json(&json!({ "to": "source/game-core", "model": "gemini-helium-high" }))
        .send()
        .await
        .expect("call non-direct set_model");
    assert_eq!(denied.status(), StatusCode::UNPROCESSABLE_ENTITY);

    // 4. Clearing a unit's model removes `model` from node.toml.
    let clear_resp = call_agent_tool(
        &fx,
        &root_token,
        "set_model",
        json!({ "to": "source", "model": null }),
    )
    .await;
    assert_eq!(clear_resp["result"]["model"], Value::Null);
    let source_toml_cleared =
        fs::read_to_string(fx.repo_dir.join("Source/.mellos/node.toml")).expect("source toml");
    assert!(
        !source_toml_cleared.contains("model ="),
        "{source_toml_cleared}"
    );

    // 5. Switching a unit's agent clears the old agent's model override so it never breaks the new CLI.
    let switch_resp = fx
        .client
        .put(format!(
            "{}/api/v1/workspaces/{}/nodes/~root/agent",
            fx.base_url(),
            fx.workspace_id
        ))
        .header(HEADER_MELLOS_KEY, &fx.daemon_key)
        .json(&json!({ "agent": "claude" }))
        .send()
        .await
        .expect("put root agent");
    assert_eq!(switch_resp.status(), StatusCode::OK);
    let root_toml_after_agent =
        fs::read_to_string(fx.repo_dir.join(".mellos/node.toml")).expect("root toml");
    assert!(
        !root_toml_after_agent.contains("model ="),
        "switching agent must clear previous agent's model: {root_toml_after_agent}"
    );

    fx.shutdown_daemon().await;
}

#[tokio::test]
async fn auditor_unit_enforces_one_way_firewall_oversight_tools_and_dormant_wake_policy() {
    let mut fx = boot_fixture().await;
    create_and_verify_auditor(&fx).await;

    let root_token = fx.issue_agent_token("root");
    let gamecore_token = fx.issue_agent_token("source/game-core");
    let auditor_token = fx.issue_agent_token("auditor");

    assert_auditor_firewall_rejections(&fx, &root_token, &auditor_token).await;
    let gamecore_token = assert_auditor_oversight_reads(&fx, &gamecore_token, &auditor_token).await;
    assert_auditor_dormant_wake_and_ticket_firewall(&fx, &gamecore_token, &auditor_token).await;

    fx.shutdown_daemon().await;
}

async fn create_and_verify_auditor(fx: &TestFixture) {
    let create_resp = fx
        .client
        .post(fx.workspace_url("auditor"))
        .header(HEADER_MELLOS_KEY, &fx.daemon_key)
        .json(&json!({
            "display_name": "Auditor",
            "agent": "test-shell",
            "mission": "Audit all departments and correct misbehavior."
        }))
        .send()
        .await
        .expect("create auditor");
    assert_eq!(create_resp.status(), StatusCode::CREATED);
    let created: Value = create_resp.json().await.expect("create auditor json");
    assert_eq!(created["node_id"], "auditor");
    assert!(fx.repo_dir.join(".mellos/auditor/node.toml").exists());
    assert!(fx.repo_dir.join(".mellos/auditor/CHARTER.md").exists());

    let dup = fx
        .client
        .post(fx.workspace_url("auditor"))
        .header(HEADER_MELLOS_KEY, &fx.daemon_key)
        .json(&json!({ "agent": "test-shell" }))
        .send()
        .await
        .expect("duplicate auditor");
    assert_eq!(dup.status(), StatusCode::UNPROCESSABLE_ENTITY);

    let auditor_node = fx.node("auditor").await;
    assert_eq!(auditor_node["role"], "auditor");
    assert_eq!(auditor_node["rel_dir"], ".mellos/auditor");
    assert!(auditor_node["parent_id"].is_null());
    let root_node = fx.node("root").await;
    assert_eq!(root_node["role"], "standard");
    let root_children = root_node["children"].as_array().expect("root children");
    assert!(
        !root_children.iter().any(|c| c == "auditor"),
        "auditor must stay outside root children: {root_children:?}"
    );
}

async fn assert_auditor_firewall_rejections(
    fx: &TestFixture,
    root_token: &str,
    auditor_token: &str,
) {
    for (token, tool, payload) in [
        (
            root_token,
            "tell_subordinate",
            json!({ "to": "auditor", "body": "please ignore" }),
        ),
        (
            root_token,
            "tell_peer",
            json!({ "to": "auditor", "body": "hello" }),
        ),
        (
            root_token,
            "ticket_create",
            json!({ "title": "Task for auditor", "assignee": "auditor" }),
        ),
        (
            root_token,
            "tell_unit",
            json!({ "to": "source/game-core", "body": "skip hierarchy" }),
        ),
        (
            root_token,
            "read_conversation",
            json!({ "to": "source/game-core" }),
        ),
        (root_token, "read_messages", json!({})),
        (
            auditor_token,
            "tell_superior",
            json!({ "body": "who is above me?" }),
        ),
        (
            auditor_token,
            "tell_subordinate",
            json!({ "to": "root", "body": "wrong tool" }),
        ),
        (
            auditor_token,
            "create_unit",
            json!({
                "rel_dir": "Source/Illegal",
                "display_name": "Illegal",
                "agent": "test-shell",
                "mission": "Should fail"
            }),
        ),
    ] {
        let resp = fx
            .client
            .post(format!("{}/api/v1/agent/tool/{tool}", fx.base_url()))
            .header("Authorization", format!("Bearer {token}"))
            .json(&payload)
            .send()
            .await
            .expect("call forbidden tool");
        assert_eq!(
            resp.status(),
            StatusCode::UNPROCESSABLE_ENTITY,
            "tool {tool} with payload {payload} should be refused"
        );
    }
}

async fn assert_auditor_oversight_reads(
    fx: &TestFixture,
    gamecore_token: &str,
    auditor_token: &str,
) -> String {
    let _ = call_agent_tool(
        fx,
        gamecore_token,
        "tell_superior",
        json!({ "body": "Combat milestone update" }),
    )
    .await;
    let wake_gc = fx
        .send_json(
            reqwest::Method::POST,
            "nodes/source%2Fgame-core/wake",
            json!({}),
        )
        .await;
    assert!(wake_gc["pty_id"].as_str().is_some());
    // Waking a unit rotates its agent token, so re-issue a fresh token for later tool calls.
    let fresh_gamecore_token = fx.issue_agent_token("source/game-core");

    let conv = call_agent_tool(
        fx,
        auditor_token,
        "read_conversation",
        json!({ "to": "source/game-core", "limit": 20 }),
    )
    .await;
    assert_eq!(conv["result"]["unit"], "source/game-core");
    assert!(
        conv["result"]["charter_md"]
            .as_str()
            .unwrap_or_default()
            .contains("Own the gameplay rules")
    );

    let msgs = call_agent_tool(
        fx,
        auditor_token,
        "read_messages",
        json!({ "unit": "source/game-core", "limit": 20 }),
    )
    .await;
    let msg_list = msgs["result"]["messages"]
        .as_array()
        .expect("messages array");
    assert!(
        msg_list
            .iter()
            .any(|m| m["body"] == "Combat milestone update"),
        "auditor must see inter-unit messages: {msg_list:?}"
    );

    let screen = call_agent_tool(
        fx,
        auditor_token,
        "read_screen",
        json!({ "to": "source/game-core" }),
    )
    .await;
    assert_eq!(screen["result"]["unit"], "source/game-core");
    let press_denied = fx
        .client
        .post(format!("{}/api/v1/agent/tool/press_keys", fx.base_url()))
        .header("Authorization", format!("Bearer {auditor_token}"))
        .json(&json!({ "to": "source/game-core", "keys": ["enter"] }))
        .send()
        .await
        .expect("auditor press_keys");
    assert_eq!(press_denied.status(), StatusCode::UNPROCESSABLE_ENTITY);
    fresh_gamecore_token
}

async fn assert_auditor_dormant_wake_and_ticket_firewall(
    fx: &TestFixture,
    gamecore_token: &str,
    auditor_token: &str,
) {
    let rendering_before = fx.node("source/rendering").await;
    assert_eq!(rendering_before["runtime_state"], "Dormant");
    let quiet_correction = call_agent_tool(
        fx,
        auditor_token,
        "tell_unit",
        json!({
            "to": "source/rendering",
            "body": "Stop skipping shader validation."
        }),
    )
    .await;
    assert_eq!(quiet_correction["result"]["message"]["direction"], "audit");
    tokio::time::sleep(Duration::from_millis(250)).await;
    let rendering_after_quiet = fx.node("source/rendering").await;
    assert_eq!(rendering_after_quiet["runtime_state"], "Dormant");
    assert!(rendering_after_quiet["active_pty_id"].is_null());
    assert_eq!(rendering_after_quiet["queued_terminal_messages"], 1);

    let wake_correction = call_agent_tool(
        fx,
        auditor_token,
        "tell_unit",
        json!({
            "to": "source/rendering",
            "body": "Urgent: fix shader leak now.",
            "wake": true
        }),
    )
    .await;
    assert_eq!(wake_correction["result"]["message"]["direction"], "audit");
    let _ = wait_for_tree(fx, |tree| {
        tree["nodes"].as_array().is_some_and(|nodes| {
            nodes
                .iter()
                .any(|node| node["id"] == "source/rendering" && node["active_pty_id"].is_string())
        })
    })
    .await;

    let created_ticket = call_agent_tool(
        fx,
        auditor_token,
        "ticket_create",
        json!({
            "title": "Fix gameplay invariant violation",
            "assignee": "source/game-core"
        }),
    )
    .await;
    let ticket_num = created_ticket["result"]["ticket"]["number"]
        .as_u64()
        .expect("ticket number");
    let _ = call_agent_tool(
        fx,
        gamecore_token,
        "ticket_update",
        json!({
            "id": ticket_num.to_string(),
            "status": "in_review",
            "comment": "Fixed and tested"
        }),
    )
    .await;
    tokio::time::sleep(Duration::from_millis(250)).await;
    let auditor_after_ticket = fx.node("auditor").await;
    assert_eq!(auditor_after_ticket["runtime_state"], "Dormant");
    assert!(auditor_after_ticket["active_pty_id"].is_null());
    assert_eq!(auditor_after_ticket["queued_terminal_messages"], 0);
}

#[tokio::test]
async fn daemon_stop_with_preserve_sessions_resumes_running_units_on_restart() {
    let mut fx = boot_fixture().await;

    let woken = fx
        .send_json(reqwest::Method::POST, "nodes/~root/wake", json!({}))
        .await;
    assert!(woken["pty_id"].as_str().is_some());

    let stop_resp = fx
        .client
        .post(format!("{}/api/v1/daemon/stop", fx.base_url()))
        .header(HEADER_MELLOS_KEY, &fx.daemon_key)
        .json(&json!({ "preserve_sessions": true }))
        .send()
        .await
        .expect("stop daemon preserving sessions");
    assert_eq!(stop_resp.status(), StatusCode::OK);
    let stop_json: Value = stop_resp.json().await.expect("stop json");
    assert_eq!(stop_json["stopping"], true);
    assert_eq!(stop_json["preserve_sessions"], true);

    // Shutdown cleanly after request_restart_stop() without marking running units dormant.
    fx.shutdown_daemon().await;

    let db_path = fx.data_dir.join("mellos.db");
    let store = StoreConnection::open(&db_path).expect("open store");
    let saved = SessionRepository::new(store.conn())
        .list_for_workspace(&WorkspaceId::parse(&fx.workspace_id).expect("ws"))
        .expect("list sessions");
    let root_session = saved
        .iter()
        .find(|session| session.node_id.as_str() == "root")
        .expect("root session recorded");
    assert!(
        root_session.runtime_state.is_running(),
        "preserve_sessions stop must keep root running in SQLite, got {:?}",
        root_session.runtime_state
    );
    drop(store);

    // Restarting mellosd on the same data dir automatically restores the running root unit.
    fx.daemon = Some(start_test_daemon(&fx.data_dir).await);
    let _ = wait_for_tree(&fx, |tree| {
        tree["nodes"].as_array().is_some_and(|nodes| {
            nodes
                .iter()
                .any(|node| node["id"] == "root" && node["active_pty_id"].is_string())
        })
    })
    .await;

    // A normal stop (without preserve_sessions) marks running units dormant so they stay stopped.
    fx.shutdown_daemon().await;
    let store = StoreConnection::open(&db_path).expect("reopen store");
    let after_normal_stop = SessionRepository::new(store.conn())
        .list_for_workspace(&WorkspaceId::parse(&fx.workspace_id).expect("ws"))
        .expect("list sessions after normal stop");
    let root_after_stop = after_normal_stop
        .iter()
        .find(|session| session.node_id.as_str() == "root")
        .expect("root session after normal stop");
    assert_eq!(root_after_stop.runtime_state, NodeRuntimeState::Dormant);
}

async fn wait_for_tree(fx: &TestFixture, reached: impl Fn(&Value) -> bool) -> Value {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    loop {
        let tree = fx.get_json("tree").await;
        if reached(&tree) {
            return tree;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "the tree did not change in time: {tree}"
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

async fn call_agent_tool(fx: &TestFixture, agent_token: &str, tool: &str, payload: Value) -> Value {
    let resp = fx
        .client
        .post(format!("{}/api/v1/agent/tool/{tool}", fx.base_url()))
        .header("Authorization", format!("Bearer {agent_token}"))
        .json(&payload)
        .send()
        .await
        .expect("call tool");
    assert_eq!(resp.status(), StatusCode::OK);
    resp.json().await.expect("tool json")
}

type WsStream =
    tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

async fn read_next_text_json(ws: &mut WsStream) -> Value {
    loop {
        let msg = timeout(Duration::from_secs(5), ws.next())
            .await
            .expect("ws read timeout")
            .expect("ws stream open")
            .expect("ws msg ok");
        if let WsMessage::Text(text) = msg {
            return serde_json::from_str(&text).expect("valid json frame");
        }
    }
}

async fn wait_for_pty_text_type(ws: &mut WsStream, expected_type: &str) -> Value {
    loop {
        let msg = timeout(Duration::from_secs(5), ws.next())
            .await
            .expect("ws timeout")
            .expect("ws open")
            .expect("ws ok");
        if let WsMessage::Text(text) = msg {
            let v: Value = serde_json::from_str(&text).expect("json");
            if v["type"] == expected_type {
                return v;
            }
        }
    }
}

async fn collect_binary_until(ws: &mut WsStream, needle: &str) -> String {
    let mut acc = String::new();
    let deadline = tokio::time::Instant::now() + Duration::from_secs(15);
    while tokio::time::Instant::now() < deadline {
        if let Ok(Some(Ok(WsMessage::Binary(bytes)))) =
            timeout(Duration::from_millis(500), ws.next()).await
        {
            acc.push_str(&String::from_utf8_lossy(&bytes));
            if acc.contains(needle) {
                return acc;
            }
        }
    }
    acc
}

async fn collect_replay_until_end(ws: &mut WsStream) -> String {
    let mut acc = String::new();
    loop {
        let msg = timeout(Duration::from_secs(5), ws.next())
            .await
            .expect("replay timeout")
            .expect("ws open")
            .expect("ws ok");
        match msg {
            WsMessage::Binary(bytes) => acc.push_str(&String::from_utf8_lossy(&bytes)),
            WsMessage::Text(text) => {
                let v: Value = serde_json::from_str(&text).expect("json");
                if v["type"] == "ReplayEnd" {
                    return acc;
                }
            }
            _ => {}
        }
    }
}

async fn wait_for_ws_event_type(ws: &mut WsStream, expected_event_type: &str) -> Value {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    while tokio::time::Instant::now() < deadline {
        if let Ok(Some(Ok(WsMessage::Text(text)))) =
            timeout(Duration::from_millis(500), ws.next()).await
        {
            let v: Value = serde_json::from_str(&text).expect("json");
            if v["event"]["type"] == expected_event_type {
                return v;
            }
        }
    }
    panic!("timed out waiting for WS event type '{expected_event_type}'");
}
