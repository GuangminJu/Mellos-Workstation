#![forbid(unsafe_code)]

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use base64::Engine as _;
use futures_util::{SinkExt, StreamExt};
use mellos_adapters::generic::{CustomAgentRegistry, CustomAgentSpec};
use mellos_core::data::node::{CustomAgentName, NodeId};
use mellos_core::data::paths::RepoRoot;
use mellos_core::data::text::NonEmptyText;
use mellos_daemon::id_gen::generate_prefixed_id;
use mellos_daemon::security::{AgentPrincipal, HEADER_MELLOS_KEY};
use mellos_daemon::server::{DaemonHandle, DaemonOptions, start_daemon};
use mellos_daemon::workspace_loader::load_workspace_from_disk;
use mellos_store::workspaces::WorkspaceId;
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
    let (program, start_args) = if cfg!(windows) {
        (
            PathBuf::from("cmd.exe"),
            vec!["/Q".to_owned(), "/K".to_owned()],
        )
    } else {
        (PathBuf::from("sh"), Vec::new())
    };
    for name in ["test-shell", "test-shell-alt"] {
        registry.insert(CustomAgentSpec {
            name: CustomAgentName::parse(name).expect("valid custom agent"),
            program: program.clone(),
            start_args: start_args.clone(),
            continue_args: None,
            sandbox_args: None,
            headless_args: None,
            extra_env: BTreeMap::new(),
        });
    }
    registry
}

fn init_sample_agame_repo(repo_dir: &Path) {
    create_sample_dirs(repo_dir);
    write_sample_project_files(repo_dir);
    write_sample_node_configs(repo_dir);
    write_sample_source_files(repo_dir);

    run_git(repo_dir, &["init", "-b", "main"]);
    run_git(repo_dir, &["config", "user.email", "test@mellos.local"]);
    run_git(repo_dir, &["config", "user.name", "Mellos Test"]);
    run_git(repo_dir, &["add", "--", "."]);
    run_git(repo_dir, &["commit", "-m", "chore: initial AGame fixture"]);
}

fn create_sample_dirs(repo_dir: &Path) {
    for rel in [
        ".mellos",
        "Source/.mellos",
        "Source/GameCore/.mellos",
        "Source/GameCore/Combat/Skills",
        "Source/Rendering/.mellos",
        "Source/Shared/.mellos",
        "Prototypes/.mellos",
        "ThirdParty/.mellos",
        "Source/LegacyScratch",
    ] {
        fs::create_dir_all(repo_dir.join(rel)).expect("create fixture dir");
    }
}

fn write_sample_project_files(repo_dir: &Path) {
    fs::write(
        repo_dir.join(".mellos/project.toml"),
        r#"schema_version = 1
name = "AGame"

[git]
default_mode = "single_worktree"
auto_push = false

[governance]
max_order_rounds = 2
soft_pause_on_red = true
max_recommended_depth = 3
default_participation = "lead"

[concurrency]
max_active_agents = 4
wake_policy = "lru_evict"
idle_sleep_minutes = 30

[build]
build_cmd = "echo BUILD_OK"
test_cmd = "echo TEST_OK"
singleflight = true

[voice]
enabled = true
announce_policy = "red_and_watched"
tts_provider = "winrt"
asr_provider = "none"
ptt_hotkey = "Alt+Space"
"#,
    )
    .expect("project.toml");

    fs::write(
        repo_dir.join(".mellos/STANDARDS.md"),
        "# AGame Global Standards\n- Zero demo placeholders or silent hacks.\n",
    )
    .expect("STANDARDS.md");
    fs::write(
        repo_dir.join(".mellos/waivers.toml"),
        "schema_version = 1\nwaivers = []\n",
    )
    .expect("waivers.toml");
}

fn write_sample_node_configs(repo_dir: &Path) {
    let nodes = [
        (
            ".mellos",
            "schema_version = 1\nid = \"root\"\ndisplay_name = \"AGame\"\nmode = \"unit\"\nagent = \"test-shell\"\n",
            "# Root Charter\nOwn global boundaries.\n",
        ),
        (
            "Source/.mellos",
            "schema_version = 1\nid = \"source\"\ndisplay_name = \"Source\"\nmode = \"unit\"\nagent = \"test-shell\"\n",
            "# Source Manager Charter\nCoordinate child modules.\n",
        ),
        (
            "Source/GameCore/.mellos",
            "schema_version = 1\nid = \"source/game-core\"\ndisplay_name = \"GameCore\"\nmode = \"unit\"\nagent = \"test-shell\"\nwatch_voice = true\nallowed_deps = [\"source/shared\"]\n",
            "# GameCore Charter\nOwn gameplay rules cleanly.\n",
        ),
        (
            "Source/Rendering/.mellos",
            "schema_version = 1\nid = \"source/rendering\"\ndisplay_name = \"Rendering\"\nmode = \"unit\"\nagent = \"test-shell\"\nallowed_deps = [\"source/shared\"]\n",
            "# Rendering Charter\nOwn GPU shaders.\n",
        ),
        (
            "Source/Shared/.mellos",
            "schema_version = 1\nid = \"source/shared\"\ndisplay_name = \"Shared\"\nmode = \"contract\"\nallowed_readers = [\"source/game-core\", \"source/rendering\"]\napprover = \"parent\"\n",
            "# Shared Contract Charter\nPublic interfaces.\n",
        ),
        (
            "Prototypes/.mellos",
            "schema_version = 1\nid = \"prototypes\"\ndisplay_name = \"Prototypes\"\nmode = \"sandbox\"\nagent = \"test-shell\"\n",
            "# Prototypes Sandbox\nExperimental scratchpad.\n",
        ),
        (
            "ThirdParty/.mellos",
            "schema_version = 1\nid = \"third-party\"\ndisplay_name = \"ThirdParty\"\nmode = \"frozen\"\n",
            "# ThirdParty Frozen\nRead-only vendor code.\n",
        ),
    ];
    for (dir, node_toml, charter) in nodes {
        write_node_files(&repo_dir.join(dir), node_toml, charter);
    }
}

fn write_sample_source_files(repo_dir: &Path) {
    let files = [
        ("CMakeLists.txt", "project(AGame)\n"),
        (
            "Source/GameCore/Combat/Hit.cpp",
            "int compute_hit(int base) { return base * 2; }\n",
        ),
        (
            "Source/Rendering/Shader.cpp",
            "int compile_shader() { return 0; }\n",
        ),
        ("Prototypes/Test.cpp", "int proto() { return 1; }\n"),
        (
            "Source/LegacyScratch/old.cpp",
            "int legacy() { return 0; }\n",
        ),
    ];
    for (rel, content) in files {
        fs::write(repo_dir.join(rel), content).expect("write fixture file");
    }
}

fn write_node_files(mellos_dir: &Path, node_toml: &str, charter_md: &str) {
    fs::write(mellos_dir.join("node.toml"), node_toml).expect("write node.toml");
    fs::write(mellos_dir.join("CHARTER.md"), charter_md).expect("write CHARTER.md");
}

