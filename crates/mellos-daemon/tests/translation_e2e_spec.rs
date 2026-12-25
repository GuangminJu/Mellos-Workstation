#![forbid(unsafe_code)]

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use futures_util::StreamExt;
use mellos_adapters::adapter::LaunchSpec;
use mellos_adapters::generic::{CustomAgentRegistry, CustomAgentSpec};
use mellos_adapters::transcripts::{agy_transcript_full_path, claude_transcript_path};
use mellos_core::data::node::{AgentKind, CustomAgentName, NodeId};
use mellos_core::data::text::NonEmptyText;
use mellos_core::data::workspace::WorkspaceId;
use mellos_daemon::id_gen::generate_prefixed_id;
use mellos_daemon::security::{AgentPrincipal, HEADER_MELLOS_KEY};
use mellos_daemon::server::{DaemonHandle, DaemonOptions, start_daemon};
use mellos_daemon::translator_worker::TranslatorLauncher;
use reqwest::{Client, Method, StatusCode};
use serde_json::{Value, json};
use tokio::time::timeout;
use tokio_tungstenite::connect_async;
use tokio_tungstenite::tungstenite::Message as WsMessage;

#[derive(Debug)]
struct StubTranslatorLauncher {
    script: PathBuf,
}

impl TranslatorLauncher for StubTranslatorLauncher {
    fn worker_launch(&self, translator_dir: &Path) -> LaunchSpec {
        let (program, args) = if cfg!(windows) {
            (
                PathBuf::from("powershell.exe"),
                vec![
                    "-NoProfile".to_owned(),
                    "-ExecutionPolicy".to_owned(),
                    "Bypass".to_owned(),
                    "-File".to_owned(),
                    self.script.display().to_string(),
                ],
            )
        } else {
            (PathBuf::from("sh"), vec![self.script.display().to_string()])
        };
        LaunchSpec {
            agent: AgentKind::Agy,
            program,
            args,
            working_dir: translator_dir.to_path_buf(),
            env: BTreeMap::new(),
            secret_env: Vec::new(),
        }
    }

    fn cleanup_launch(&self, _: &Path, _: &str) -> Option<LaunchSpec> {
        None
    }
}

fn write_stub_translator_script(dir: &Path) -> PathBuf {
    let script = dir.join(if cfg!(windows) {
        "translator_stub.ps1"
    } else {
        "translator_stub.sh"
    });
    if cfg!(windows) {
        fs::write(
            &script,
            r#"
[Console]::InputEncoding = [System.Text.Encoding]::UTF8
[Console]::OutputEncoding = [System.Text.Encoding]::UTF8
[Console]::Out.WriteLine('{"event":"init","conversation_id":"conv-e2e-1"}')
$turn = 0
while ($null -ne ($line = [Console]::In.ReadLine())) {
    $turn++
    $obj = $line | ConvertFrom-Json
    $prompt = [string]$obj.message.content
    $m = [regex]::Match($prompt, '(?s)<(source_text(?:_\d+)?)>\r?\n(.*?)\r?\n</\1>')
    $body = if ($m.Success) { $m.Groups[2].Value } else { $prompt }
    if ($prompt -match 'into clear, natural English') {
        $resp = "EN($turn): $body"
    } else {
        $resp = "ZH($turn): $body"
    }
    $out = @{
        event = "result"
        result = @{
            status = "SUCCESS"
            conversation_id = "conv-e2e-1"
            response = $resp
            usage = @{ input_tokens = 120 }
            num_turns = $turn
        }
    } | ConvertTo-Json -Compress
    [Console]::Out.WriteLine($out)
    [Console]::Out.Flush()
}
"#,
        )
        .expect("write ps1 stub");
    } else {
        fs::write(
            &script,
            r#"#!/bin/sh
echo '{"event":"init","conversation_id":"conv-e2e-1"}'
turn=0
while IFS= read -r line; do
  turn=$((turn+1))
  echo "{\"event\":\"result\",\"result\":{\"status\":\"SUCCESS\",\"conversation_id\":\"conv-e2e-1\",\"response\":\"TR($turn)\",\"usage\":{\"input_tokens\":120},\"num_turns\":$turn}}"
done
"#,
        )
        .expect("write sh stub");
    }
    script
}