fn run_git(cwd: &Path, args: &[&str]) {
    let out = Command::new("git")
        .current_dir(cwd)
        .args(args)
        .output()
        .expect("spawn git");
    assert!(
        out.status.success(),
        "git {args:?} failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
}

async fn boot_fixture() -> TestFixture {
    let root_dir = std::env::temp_dir().join(generate_prefixed_id("mellos_e2e"));
    let repo_dir = root_dir.join("AGame");
    let data_dir = root_dir.join("daemon_data");
    fs::create_dir_all(&repo_dir).expect("repo dir");
    fs::create_dir_all(&data_dir).expect("data dir");

    init_sample_agame_repo(&repo_dir);

    let daemon = start_daemon(DaemonOptions {
        data_dir: Some(data_dir.clone()),
        port: 0,
        fallback_ephemeral_port: true,
        write_discovery_file: true,
        enable_native_tts: false,
        custom_agents: Some(build_test_custom_agents()),
        mellos_bin: None,
    })
    .await
    .expect("start loopback mellosd");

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
            "repo_root": repo_dir.to_string_lossy().replace('\\', "/"),
            "initialize_if_missing": false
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

    fn issue_agent_token(&self, node_id: &str) -> String {
        self.daemon
            .as_ref()
            .expect("daemon running")
            .orchestrator()
            .auth()
            .agent_tokens()
            .issue(AgentPrincipal {
                workspace_id: WorkspaceId::parse(&self.workspace_id).expect("ws"),
                branch: NonEmptyText::parse("main").expect("branch"),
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
        .post(format!(
            "{}/api/v1/agent/tool/get_tree_topology",
            fx.base_url()
        ))
        .header(HEADER_MELLOS_KEY, &fx.daemon_key)
        .json(&json!({ "scope": "self" }))
        .send()
        .await
        .expect("boss on agent");
    assert_eq!(boss_on_agent.status(), StatusCode::FORBIDDEN);

    let spoofed_agent = fx
        .client
        .post(format!(
            "{}/api/v1/agent/tool/get_tree_topology",
            fx.base_url()
        ))
        .header("Authorization", "Bearer spoofed_invalid_token_123456")
        .json(&json!({ "scope": "self" }))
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

    // 1. Frozen node cannot be woken (422 INVALID_NODE_MODE).
    let frozen_wake = fx
        .client
        .post(format!(
            "{}/api/v1/workspaces/{}/nodes/third-party/wake",
            fx.base_url(),
            fx.workspace_id
        ))
        .header(HEADER_MELLOS_KEY, &fx.daemon_key)
        .json(&json!({}))
        .send()
        .await
        .expect("frozen wake");
    assert_eq!(frozen_wake.status(), StatusCode::UNPROCESSABLE_ENTITY);
    let fjson: Value = frozen_wake.json().await.expect("frozen json");
    assert_eq!(fjson["error"]["code"], "INVALID_NODE_MODE");

    // 2. POST /api/v1/open walks up Source/GameCore/Combat/Skills -> source/game-core.
    let nested_dir = fx.repo_dir.join("Source/GameCore/Combat/Skills");
    let open1: Value = fx
        .client
        .post(format!("{}/api/v1/open", fx.base_url()))
        .header(HEADER_MELLOS_KEY, &fx.daemon_key)
        .json(&json!({
            "abs_path": nested_dir.to_string_lossy(),
            "ui_mode": "popup"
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

    // 3. Second open reuses live PTY idempotently (no duplicate spawn).
    let open2: Value = fx
        .client
        .post(format!("{}/api/v1/open", fx.base_url()))
        .header(HEADER_MELLOS_KEY, &fx.daemon_key)
        .json(&json!({
            "abs_path": fx.repo_dir.join("Source/GameCore/Combat").to_string_lossy(),
            "ui_mode": "focus_main"
        }))
        .send()
        .await
        .expect("open2")
        .json()
        .await
        .expect("open2 json");
    assert_eq!(open2["outcome"], "attached_live");
    assert_eq!(open2["pty_id"], pty_id);

    // 4. Direct /ws/pty/:pty_id streaming (ReplayBegin -> ReplayEnd -> live binary I/O -> reconnect replay).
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

async fn verify_non_empty_dir_delete_gate(fx: &TestFixture, source_mgr_tok: &str) {
    let del_req = call_agent_tool(
        fx,
        source_mgr_tok,
        "request_delete_directory",
        json!({
            "target_rel_path": "Source/LegacyScratch",
            "reason": "Obsolete legacy folder"
        }),
    )
    .await;
    assert_eq!(del_req["result"]["status"], "pending_boss_approval");
    let approval_id = del_req["result"]["approval_id"]
        .as_str()
        .expect("approval id")
        .to_owned();
    assert!(fx.repo_dir.join("Source/LegacyScratch/old.cpp").exists());

    let approve_resp = fx
        .client
        .post(format!(
            "{}/api/v1/workspaces/{}/approvals/directory-deletes/{approval_id}/approve",
            fx.base_url(),
            fx.workspace_id
        ))
        .header(HEADER_MELLOS_KEY, &fx.daemon_key)
        .json(&json!({ "note": "Confirmed obsolete" }))
        .send()
        .await
        .expect("approve delete");
    assert_eq!(approve_resp.status(), StatusCode::OK);
    assert!(!fx.repo_dir.join("Source/LegacyScratch").exists());
}

#[tokio::test]
async fn cross_boundary_write_fails_the_scope_gate_and_non_empty_dir_delete_needs_boss() {
    let mut fx = boot_fixture().await;
    let source_mgr_tok = fx.issue_agent_token("source");

    fs::write(
        fx.repo_dir.join("Source/Rendering/Shader.cpp"),
        "// written from GameCore\n",
    )
    .expect("cross-boundary write");
    let gate: Value = fx
        .client
        .get(format!(
            "{}/api/v1/workspaces/{}/nodes/source%2Fgame-core/diff-gate",
            fx.base_url(),
            fx.workspace_id
        ))
        .header(HEADER_MELLOS_KEY, &fx.daemon_key)
        .send()
        .await
        .expect("diff gate")
        .json()
        .await
        .expect("diff gate json");
    assert_eq!(gate["scope_gate_passed"], false);
    assert!(
        gate["violations"]
            .as_array()
            .expect("violations")
            .iter()
            .any(|v| v
                .as_str()
                .is_some_and(|v| v.contains("Source/Rendering/Shader.cpp")))
    );

    verify_non_empty_dir_delete_gate(&fx, &source_mgr_tok).await;
    fx.shutdown_daemon().await;
}

async fn verify_conflict_ruling_and_causal_timeline(
    fx: &TestFixture,
    source_tok: &str,
    order_id: &str,
    thought_id: &str,
) {
    let rule_resp: Value = fx
        .client
        .post(format!(
            "{}/api/v1/workspaces/{}/thoughts/{thought_id}/rule-conflict",
            fx.base_url(),
            fx.workspace_id
        ))
        .header(HEADER_MELLOS_KEY, &fx.daemon_key)
        .json(&json!({
            "ruling": "Override parent order: extract generic ModifierTag.",
            "action": "override_parent",
            "work_order_id": order_id,
            "waiver_spec": null
        }))
        .send()
        .await
        .expect("rule conflict")
        .json()
        .await
        .expect("rule json");
    assert_eq!(rule_resp["updated_order"]["state"], "superseded_by_boss");
    let notified = rule_resp["notified_nodes"].as_array().expect("notified");
    assert!(notified.iter().any(|n| n == "source"));
    assert!(notified.iter().any(|n| n == "source/game-core"));

    let source_inbox = call_agent_tool(
        fx,
        source_tok,
        "list_inbox",
        json!({ "filter": "conflict_rulings" }),
    )
    .await;
    assert_eq!(
        source_inbox["result"]["conflict_rulings"]
            .as_array()
            .expect("rulings")
            .len(),
        1
    );

    let parent_dec = fs::read_to_string(fx.repo_dir.join("Source/.mellos/DECISIONS.md"))
        .expect("parent DECISIONS.md");
    assert!(parent_dec.contains("ModifierTag"));

    let timeline: Value = fx
        .client
        .get(format!(
            "{}/api/v1/workspaces/{}/timeline",
            fx.base_url(),
            fx.workspace_id
        ))
        .header(HEADER_MELLOS_KEY, &fx.daemon_key)
        .send()
        .await
        .expect("timeline")
        .json()
        .await
        .expect("timeline json");
    let entries = timeline["entries"].as_array().expect("entries");
    assert!(entries.iter().any(|e| e["kind"] == "thought_raised"));
    assert!(entries.iter().any(|e| e["kind"] == "conflict_ruled"));
}

#[tokio::test]
async fn upward_pulse_bubbling_conflict_ruling_auto_cc_and_causal_timeline() {
    let mut fx = boot_fixture().await;
    let source_tok = fx.issue_agent_token("source");

    let ticket = fx.fetch_ws_ticket().await;
    let (mut ev_ws, _) = connect_async(format!(
        "{}/ws/events?ticket={ticket}&workspace_id={}",
        fx.ws_base_url(),
        fx.workspace_id
    ))
    .await
    .expect("events ws");

    let order_res = call_agent_tool(
        &fx,
        &source_tok,
        "open_work_order",
        json!({
            "to_node": "source/game-core",
            "title": "Add special-case weapon slot branch",
            "intent": "Quickly special-case sword slot damage",
            "acceptance_criteria": ["Sword slot applies 1.5x multiplier"]
        }),
    )
    .await;
    let order_id = order_res["result"]["order_id"]
        .as_str()
        .expect("order id")
        .to_owned();
    // The order woke its recipient, which replaced any token the node held before.
    let game_tok = fx.issue_agent_token("source/game-core");

    let bad_reject = fx
        .client
        .post(format!(
            "{}/api/v1/agent/tool/respond_work_order",
            fx.base_url()
        ))
        .header("Authorization", format!("Bearer {game_tok}"))
        .json(&json!({
            "order_id": order_id,
            "action": "reject",
            "reason": "I dislike it",
            "violated_rule": "CHARTER §4",
            "alternative": "Use generic tag",
            "tradeoff": ""
        }))
        .send()
        .await
        .expect("bad reject");
    assert_eq!(bad_reject.status(), StatusCode::UNPROCESSABLE_ENTITY);
    let br_json: Value = bad_reject.json().await.expect("br json");
    assert_eq!(br_json["error"]["code"], "REJECTION_INCOMPLETE");

    let thought_res = call_agent_tool(
        &fx,
        &game_tok,
        "share_thought",
        json!({
            "level": "red",
            "category": "generality_erosion",
            "summary": "Parent order adds 3rd special case; recommend generic ModifierTag.",
            "evidence": ["Source/GameCore/Combat/Hit.cpp"],
            "related_order_id": order_id
        }),
    )
    .await;
    let thought_id = thought_res["result"]["thought_id"]
        .as_str()
        .expect("thought id")
        .to_owned();

    let pulse_evt = wait_for_ws_event_type(&mut ev_ws, "PulseChanged").await;
    let ancestors = pulse_evt["event"]["affected_ancestors"]
        .as_array()
        .expect("ancestors array");
    assert!(
        ancestors
            .iter()
            .any(|a| a["node_id"] == "source" && a["effective_pulse"] == "red")
    );
    assert!(
        ancestors
            .iter()
            .any(|a| a["node_id"] == "root" && a["effective_pulse"] == "red")
    );

    verify_red_bubbled_to_source(&fx).await;

    verify_conflict_ruling_and_causal_timeline(&fx, &source_tok, &order_id, &thought_id).await;
    let _ = ev_ws.close(None).await;
    fx.shutdown_daemon().await;
}

async fn verify_red_bubbled_to_source(fx: &TestFixture) {
    let tree: Value = fx
        .client
        .get(format!(
            "{}/api/v1/workspaces/{}/tree",
            fx.base_url(),
            fx.workspace_id
        ))
        .header(HEADER_MELLOS_KEY, &fx.daemon_key)
        .send()
        .await
        .expect("tree")
        .json()
        .await
        .expect("tree json");
    let source_node = tree["nodes"]
        .as_array()
        .expect("nodes")
        .iter()
        .find(|n| n["id"] == "source")
        .expect("source node");
    assert_eq!(source_node["own_pulse"], "green");
    assert_eq!(source_node["effective_pulse"], "red");
    assert_eq!(source_node["bubbled_red_count"], 1);
}

async fn verify_build_attribution(fx: &TestFixture) {
    let build_cmd = if cfg!(windows) {
        "echo Source/Rendering/Shader.cpp(42,10): error C2065: undeclared && exit /b 1"
    } else {
        "echo 'Source/Rendering/Shader.cpp(42,10): error C2065: undeclared' && exit 1"
    };
    let submit_resp: Value = fx
        .client
        .post(format!(
            "{}/api/v1/workspaces/{}/build-test",
            fx.base_url(),
            fx.workspace_id
        ))
        .header(HEADER_MELLOS_KEY, &fx.daemon_key)
        .json(&json!({
            "kind": "build",
            "requested_by_node": "source/game-core",
            "command_override": build_cmd
        }))
        .send()
        .await
        .expect("submit build")
        .json()
        .await
        .expect("submit json");
    let run_id = submit_resp["run_id"].as_str().expect("run_id").to_owned();

    let mut final_build = Value::Null;
    for _ in 0..40 {
        let status: Value = fx
            .client
            .get(format!(
                "{}/api/v1/workspaces/{}/build-test/{run_id}",
                fx.base_url(),
                fx.workspace_id
            ))
            .header(HEADER_MELLOS_KEY, &fx.daemon_key)
            .send()
            .await
            .expect("get build")
            .json()
            .await
            .expect("build json");
        if status["status"] == "passed" || status["status"] == "failed" {
            final_build = status;
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert_eq!(final_build["status"], "failed");
    assert_eq!(final_build["cross_node_error_count"], 1);
    assert_eq!(
        final_build["diagnostics"][0]["owner_node_id"],
        "source/rendering"
    );
    assert_eq!(
        final_build["diagnostics"][0]["attribution"],
        "cross_node_breakage"
    );
}

async fn verify_waiver_and_screenshot(fx: &TestFixture, game_tok: &str) {
    let wvr_req = call_agent_tool(
        fx,
        game_tok,
        "request_waiver",
        json!({
            "rule": "Temporary shared header bridge",
            "reason": "Needed during interface migration",
            "expires_at": "2030-01-01T00:00:00Z",
            "scope_files": ["Source/Rendering/Shader.cpp"]
        }),
    )
    .await;
    assert_eq!(wvr_req["result"]["status"], "pending_boss");
    let wid = wvr_req["result"]["waiver_id"]
        .as_str()
        .expect("wid")
        .to_owned();

    let approve_wvr = fx
        .client
        .post(format!(
            "{}/api/v1/workspaces/{}/waivers/{wid}/approve",
            fx.base_url(),
            fx.workspace_id
        ))
        .header(HEADER_MELLOS_KEY, &fx.daemon_key)
        .json(&json!({ "note": "Approved temporary bridge" }))
        .send()
        .await
        .expect("approve waiver");
    assert_eq!(approve_wvr.status(), StatusCode::OK);

    let png_stub = base64::engine::general_purpose::STANDARD.encode(b"\x89PNG\r\n\x1a\nMELLOS");
    let shot_resp = fx
        .client
        .post(format!(
            "{}/api/v1/workspaces/{}/nodes/source%2Fgame-core/screenshot",
            fx.base_url(),
            fx.workspace_id
        ))
        .header(HEADER_MELLOS_KEY, &fx.daemon_key)
        .json(&json!({
            "mime_type": "image/png",
            "data_base64": png_stub,
            "filename_hint": "clip.png"
        }))
        .send()
        .await
        .expect("screenshot");
    assert_eq!(shot_resp.status(), StatusCode::CREATED);
    let shot_json: Value = shot_resp.json().await.expect("shot json");
    assert!(Path::new(shot_json["file_path"].as_str().expect("file path")).exists());
}

async fn verify_sqlite_wal_reboot_recovery(fx: &mut TestFixture, game_tok: &str) {
    let _ = call_agent_tool(
        fx,
        game_tok,
        "share_thought",
        json!({
            "level": "red",
            "category": "boundary_leak",
            "summary": "Unresolved red alert surviving daemon reboot.",
            "evidence": ["Source/GameCore/Combat/Hit.cpp"]
        }),
    )
    .await;

    let wake_resp = fx
        .client
        .post(format!(
            "{}/api/v1/workspaces/{}/nodes/source%2Fgame-core/wake",
            fx.base_url(),
            fx.workspace_id
        ))
        .header(HEADER_MELLOS_KEY, &fx.daemon_key)
        .json(&json!({}))
        .send()
        .await
        .expect("wake before reboot");
    assert_eq!(wake_resp.status(), StatusCode::OK);

    // Waking spawns a fresh session and rotates MELLOS_TOKEN, revoking the old token.
    let revoked = fx
        .client
        .post(format!("{}/api/v1/agent/tool/list_inbox", fx.base_url()))
        .header("Authorization", format!("Bearer {game_tok}"))
        .json(&json!({}))
        .send()
        .await
        .expect("stale token probe");
    assert_eq!(revoked.status(), StatusCode::UNAUTHORIZED);

    let _ = fx
        .client
        .post(format!(
            "{}/api/v1/workspaces/{}/emergency-brake",
            fx.base_url(),
            fx.workspace_id
        ))
        .header(HEADER_MELLOS_KEY, &fx.daemon_key)
        .json(&json!({ "active": true, "reason": "Survive reboot", "scope": "workspace" }))
        .send()
        .await
        .expect("brake before reboot");

    let ws_id = fx.workspace_id.clone();
    let data_dir = fx.data_dir.clone();
    let key = fx.daemon_key.clone();
    fx.shutdown_daemon().await;

    let rebooted = start_daemon(DaemonOptions {
        data_dir: Some(data_dir),
        port: 0,
        fallback_ephemeral_port: true,
        write_discovery_file: true,
        enable_native_tts: false,
        custom_agents: Some(build_test_custom_agents()),
        mellos_bin: None,
    })
    .await
    .expect("rebooted mellosd");

    let tree_after: Value = fx
        .client
        .get(format!(
            "{}/api/v1/workspaces/{ws_id}/tree",
            rebooted.base_url()
        ))
        .header(HEADER_MELLOS_KEY, &key)
        .send()
        .await
        .expect("tree after reboot")
        .json()
        .await
        .expect("tree json after reboot");

    assert_eq!(tree_after["workspace"]["emergency_brake_active"], true);
    let nodes_after = tree_after["nodes"].as_array().expect("nodes after");
    let gc_after = nodes_after
        .iter()
        .find(|n| n["id"] == "source/game-core")
        .expect("gc node");
    assert_eq!(gc_after["own_pulse"], "red");
    assert_eq!(gc_after["runtime_state"], "Dormant");
    assert_eq!(gc_after["gate_state"]["kind"], "emergency_brake");
    // The last launch survives the reboot, so the next wake continues the node's conversation.
    assert!(
        gc_after["session_id"]
            .as_str()
            .is_some_and(|id| id.starts_with("launch"))
    );

    let root_after = nodes_after
        .iter()
        .find(|n| n["id"] == "root")
        .expect("root");
    assert_eq!(root_after["effective_pulse"], "red");
    assert_eq!(root_after["bubbled_red_count"], 1);
    rebooted.shutdown().await;
}

#[tokio::test]
async fn build_attribution_waivers_screenshots_and_sqlite_wal_reboot_recovery() {
    let mut fx = boot_fixture().await;
    let game_tok = fx.issue_agent_token("source/game-core");
    verify_build_attribution(&fx).await;
    verify_waiver_and_screenshot(&fx, &game_tok).await;
    verify_sqlite_wal_reboot_recovery(&mut fx, &game_tok).await;
}

#[test]
fn workstation_dogfooding_topology_loads_cleanly() {
    let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let repo_root_path = manifest_dir
        .parent()
        .and_then(Path::parent)
        .expect("workspace root");
    let repo_root = RepoRoot::parse(&repo_root_path.display().to_string()).expect("repo root");
    let loaded = load_workspace_from_disk(&repo_root).expect("load real workstation .mellos/");
    assert_eq!(loaded.topology.root_id().as_str(), "root");
    assert_eq!(loaded.topology.nodes().count(), 14);
}

async fn open_second_workspace_in_daemon(fx: &TestFixture) -> String {
    let second_repo = fx.root_dir.join("agame_repo_b");
    init_sample_agame_repo(&second_repo);
    let resp: Value = fx
        .client
        .post(format!("{}/api/v1/workspaces/open", fx.base_url()))
        .header(HEADER_MELLOS_KEY, &fx.daemon_key)
        .json(
            &json!({ "repo_root": second_repo.to_string_lossy(), "initialize_if_missing": false }),
        )
        .send()
        .await
        .expect("open ws b")
        .json()
        .await
        .expect("ws b json");
    resp["workspace"]["id"]
        .as_str()
        .expect("ws b id")
        .to_owned()
}

#[tokio::test]
async fn audit_build_wait_workspace_isolation_and_switch_agent_tree_refresh() {
    let mut fx = boot_fixture().await;
    let game_tok = fx.issue_agent_token("source/game-core");
    let ws_b = open_second_workspace_in_daemon(&fx).await;

    // 1. run_build_test(wait=true) completes deterministically without lost-wakeup hangs.
    let build_res = timeout(
        Duration::from_secs(10),
        call_agent_tool(
            &fx,
            &game_tok,
            "run_build_test",
            json!({ "kind": "build", "wait": true }),
        ),
    )
    .await
    .expect("wait_for_run must not hang");
    assert_eq!(build_res["result"]["status"], "passed");
    let run_id = build_res["result"]["run_id"]
        .as_str()
        .expect("run_id")
        .to_owned();

    // 2. Cross-workspace GET /build-test/{run_id} must return 404.
    let cross_build = fx
        .client
        .get(format!(
            "{}/api/v1/workspaces/{ws_b}/build-test/{run_id}",
            fx.base_url()
        ))
        .header(HEADER_MELLOS_KEY, &fx.daemon_key)
        .send()
        .await
        .expect("cross build");
    assert_eq!(cross_build.status(), StatusCode::NOT_FOUND);

    // 3. switch-agent updates GET /tree `agent` immediately (both transient and persisted).
    let sw_transient = fx
        .client
        .post(format!(
            "{}/api/v1/workspaces/{}/nodes/source%2Fgame-core/switch-agent",
            fx.base_url(),
            fx.workspace_id
        ))
        .header(HEADER_MELLOS_KEY, &fx.daemon_key)
        .json(&json!({ "target_agent": "test-shell-alt", "persist_to_node_toml": false }))
        .send()
        .await
        .expect("switch transient");
    assert_eq!(sw_transient.status(), StatusCode::OK);

    let tree_transient: Value = fx
        .client
        .get(format!(
            "{}/api/v1/workspaces/{}/tree",
            fx.base_url(),
            fx.workspace_id
        ))
        .header(HEADER_MELLOS_KEY, &fx.daemon_key)
        .send()
        .await
        .expect("tree")
        .json()
        .await
        .expect("tree json");
    let gc_node = tree_transient["nodes"]
        .as_array()
        .expect("nodes")
        .iter()
        .find(|n| n["id"] == "source/game-core")
        .expect("gc");
    assert_eq!(gc_node["agent"], "test-shell-alt");

    // Persist switch back to test-shell -> node.toml & topology reload cleanly.
    let sw_persist = fx
        .client
        .post(format!(
            "{}/api/v1/workspaces/{}/nodes/source%2Fgame-core/switch-agent",
            fx.base_url(),
            fx.workspace_id
        ))
        .header(HEADER_MELLOS_KEY, &fx.daemon_key)
        .json(&json!({ "target_agent": "test-shell", "persist_to_node_toml": true }))
        .send()
        .await
        .expect("switch persist");
    assert_eq!(sw_persist.status(), StatusCode::OK);
    let node_toml = fs::read_to_string(fx.repo_dir.join("Source/GameCore/.mellos/node.toml"))
        .expect("read node.toml");
    assert!(node_toml.contains("agent = \"test-shell\""));

    fx.shutdown_daemon().await;
}

async fn verify_cross_workspace_governance_isolation(
    fx: &TestFixture,
    ws_b: &str,
    approval_id: &str,
    waiver_id: &str,
    thought_id: &str,
    order_id: &str,
) {
    let probes = [
        (
            format!(
                "{}/api/v1/workspaces/{ws_b}/approvals/directory-deletes/{approval_id}/approve",
                fx.base_url()
            ),
            json!({ "note": "cross-ws" }),
        ),
        (
            format!(
                "{}/api/v1/workspaces/{ws_b}/waivers/{waiver_id}/approve",
                fx.base_url()
            ),
            json!({ "note": "cross-ws" }),
        ),
        (
            format!(
                "{}/api/v1/workspaces/{ws_b}/thoughts/{thought_id}/reply",
                fx.base_url()
            ),
            json!({ "message": "cross-ws" }),
        ),
        (
            format!(
                "{}/api/v1/workspaces/{ws_b}/orders/{order_id}/respond",
                fx.base_url()
            ),
            json!({ "action": "accept" }),
        ),
    ];
    for (url, body) in probes {
        let resp = fx
            .client
            .post(&url)
            .header(HEADER_MELLOS_KEY, &fx.daemon_key)
            .json(&body)
            .send()
            .await
            .expect("cross-ws probe");
        assert_eq!(
            resp.status(),
            StatusCode::NOT_FOUND,
            "cross-ws mutation must 404 for {url}"
        );
    }
}

async fn verify_sandbox_gate_separation_and_metrics_ownership(
    fx: &TestFixture,
    game_tok: &str,
    order_id: &str,
) {
    // Write a Sandbox include into GameCore's own file (allowed write path, forbidden Sandbox reference).
    fs::write(
        fx.repo_dir.join("Source/GameCore/Combat/Hit.cpp"),
        "#include \"../../../Prototypes/Test.cpp\"\nint compute_hit(int base) { return base * 2; }\n",
    )
    .expect("write sandbox include");

    let comp = call_agent_tool(
        fx,
        game_tok,
        "complete_work_order",
        json!({ "order_id": order_id, "summary": "Done", "verification_notes": "Checked" }),
    )
    .await;
    assert_eq!(comp["result"]["scope_gate_passed"], false);
    assert_eq!(
        comp["result"]["violations"]
            .as_array()
            .expect("viols")
            .len(),
        0
    );
    assert_eq!(
        comp["result"]["sandbox_violations"]
            .as_array()
            .expect("sb viols")
            .len(),
        1
    );

    // Metrics must attribute the sandbox violation strictly to source/game-core (NOT source or root).
    let metrics: Value = fx
        .client
        .get(format!(
            "{}/api/v1/workspaces/{}/metrics",
            fx.base_url(),
            fx.workspace_id
        ))
        .header(HEADER_MELLOS_KEY, &fx.daemon_key)
        .send()
        .await
        .expect("metrics")
        .json()
        .await
        .expect("metrics json");
    let nodes = metrics["nodes"].as_array().expect("metrics nodes");
    let gc = nodes
        .iter()
        .find(|n| n["node_id"] == "source/game-core")
        .expect("gc metrics");
    let src = nodes
        .iter()
        .find(|n| n["node_id"] == "source")
        .expect("source metrics");
    assert_eq!(
        gc["sandbox_reference_violations"]
            .as_array()
            .expect("gc sb")
            .len(),
        1
    );
    assert_eq!(
        src["sandbox_reference_violations"]
            .as_array()
            .expect("src sb")
            .len(),
        0
    );
}

#[tokio::test]
async fn audit_governance_isolation_approvals_filter_sandbox_separation_and_ptt() {
    let mut fx = boot_fixture().await;
    let game_tok = fx.issue_agent_token("source/game-core");
    let source_tok = fx.issue_agent_token("source");
    let ws_b = open_second_workspace_in_daemon(&fx).await;

    // Create delete approval, waiver, order, and red conflict thought in ws_a.
    let del_req = call_agent_tool(
        &fx,
        &source_tok,
        "request_delete_directory",
        json!({ "target_rel_path": "Source/LegacyScratch", "reason": "Legacy" }),
    )
    .await;
    let approval_id = del_req["result"]["approval_id"]
        .as_str()
        .expect("aid")
        .to_owned();

    let wvr_req = call_agent_tool(
        &fx, &game_tok, "request_waiver",
        json!({ "rule": "Bridge", "reason": "Temp", "expires_at": "2030-01-01T00:00:00Z", "scope_files": ["Source/Rendering/Shader.cpp"] }),
    ).await;
    let waiver_id = wvr_req["result"]["waiver_id"]
        .as_str()
        .expect("wid")
        .to_owned();

    let ord_req = call_agent_tool(
        &fx, &source_tok, "open_work_order",
        json!({ "to_node": "source/game-core", "title": "Combat update", "intent": "Update hit", "acceptance_criteria": ["Compiles"] }),
    ).await;
    let order_id = ord_req["result"]["order_id"]
        .as_str()
        .expect("oid")
        .to_owned();
    // The order woke its recipient, which replaced the token the node held before.
    let game_tok = fx.issue_agent_token("source/game-core");
    let _ = call_agent_tool(
        &fx,
        &game_tok,
        "respond_work_order",
        json!({ "order_id": order_id, "action": "accept", "reason": "Accepted" }),
    )
    .await;

    // Verify sandbox violation separation & metrics strict ownership before Soft-Pause.
    verify_sandbox_gate_separation_and_metrics_ownership(&fx, &game_tok, &order_id).await;

    // Red conflict thought pauses its author.
    let tht_req = call_agent_tool(
        &fx, &game_tok, "share_thought",
        json!({ "level": "red", "category": "design_tradeoff", "summary": "Order conflicts with module contract.", "evidence": ["Source/GameCore/Combat/Hit.cpp"], "related_order_id": order_id }),
    ).await;
    let thought_id = tht_req["result"]["thought_id"]
        .as_str()
        .expect("tid")
        .to_owned();

    // Cross-workspace isolation checks must ALL 404.
    verify_cross_workspace_governance_isolation(
        &fx,
        &ws_b,
        &approval_id,
        &waiver_id,
        &thought_id,
        &order_id,
    )
    .await;

    // PTT with no focused node routes to latest_red_node (`source/game-core`) and logs timeline.
    let ptt: Value = fx
        .client
        .post(format!(
            "{}/api/v1/workspaces/{}/voice/ptt-transcript",
            fx.base_url(),
            fx.workspace_id
        ))
        .header(HEADER_MELLOS_KEY, &fx.daemon_key)
        .json(&json!({ "transcript": "Hold off on that change", "confirm_immediately": true }))
        .send()
        .await
        .expect("ptt")
        .json()
        .await
        .expect("ptt json");
    assert_eq!(ptt["routed_node_ids"][0], "source/game-core");

    // The thought paused its author, so the author cannot resolve it: someone above rules.
    let self_res = fx
        .client
        .post(format!(
            "{}/api/v1/agent/tool/resolve_thought",
            fx.base_url()
        ))
        .header("Authorization", format!("Bearer {game_tok}"))
        .json(&json!({ "thought_id": thought_id, "resolution": "Trying to self-unpause" }))
        .send()
        .await
        .expect("call tool");
    assert_eq!(self_res.status(), StatusCode::FORBIDDEN);

    // While paused it cannot hand work to another unit either.
    let paused_order = fx
        .client
        .post(format!(
            "{}/api/v1/agent/tool/complete_work_order",
            fx.base_url()
        ))
        .header("Authorization", format!("Bearer {game_tok}"))
        .json(&json!({ "order_id": order_id, "summary": "done while paused" }))
        .send()
        .await
        .expect("call tool");
    assert_eq!(paused_order.status(), StatusCode::CONFLICT);

    verify_approved_delete_is_listed(&fx, &approval_id).await;

    fx.shutdown_daemon().await;
}

async fn verify_approved_delete_is_listed(fx: &TestFixture, approval_id: &str) {
    // Approve delete in ws_a -> `?status=approved` lists it cleanly.
    let _ = fx
        .client
        .post(format!(
            "{}/api/v1/workspaces/{}/approvals/directory-deletes/{approval_id}/approve",
            fx.base_url(),
            fx.workspace_id
        ))
        .header(HEADER_MELLOS_KEY, &fx.daemon_key)
        .json(&json!({ "note": "Approved" }))
        .send()
        .await
        .expect("approve");
    let approved_list: Value = fx
        .client
        .get(format!(
            "{}/api/v1/workspaces/{}/approvals/directory-deletes?status=approved",
            fx.base_url(),
            fx.workspace_id
        ))
        .header(HEADER_MELLOS_KEY, &fx.daemon_key)
        .send()
        .await
        .expect("list approved")
        .json()
        .await
        .expect("approved json");
    assert_eq!(approved_list["approvals"].as_array().expect("arr").len(), 1);
    assert_eq!(approved_list["approvals"][0]["status"], "approved");
}

async fn verify_preexisting_baseline_and_tamper(fx: &TestFixture) {
    let pre_existing_cmake = "project(AGame)\n# BOSS pre-existing edit\n";
    fs::write(fx.repo_dir.join("CMakeLists.txt"), pre_existing_cmake).expect("boss dirty edit");

    let wake_gc = fx
        .client
        .post(format!(
            "{}/api/v1/workspaces/{}/nodes/source%2Fgame-core/wake",
            fx.base_url(),
            fx.workspace_id
        ))
        .header(HEADER_MELLOS_KEY, &fx.daemon_key)
        .json(&json!({}))
        .send()
        .await
        .expect("wake gc");
    assert_eq!(wake_gc.status(), StatusCode::OK);

    fs::write(
        fx.repo_dir.join("Source/GameCore/Combat/Hit.cpp"),
        "int compute_hit(int base) { return base * 3; }\n",
    )
    .expect("gc edit");
    let gate_ok = fetch_diff_gate(fx, "source%2Fgame-core").await;
    assert_eq!(gate_ok["scope_gate_passed"], true);
    assert_eq!(gate_ok["violations"].as_array().expect("v").len(), 0);

    // If GameCore tampers with the pre-existing external file, its digest changes -> BLOCKED.
    fs::write(
        fx.repo_dir.join("CMakeLists.txt"),
        "project(AGame)\n# Agent tampered\n",
    )
    .expect("tamper cmake");
    let gate_tampered = fetch_diff_gate(fx, "source%2Fgame-core").await;
    assert_eq!(gate_tampered["scope_gate_passed"], false);
    assert!(
        gate_tampered["violations"]
            .as_array()
            .expect("v")
            .iter()
            .any(|v| v == "CMakeLists.txt")
    );
    fs::write(fx.repo_dir.join("CMakeLists.txt"), pre_existing_cmake).expect("restore cmake");
}

async fn verify_sibling_edit_blocks_gate_and_selective_commit(fx: &TestFixture) {
    let wake_ren = fx
        .client
        .post(format!(
            "{}/api/v1/workspaces/{}/nodes/source%2Frendering/wake",
            fx.base_url(),
            fx.workspace_id
        ))
        .header(HEADER_MELLOS_KEY, &fx.daemon_key)
        .json(&json!({}))
        .send()
        .await
        .expect("wake rendering");
    assert_eq!(wake_ren.status(), StatusCode::OK);

    fs::write(
        fx.repo_dir.join("Source/Rendering/Shader.cpp"),
        "int compile_shader() { return 42; }\n",
    )
    .expect("rendering edit");

    // A shared worktree cannot tell which agent wrote a file, so an uncommitted edit in a
    // running sibling's scope blocks this node's gate rather than passing unjudged.
    let gate_sibling = fetch_diff_gate(fx, "source%2Fgame-core").await;
    assert_eq!(gate_sibling["scope_gate_passed"], false);
    assert!(
        gate_sibling["violations"]
            .as_array()
            .expect("violations")
            .iter()
            .any(|p| p == "Source/Rendering/Shader.cpp")
    );
    let restored = Command::new("git")
        .current_dir(&fx.repo_dir)
        .args(["checkout", "--", "Source/Rendering/Shader.cpp"])
        .status()
        .expect("git checkout");
    assert!(restored.success());

    let source_tok = fx.issue_agent_token("source");
    let game_tok = fx.issue_agent_token("source/game-core");
    let ord = call_agent_tool(
        fx,
        &source_tok,
        "open_work_order",
        json!({
            "to_node": "source/game-core",
            "title": "Update hit multiplier",
            "intent": "Bump multiplier to 3x",
            "acceptance_criteria": ["Hit.cpp updated cleanly"]
        }),
    )
    .await;
    let oid = ord["result"]["order_id"].as_str().expect("oid").to_owned();
    let _ = call_agent_tool(
        fx,
        &game_tok,
        "respond_work_order",
        json!({ "order_id": oid, "action": "accept", "reason": "Accepted" }),
    )
    .await;
    let comp_resp = fx
        .client
        .post(format!(
            "{}/api/v1/workspaces/{}/orders/{oid}/complete",
            fx.base_url(),
            fx.workspace_id
        ))
        .header(HEADER_MELLOS_KEY, &fx.daemon_key)
        .json(&json!({
            "summary": "Updated Hit.cpp",
            "verification_notes": "Checked",
            "create_commit": true,
            "commit_message": "game-core: update hit multiplier"
        }))
        .send()
        .await
        .expect("complete order");
    assert_eq!(comp_resp.status(), StatusCode::OK);
    let comp: Value = comp_resp.json().await.expect("complete json");
    assert_eq!(comp["scope_gate_passed"], true);
    let commit_hash = comp["commit_hash"].as_str().expect("commit hash");
    let committed_files = String::from_utf8_lossy(
        &Command::new("git")
            .current_dir(&fx.repo_dir)
            .args(["show", "--name-only", "--pretty=format:", commit_hash])
            .output()
            .expect("git show")
            .stdout,
    )
    .into_owned();
    assert!(committed_files.contains("Source/GameCore/Combat/Hit.cpp"));
    assert!(!committed_files.contains("Source/Rendering/Shader.cpp"));
    assert!(!committed_files.contains("CMakeLists.txt"));
}

async fn fetch_diff_gate(fx: &TestFixture, encoded_node: &str) -> Value {
    fx.client
        .get(format!(
            "{}/api/v1/workspaces/{}/nodes/{encoded_node}/diff-gate",
            fx.base_url(),
            fx.workspace_id
        ))
        .header(HEADER_MELLOS_KEY, &fx.daemon_key)
        .send()
        .await
        .expect("diff-gate")
        .json()
        .await
        .expect("diff-gate json")
}

#[tokio::test]
async fn route_a_single_worktree_baseline_sibling_edits_and_boss_wake_flow() {
    let mut fx = boot_fixture().await;

    verify_preexisting_baseline_and_tamper(&fx).await;
    verify_sibling_edit_blocks_gate_and_selective_commit(&fx).await;

    // Sending a BOSS message to a dormant node (`prototypes`) with `clicked_path` wakes it
    // cleanly without injecting a duplicate opening message.
    let boss_msg = fx
        .client
        .post(format!(
            "{}/api/v1/workspaces/{}/nodes/prototypes/boss-message",
            fx.base_url(),
            fx.workspace_id
        ))
        .header(HEADER_MELLOS_KEY, &fx.daemon_key)
        .json(&json!({
            "message": "Try quick shader experiment",
            "trigger": "right_click_open",
            "clicked_path": "Prototypes",
            "cc_parent": false
        }))
        .send()
        .await
        .expect("boss msg");
    assert_eq!(boss_msg.status(), StatusCode::OK);
    let boss_json: Value = boss_msg.json().await.expect("boss json");
    assert_eq!(boss_json["delivered"], true);
    assert!(boss_json["pty_id"].as_str().is_some());

    fx.shutdown_daemon().await;
}

async fn setup_sparse_worktree_fixture() -> TestFixture {
    let fx = boot_fixture().await;
    // Add a large-repo style asset directory (`Content/`) and switch project to `per_node_worktree`.
    fs::create_dir_all(fx.repo_dir.join("Content/Maps")).expect("content dir");
    fs::write(
        fx.repo_dir.join("Content/Maps/Level01.uasset"),
        "HEAVY_BINARY_ASSET_PAYLOAD",
    )
    .expect("asset file");
    fs::write(
        fx.repo_dir.join("Source/Shared/Types.h"),
        "struct HitResult { int value; };\n",
    )
    .expect("shared header");
    let proj_path = fx.repo_dir.join(".mellos/project.toml");
    let proj = fs::read_to_string(&proj_path).expect("read project.toml");
    let updated = proj.replace(
        "default_mode = \"single_worktree\"",
        "default_mode = \"per_node_worktree\"\nsparse_worktree = true",
    );
    fs::write(&proj_path, updated).expect("write project.toml");
    run_git(&fx.repo_dir, &["add", "--", "."]);
    run_git(
        &fx.repo_dir,
        &[
            "commit",
            "-m",
            "chore: enable sparse per_node_worktree and UE Content",
        ],
    );

    let reload = fx
        .client
        .post(format!(
            "{}/api/v1/workspaces/{}/reload",
            fx.base_url(),
            fx.workspace_id
        ))
        .header(HEADER_MELLOS_KEY, &fx.daemon_key)
        .json(&json!({}))
        .send()
        .await
        .expect("reload");
    assert_eq!(reload.status(), StatusCode::OK);
    fx
}

async fn complete_order_with_commit(
    fx: &TestFixture,
    source_tok: &str,
    node_id: &str,
    title: &str,
) -> Value {
    let ord = call_agent_tool(
        fx,
        source_tok,
        "open_work_order",
        json!({
            "to_node": node_id,
            "title": title,
            "intent": title,
            "acceptance_criteria": ["Passes Scope Gate"]
        }),
    )
    .await;
    let oid = ord["result"]["order_id"].as_str().expect("oid").to_owned();
    let node_tok = fx.issue_agent_token(node_id);
    let _ = call_agent_tool(
        fx,
        &node_tok,
        "respond_work_order",
        json!({ "order_id": oid, "action": "accept", "reason": "Accepted" }),
    )
    .await;
    let resp = fx
        .client
        .post(format!(
            "{}/api/v1/workspaces/{}/orders/{oid}/complete",
            fx.base_url(),
            fx.workspace_id
        ))
        .header(HEADER_MELLOS_KEY, &fx.daemon_key)
        .json(&json!({
            "summary": title,
            "verification_notes": "Verified",
            "create_commit": true,
            "commit_message": title
        }))
        .send()
        .await
        .expect("complete order");
    assert_eq!(resp.status(), StatusCode::OK);
    resp.json().await.expect("complete json")
}

async fn post_merge_worktree(fx: &TestFixture, encoded_node: &str) -> Value {
    let resp = fx
        .client
        .post(format!(
            "{}/api/v1/workspaces/{}/nodes/{encoded_node}/merge-worktree",
            fx.base_url(),
            fx.workspace_id
        ))
        .header(HEADER_MELLOS_KEY, &fx.daemon_key)
        .json(&json!({}))
        .send()
        .await
        .expect("merge worktree");
    assert_eq!(resp.status(), StatusCode::OK);
    resp.json().await.expect("merge json")
}

async fn verify_conflict_abort_and_red_thought(fx: &TestFixture, gc_wt: &Path) {
    // Advance main and game-core worktree with conflicting edits to Hit.cpp.
    fs::write(
        fx.repo_dir.join("Source/GameCore/Combat/Hit.cpp"),
        "int compute_hit(int base) { return base * 100; }\n",
    )
    .expect("main edit");
    run_git(
        &fx.repo_dir,
        &["add", "--", "Source/GameCore/Combat/Hit.cpp"],
    );
    run_git(&fx.repo_dir, &["commit", "-m", "main: boss hit formula"]);

    fs::write(
        gc_wt.join("Source/GameCore/Combat/Hit.cpp"),
        "int compute_hit(int base) { return base * 999; }\n",
    )
    .expect("wt conflict edit");
    run_git(gc_wt, &["add", "--", "Source/GameCore/Combat/Hit.cpp"]);
    run_git(gc_wt, &["commit", "-m", "gc: conflicting hit formula"]);

    let conflict = post_merge_worktree(fx, "source%2Fgame-core").await;
    assert_eq!(conflict["status"], "conflict");
    assert!(conflict["conflict_thought_id"].as_str().is_some());
    assert!(
        conflict["conflict_paths"]
            .as_array()
            .expect("conflict_paths")
            .iter()
            .any(|p| p == "Source/GameCore/Combat/Hit.cpp")
    );
    // Main repo must remain completely clean (cherry-pick cleanly aborted) with BOSS's version intact.
    let main_hit =
        fs::read_to_string(fx.repo_dir.join("Source/GameCore/Combat/Hit.cpp")).expect("read");
    assert!(main_hit.contains("base * 100"));
    assert!(!fx.repo_dir.join(".git/CHERRY_PICK_HEAD").exists());
}

async fn verify_terminal_ready_handshake(fx: &TestFixture) {
    let tree: Value = fx
        .client
        .get(format!(
            "{}/api/v1/workspaces/{}/tree",
            fx.base_url(),
            fx.workspace_id
        ))
        .header(HEADER_MELLOS_KEY, &fx.daemon_key)
        .send()
        .await
        .expect("tree")
        .json()
        .await
        .expect("tree json");
    let gc_node = tree["nodes"]
        .as_array()
        .expect("nodes")
        .iter()
        .find(|n| n["id"] == "source/game-core")
        .expect("gc node");
    assert_eq!(gc_node["awaiting_boss_key"], true);
    assert!(gc_node["queued_terminal_messages"].as_u64().unwrap_or(0) >= 1);

    let confirm: Value = fx
        .client
        .post(format!(
            "{}/api/v1/workspaces/{}/nodes/source%2Fgame-core/confirm-terminal-ready",
            fx.base_url(),
            fx.workspace_id
        ))
        .header(HEADER_MELLOS_KEY, &fx.daemon_key)
        .json(&json!({}))
        .send()
        .await
        .expect("confirm ready")
        .json()
        .await
        .expect("confirm json");
    assert_eq!(confirm["confirmed"], true);
    assert_eq!(confirm["awaiting_boss_key"], false);
}

#[tokio::test]
async fn per_node_sparse_worktree_parallel_merge_back_dirty_block_and_conflict_alert() {
    let mut fx = setup_sparse_worktree_fixture().await;

    for encoded in ["source%2Fgame-core", "source%2Frendering"] {
        let resp = fx
            .client
            .post(format!(
                "{}/api/v1/workspaces/{}/nodes/{encoded}/wake",
                fx.base_url(),
                fx.workspace_id
            ))
            .header(HEADER_MELLOS_KEY, &fx.daemon_key)
            .json(&json!({}))
            .send()
            .await
            .expect("wake");
        assert_eq!(resp.status(), StatusCode::OK);
    }

    verify_terminal_ready_handshake(&fx).await;

    let ws_id = WorkspaceId::parse(&fx.workspace_id).expect("ws_id");
    let branch = NonEmptyText::parse("main").expect("branch");
    let wt_root = fx.data_dir.join("worktrees");
    let gc_wt = mellos_daemon::git_ops::node_worktree_path(
        &wt_root,
        &ws_id,
        &branch,
        &NodeId::parse("source/game-core").unwrap(),
    );
    let ren_wt = mellos_daemon::git_ops::node_worktree_path(
        &wt_root,
        &ws_id,
        &branch,
        &NodeId::parse("source/rendering").unwrap(),
    );
    assert!(gc_wt.join("Source/GameCore/Combat/Hit.cpp").exists());
    assert!(gc_wt.join("Source/Shared/Types.h").exists());
    assert!(gc_wt.join("CMakeLists.txt").exists());
    assert!(!gc_wt.join("Content/Maps/Level01.uasset").exists());
    assert!(!gc_wt.join("Source/Rendering/Shader.cpp").exists());
    assert!(ren_wt.join("Source/Rendering/Shader.cpp").exists());
    assert!(!ren_wt.join("Content/Maps/Level01.uasset").exists());
    assert!(!ren_wt.join("Source/GameCore/Combat/Hit.cpp").exists());

    fs::write(
        gc_wt.join("Source/GameCore/Combat/Hit.cpp"),
        "int compute_hit(int base) { return base * 5; }\n",
    )
    .expect("gc wt edit");
    fs::write(
        ren_wt.join("Source/Rendering/Shader.cpp"),
        "int compile_shader() { return 99; }\n",
    )
    .expect("ren wt edit");

    let source_tok = fx.issue_agent_token("source");
    let gc_comp =
        complete_order_with_commit(&fx, &source_tok, "source/game-core", "gc: 5x hit").await;
    let ren_comp =
        complete_order_with_commit(&fx, &source_tok, "source/rendering", "ren: shader 99").await;
    assert_eq!(gc_comp["scope_gate_passed"], true);
    assert_eq!(ren_comp["scope_gate_passed"], true);

    let gc_gate = fetch_diff_gate(&fx, "source%2Fgame-core").await;
    assert_eq!(gc_gate["worktree_ahead_commits"], 1);
    assert_eq!(gc_gate["worktree_branch"], "mellos/main/source__game-core");

    let boss_edit = "// BOSS unsaved edit in main\n";
    fs::write(
        fx.repo_dir.join("Source/GameCore/Combat/Hit.cpp"),
        boss_edit,
    )
    .expect("boss edit");
    let blocked = post_merge_worktree(&fx, "source%2Fgame-core").await;
    assert_eq!(blocked["status"], "main_dirty_blocked");
    assert_eq!(
        fs::read_to_string(fx.repo_dir.join("Source/GameCore/Combat/Hit.cpp"))
            .expect("still intact"),
        boss_edit
    );
    run_git(
        &fx.repo_dir,
        &["checkout", "--", "Source/GameCore/Combat/Hit.cpp"],
    );

    let gc_merged = post_merge_worktree(&fx, "source%2Fgame-core").await;
    assert_eq!(gc_merged["status"], "merged");
    assert_eq!(gc_merged["strategy"], "fast_forward");
    let ren_merged = post_merge_worktree(&fx, "source%2Frendering").await;
    assert_eq!(ren_merged["status"], "merged");
    assert_eq!(ren_merged["strategy"], "cherry_pick");
    assert!(
        fs::read_to_string(fx.repo_dir.join("Source/GameCore/Combat/Hit.cpp"))
            .expect("gc landed")
            .contains("base * 5")
    );
    assert!(
        fs::read_to_string(fx.repo_dir.join("Source/Rendering/Shader.cpp"))
            .expect("ren landed")
            .contains("return 99")
    );

    verify_conflict_abort_and_red_thought(&fx, &gc_wt).await;
    fx.shutdown_daemon().await;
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
    let deadline = tokio::time::Instant::now() + Duration::from_secs(8);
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