fn build_custom_agents() -> CustomAgentRegistry {
    let mut registry = CustomAgentRegistry::empty();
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

fn write_file(path: &Path, content: &str) {
    fs::create_dir_all(path.parent().expect("parent")).expect("mkdir");
    fs::write(path, content).expect("write");
}

struct TranslationFixture {
    root_dir: PathBuf,
    repo_dir: PathBuf,
    home_dir: PathBuf,
    daemon_key: String,
    daemon: Option<DaemonHandle>,
    client: Client,
    workspace_id: String,
}

impl Drop for TranslationFixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root_dir);
    }
}

impl TranslationFixture {
    async fn boot() -> Self {
        let root_dir = std::env::temp_dir().join(generate_prefixed_id("mellos_tr_e2e"));
        let repo_dir = root_dir.join("Repo");
        let data_dir = root_dir.join("data");
        let home_dir = root_dir.join("home");
        fs::create_dir_all(&repo_dir).expect("repo");
        fs::create_dir_all(&data_dir).expect("data");
        fs::create_dir_all(&home_dir).expect("home");

        init_repo(&repo_dir);
        let script = write_stub_translator_script(&root_dir);
        let daemon = start_daemon(DaemonOptions {
            data_dir: Some(data_dir),
            port: 0,
            fallback_ephemeral_port: true,
            write_discovery_file: false,
            custom_agents: Some(build_custom_agents()),
            translator_launcher: Some(Arc::new(StubTranslatorLauncher { script })),
            user_home: Some(home_dir.clone()),
            ..DaemonOptions::default()
        })
        .await
        .expect("start daemon");

        let daemon_key = fs::read_to_string(&daemon.paths().daemon_key_path)
            .expect("key")
            .trim()
            .to_owned();
        let client = Client::new();
        let open_resp = client
            .post(format!("{}/api/v1/workspaces/open", daemon.base_url()))
            .header(HEADER_MELLOS_KEY, &daemon_key)
            .json(&json!({ "repo_root": repo_dir.to_string_lossy().replace('\\', "/") }))
            .send()
            .await
            .expect("open");
        assert_eq!(open_resp.status(), StatusCode::OK);
        let open_json: Value = open_resp.json().await.expect("open json");
        let workspace_id = open_json["workspace"]["id"]
            .as_str()
            .expect("ws id")
            .to_owned();

        Self {
            root_dir,
            repo_dir,
            home_dir,
            daemon_key,
            daemon: Some(daemon),
            client,
            workspace_id,
        }
    }

    fn base_url(&self) -> String {
        self.daemon.as_ref().expect("daemon").base_url()
    }

    fn ws_base_url(&self) -> String {
        self.daemon.as_ref().expect("daemon").ws_base_url()
    }

    fn ws_url(&self, rest: &str) -> String {
        format!(
            "{}/api/v1/workspaces/{}/{rest}",
            self.base_url(),
            self.workspace_id
        )
    }

    async fn set_language(&self, lang: &str) {
        let resp = self
            .client
            .put(format!("{}/api/v1/settings/language", self.base_url()))
            .header(HEADER_MELLOS_KEY, &self.daemon_key)
            .json(&json!({ "language": lang }))
            .send()
            .await
            .expect("put language");
        assert_eq!(resp.status(), StatusCode::OK);
        let body: Value = resp.json().await.expect("lang json");
        assert_eq!(body, json!({ "language": lang }));
    }

    async fn req_json(
        &self,
        method: Method,
        path: &str,
        body: Option<Value>,
    ) -> (StatusCode, Value) {
        let mut builder = self
            .client
            .request(method, self.ws_url(path))
            .header(HEADER_MELLOS_KEY, &self.daemon_key);
        if let Some(payload) = body {
            builder = builder.json(&payload);
        }
        let resp = builder.send().await.expect("http req");
        let status = resp.status();
        let json = resp.json().await.expect("json");
        (status, json)
    }

    fn issue_agent_token(&self, node_id: &str) -> String {
        self.daemon
            .as_ref()
            .expect("daemon")
            .orchestrator()
            .auth()
            .agent_tokens()
            .issue(AgentPrincipal {
                workspace_id: WorkspaceId::parse(&self.workspace_id).expect("ws"),
                node_id: NodeId::parse(node_id).expect("node"),
                launch_id: NonEmptyText::parse("launch_tr_e2e").expect("launch"),
            })
            .expect("issue token")
    }

    async fn call_tool(&self, token: &str, tool: &str, payload: Value) -> Value {
        let resp = self
            .client
            .post(format!("{}/api/v1/agent/tool/{tool}", self.base_url()))
            .header("Authorization", format!("Bearer {token}"))
            .json(&payload)
            .send()
            .await
            .expect("call tool");
        assert_eq!(resp.status(), StatusCode::OK);
        resp.json().await.expect("tool json")
    }

    async fn connect_events(
        &self,
    ) -> tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>
    {
        let resp = self
            .client
            .post(format!("{}/api/v1/auth/ws-ticket", self.base_url()))
            .header(HEADER_MELLOS_KEY, &self.daemon_key)
            .json(&json!({}))
            .send()
            .await
            .expect("ticket");
        let ticket = resp.json::<Value>().await.expect("ticket json")["ticket"]
            .as_str()
            .expect("ticket str")
            .to_owned();
        let (ws, _) = connect_async(format!(
            "{}/ws/events?ticket={ticket}&workspace_id={}",
            self.ws_base_url(),
            self.workspace_id
        ))
        .await
        .expect("connect ws");
        ws
    }

    async fn shutdown(mut self) {
        if let Some(d) = self.daemon.take() {
            d.shutdown().await;
        }
    }
}

fn init_repo(repo_dir: &Path) {
    write_file(
        &repo_dir.join(".mellos/project.toml"),
        "schema_version = 1\nname = \"TrProj\"\n",
    );
    let nodes = [
        (
            "",
            "root",
            "Root",
            "agy",
            "# Root\nOwn the system.\n\nSecond block.\n",
        ),
        (
            "unit_claude",
            "unit_claude",
            "ClaudeUnit",
            "claude",
            "# Claude\nOwn claude.\n",
        ),
        (
            "unit_codex",
            "unit_codex",
            "CodexUnit",
            "codex",
            "# Codex\nOwn codex.\n",
        ),
        (
            "unit_custom",
            "unit_custom",
            "CustomUnit",
            "test-shell",
            "# Custom\nOwn custom.\n",
        ),
    ];
    for (dir, id, name, agent, charter) in nodes {
        let m = repo_dir.join(dir).join(".mellos");
        write_file(
            &m.join("node.toml"),
            &format!(
                "schema_version = 1\nid = \"{id}\"\ndisplay_name = \"{name}\"\nagent = \"{agent}\"\n"
            ),
        );
        write_file(&m.join("CHARTER.md"), charter);
    }
    write_file(
        &repo_dir.join(".mellos/INSTRUCTIONS.md"),
        "Always test `cargo check`.\n",
    );
    write_file(&repo_dir.join(".gitignore"), "ignored.md\ndocs/draft/\n");
    write_file(
        &repo_dir.join("README.md"),
        "# Project\n\nWelcome to `Mellos`.\n\n```rust\nfn x() {}\n```\n",
    );
    write_file(
        &repo_dir.join("docs/guide.md"),
        "# Guide\n\nRead carefully.\n",
    );
    write_file(&repo_dir.join("ignored.md"), "# Skip\n");
    write_file(&repo_dir.join("docs/draft/wip.md"), "# Skip draft\n");
}

async fn wait_for_event(
    ws: &mut tokio_tungstenite::WebSocketStream<
        tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>,
    >,
    predicate: impl Fn(&Value) -> bool,
) -> Value {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    while tokio::time::Instant::now() < deadline {
        if let Ok(Some(Ok(WsMessage::Text(text)))) =
            timeout(Duration::from_millis(500), ws.next()).await
        {
            let v: Value = serde_json::from_str(&text).expect("ws json");
            if predicate(&v) {
                return v;
            }
        }
    }
    panic!("timed out waiting for matching WS event");
}

#[tokio::test]
async fn translate_endpoint_honors_language_mode_preserves_code_and_caches() {
    let fx = TranslationFixture::boot().await;

    // In English mode, outer translation is inactive and returns passthrough with cached=true.
    fx.set_language("en").await;
    let (status, en_resp) = fx
        .req_json(
            Method::POST,
            "translate",
            Some(json!({ "direction": "to_boss", "texts": ["Fix `src/lib.rs` now"] })),
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        en_resp["items"][0]["translated_text"],
        "Fix `src/lib.rs` now"
    );
    assert_eq!(en_resp["items"][0]["cached"], true);

    // Switching to zh-CN activates bidirectional translation with placeholder protection & cache.
    fx.set_language("zh-CN").await;
    let (status, to_en) = fx
        .req_json(
            Method::POST,
            "translate",
            Some(json!({
                "direction": "to_english",
                "texts": ["请修复 `src/lib.rs` 里的报错"],
                "priority": "interactive"
            })),
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(to_en["items"][0]["cached"], false);
    assert!(
        to_en["items"][0]["translated_text"]
            .as_str()
            .expect("text")
            .contains("`src/lib.rs`")
    );

    let (_, to_en_cached) = fx
        .req_json(
            Method::POST,
            "translate",
            Some(json!({
                "direction": "to_english",
                "texts": ["请修复 `src/lib.rs` 里的报错"]
            })),
        )
        .await;
    assert_eq!(to_en_cached["items"][0]["cached"], true);
    assert_eq!(
        to_en_cached["items"][0]["translated_text"],
        to_en["items"][0]["translated_text"]
    );

    fx.shutdown().await;
}

#[tokio::test]
async fn workspace_docs_and_segmented_document_translation_work_with_ws_and_refresh() {
    let fx = TranslationFixture::boot().await;
    fx.set_language("zh-CN").await;
    let mut events = fx.connect_events().await;

    // 1. GET /docs respects .gitignore and skips .mellos/ignored files.
    let (status, docs) = fx.req_json(Method::GET, "docs", None).await;
    assert_eq!(status, StatusCode::OK);
    let rels: Vec<&str> = docs["files"]
        .as_array()
        .expect("files")
        .iter()
        .map(|f| f["rel_path"].as_str().expect("rel"))
        .collect();
    assert_eq!(rels, vec!["README.md", "docs/guide.md"]);

    // 2. Traversal is rejected.
    let (bad_status, _) = fx
        .req_json(
            Method::POST,
            "translate-document",
            Some(json!({ "kind": "file", "rel_path": "../secret.md" })),
        )
        .await;
    assert_eq!(bad_status, StatusCode::BAD_REQUEST);

    // 3. First translate-document returns pending, then pushes TranslationUpdated (ready).
    let (status, pending) = fx
        .req_json(
            Method::POST,
            "translate-document",
            Some(json!({ "kind": "file", "rel_path": "README.md" })),
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(pending["status"], "pending");
    assert_eq!(pending["target_key"], "file:README.md");

    let ready_ev = wait_for_event(&mut events, |v| {
        v["event"]["type"] == "TranslationUpdated"
            && v["event"]["scope"] == "document"
            && v["event"]["target_id"] == "file:README.md"
            && v["event"]["status"] == "ready"
    })
    .await;
    let translated_md = ready_ev["event"]["translated_text"].as_str().expect("md");
    assert!(
        translated_md.contains("```rust\nfn x() {}\n```"),
        "{translated_md}"
    );
    assert!(translated_md.contains("`Mellos`"), "{translated_md}");

    // 4. Subsequent request hits cache synchronously; refresh=true re-runs translation.
    let (_, cached_doc) = fx
        .req_json(
            Method::POST,
            "translate-document",
            Some(json!({ "kind": "file", "rel_path": "README.md" })),
        )
        .await;
    assert_eq!(cached_doc["status"], "ready");
    assert_eq!(cached_doc["translated_md"], translated_md);

    let (_, refreshed) = fx
        .req_json(
            Method::POST,
            "translate-document",
            Some(json!({ "kind": "file", "rel_path": "README.md", "refresh": true })),
        )
        .await;
    assert_eq!(refreshed["status"], "pending");

    // 5. Charter & instructions also work.
    let (ch_status, ch_resp) = fx
        .req_json(
            Method::POST,
            "translate-document",
            Some(json!({ "kind": "charter", "node_id": "root" })),
        )
        .await;
    assert_eq!(ch_status, StatusCode::OK);
    assert_eq!(ch_resp["target_key"], "charter:root");

    let (ins_status, ins_resp) = fx
        .req_json(
            Method::POST,
            "translate-document",
            Some(json!({ "kind": "instructions", "node_id": "root" })),
        )
        .await;
    assert_eq!(ins_status, StatusCode::OK);
    assert_eq!(ins_resp["target_key"], "instructions:root");

    let _ = events.close(None).await;
    fx.shutdown().await;
}

#[tokio::test]
async fn structured_replies_support_codex_cold_start_and_mark_custom_unsupported() {
    let fx = TranslationFixture::boot().await;
    fx.set_language("zh-CN").await;

    // Custom agent returns supported=false, replies=[].
    let (status, custom) = fx
        .req_json(
            Method::GET,
            "nodes/unit_custom/replies?translate=true",
            None,
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(custom["supported"], false);
    assert_eq!(custom["replies"], json!([]));

    // Codex cold-start fallback via .mellos/codex-thread + rollout file.
    write_file(
        &fx.repo_dir.join("unit_codex/.mellos/codex-thread"),
        "thr-cold-99",
    );
    let rollout = fx
        .home_dir
        .join(".codex/sessions/2026/rollout-2026-thr-cold-99.jsonl");
    write_file(
        &rollout,
        concat!(
            "{\"timestamp\":\"2026-01-01T00:00:01Z\",\"type\":\"response_item\",\"payload\":{\"type\":\"message\",\"role\":\"assistant\",\"phase\":\"commentary\",\"content\":[{\"type\":\"output_text\",\"text\":\"Thinking\"}]}}\n",
            "{\"timestamp\":\"2026-01-01T00:00:02Z\",\"type\":\"response_item\",\"payload\":{\"id\":\"codex-item-1\",\"type\":\"message\",\"role\":\"assistant\",\"phase\":\"final_answer\",\"content\":[{\"type\":\"output_text\",\"text\":\"Codex finished cleanly.\"}]}}\n"
        ),
    );
    let (_, codex) = fx
        .req_json(
            Method::GET,
            "nodes/unit_codex/replies?limit=10&translate=false",
            None,
        )
        .await;
    assert_eq!(codex["supported"], true);
    assert_eq!(codex["replies"].as_array().expect("arr").len(), 1);
    assert_eq!(
        codex["replies"][0]["original_text"],
        "Codex finished cleanly."
    );
    assert_eq!(codex["replies"][0]["translation_status"], "none");

    fx.shutdown().await;
}

#[tokio::test]
async fn structured_replies_cover_claude_agy_and_anti_storm_gating() {
    let fx = TranslationFixture::boot().await;
    fx.set_language("zh-CN").await;
    let mut events = fx.connect_events().await;

    // 1. Claude unobserved non-root unit records live reply WITHOUT auto-translation (anti-storm).
    let claude_dir = fx.repo_dir.join("unit_claude");
    let claude_jsonl = claude_transcript_path(&fx.home_dir, &claude_dir, "sess-c1");
    write_file(
        &claude_jsonl,
        "{\"type\":\"assistant\",\"timestamp\":\"2026-01-01T00:01:00Z\",\"message\":{\"id\":\"msg_c1\",\"stop_reason\":\"end_turn\",\"content\":[{\"type\":\"text\",\"text\":\"Claude turn one.\"}]}}\n",
    );
    let claude_tok = fx.issue_agent_token("unit_claude");
    fx.call_tool(
        &claude_tok,
        "program_activity",
        json!({
            "is": "at_input",
            "session_id": "sess-c1",
            "transcript_path": claude_jsonl.display().to_string(),
            "last_assistant_message": "Claude turn one."
        }),
    )
    .await;
    let claude_ev = wait_for_event(&mut events, |v| {
        v["event"]["type"] == "NodeReplyUpdated" && v["event"]["node_id"] == "unit_claude"
    })
    .await;
    assert_eq!(claude_ev["event"]["reply"]["translation_status"], "none");

    // Observing via GET /replies?translate=true merges disk+live (deduped to 1) & starts translation.
    let (_, claude_replies) = fx
        .req_json(
            Method::GET,
            "nodes/unit_claude/replies?translate=true",
            None,
        )
        .await;
    assert_eq!(claude_replies["replies"].as_array().expect("arr").len(), 1);
    let _ = wait_for_event(&mut events, |v| {
        v["event"]["type"] == "TranslationUpdated"
            && v["event"]["scope"] == "reply"
            && v["event"]["node_id"] == "unit_claude"
            && v["event"]["status"] == "ready"
    })
    .await;

    // 2. agy root unit upgrades transcript.jsonl -> transcript_full.jsonl and auto-translates on Stop.
    let agy_full = agy_transcript_full_path(&fx.home_dir, "conv-agy-1");
    let agy_compact = agy_full.with_file_name("transcript.jsonl");
    write_file(
        &agy_full,
        "{\"type\":\"PLANNER_RESPONSE\",\"status\":\"DONE\",\"step_index\":7,\"created_at\":\"2026-01-01T00:02:00Z\",\"content\":\"Agy root answer.\"}\n",
    );
    let root_tok = fx.issue_agent_token("root");
    fx.call_tool(
        &root_tok,
        "agy_hook",
        json!({
            "event": "stop",
            "conversation_id": "conv-agy-1",
            "transcript_path": agy_compact.display().to_string(),
            "termination_reason": "NO_TOOL_CALL"
        }),
    )
    .await;
    let agy_tr = wait_for_event(&mut events, |v| {
        v["event"]["type"] == "TranslationUpdated"
            && v["event"]["scope"] == "reply"
            && v["event"]["node_id"] == "root"
            && v["event"]["status"] == "ready"
    })
    .await;
    assert!(
        agy_tr["event"]["translated_text"]
            .as_str()
            .expect("tr")
            .contains("Agy root answer.")
    );

    let _ = events.close(None).await;
    fx.shutdown().await;
}

#[tokio::test]
async fn non_claude_boss_message_omits_interrupted_wait_field() {
    let fx = TranslationFixture::boot().await;
    let (status, msg) = fx
        .req_json(
            Method::POST,
            "nodes/unit_custom/boss-message",
            Some(json!({ "message": "Hello custom" })),
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(msg["delivered"], true);
    assert!(msg.get("interrupted_wait").is_none(), "{msg}");
    fx.shutdown().await;
}
