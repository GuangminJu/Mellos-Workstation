#![forbid(unsafe_code)]

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use mellos_adapters::generic::{CustomAgentRegistry, CustomAgentSpec};
use mellos_core::data::node::{CustomAgentName, NodeId};
use mellos_core::data::workspace::WorkspaceId;
use mellos_daemon::security::{AgentPrincipal, HEADER_MELLOS_KEY};
use mellos_daemon::server::{DaemonHandle, DaemonOptions, start_daemon};
use reqwest::{Client, StatusCode};
use serde_json::{Value, json};

struct TicketFixture {
    root_dir: PathBuf,
    daemon_key: String,
    daemon: Option<DaemonHandle>,
    client: Client,
    workspace_id: String,
}

impl Drop for TicketFixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root_dir);
    }
}

fn test_agents() -> CustomAgentRegistry {
    let mut registry = CustomAgentRegistry::empty();
    let (program, start_args) = if cfg!(windows) {
        (
            PathBuf::from("cmd.exe"),
            vec!["/Q".to_owned(), "/C".to_owned(), "findstr /R .*".to_owned()],
        )
    } else {
        (PathBuf::from("sh"), vec!["-c".to_owned(), "cat".to_owned()])
    };
    registry.insert(CustomAgentSpec {
        name: CustomAgentName::parse("test-shell").unwrap(),
        program,
        start_args,
        continue_args: None,
        extra_env: BTreeMap::new(),
    });
    registry
}

fn write_file(path: &Path, content: &str) {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).unwrap();
    }
    fs::write(path, content).unwrap();
}

impl TicketFixture {
    async fn start() -> Self {
        let root_dir = tempfile::tempdir().unwrap().keep();
        let repo_dir = root_dir.join("repo");
        let data_dir = root_dir.join("data");

        write_file(
            &repo_dir.join(".mellos/project.toml"),
            "schema_version = 1\nname = \"TicketProj\"\n",
        );
        for (dir, id, name) in [
            ("", "root", "Root"),
            ("Source", "source", "Source"),
            ("Source/GameCore", "source/game-core", "GameCore"),
            ("Docs", "docs", "Docs"),
        ] {
            let toml = format!(
                "schema_version = 1\nid = \"{id}\"\ndisplay_name = \"{name}\"\nagent = \"test-shell\"\n"
            );
            write_file(&repo_dir.join(dir).join(".mellos/node.toml"), &toml);
        }

        let daemon = start_daemon(DaemonOptions {
            data_dir: Some(data_dir.clone()),
            port: 0,
            fallback_ephemeral_port: true,
            write_discovery_file: false,
            custom_agents: Some(test_agents()),
            mellos_bin: None,
            translator_launcher: None,
            user_home: Some(root_dir.join("home")),
        })
        .await
        .unwrap();

        let daemon_key = fs::read_to_string(data_dir.join("daemon.key"))
            .unwrap()
            .trim()
            .to_owned();
        let client = Client::new();

        let open_resp = client
            .post(format!("{}/api/v1/workspaces/open", daemon.base_url()))
            .header(HEADER_MELLOS_KEY, &daemon_key)
            .json(&json!({ "repo_root": repo_dir.to_string_lossy() }))
            .send()
            .await
            .unwrap();
        assert_eq!(open_resp.status(), StatusCode::OK);
        let body: Value = open_resp.json().await.unwrap();
        let workspace_id = body["workspace"]["id"].as_str().unwrap().to_owned();

        // Turn on emergency brake so tests verify inbox notifications without spawning PTY shells.
        let brake = client
            .put(format!(
                "{}/api/v1/workspaces/{workspace_id}/emergency-brake",
                daemon.base_url()
            ))
            .header(HEADER_MELLOS_KEY, &daemon_key)
            .json(&json!({ "active": true, "reason": "test isolation" }))
            .send()
            .await
            .unwrap();
        assert_eq!(brake.status(), StatusCode::OK);

        Self {
            root_dir,
            daemon_key,
            daemon: Some(daemon),
            client,
            workspace_id,
        }
    }

    fn base_url(&self) -> String {
        self.daemon.as_ref().unwrap().base_url()
    }

    fn issue_agent_token(&self, node_id: &str) -> String {
        let daemon = self.daemon.as_ref().unwrap();
        daemon
            .orchestrator()
            .auth()
            .agent_tokens()
            .issue(AgentPrincipal {
                workspace_id: WorkspaceId::parse(&self.workspace_id).unwrap(),
                node_id: NodeId::parse(node_id).unwrap(),
                launch_id: mellos_core::data::text::NonEmptyText::parse(&format!(
                    "launch_{node_id}"
                ))
                .unwrap(),
            })
            .unwrap()
    }

    async fn shutdown(mut self) {
        if let Some(daemon) = self.daemon.take() {
            daemon.shutdown().await;
        }
    }
}

#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn boss_and_agents_collaborate_across_parent_and_child_tickets() {
    let fixture = TicketFixture::start().await;
    let ws = &fixture.workspace_id;
    let base = fixture.base_url();

    // 1. BOSS creates parent ticket #1 assigned to `source`.
    let created_resp = fixture
        .client
        .post(format!("{base}/api/v1/workspaces/{ws}/tickets"))
        .header(HEADER_MELLOS_KEY, &fixture.daemon_key)
        .json(&json!({
            "title": "Refactor weapon slot table",
            "description": "Replace hard-coded special cases with a data table.",
            "assignee": "source",
            "priority": "high"
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(created_resp.status(), StatusCode::CREATED);
    let created_body: Value = created_resp.json().await.unwrap();
    assert_eq!(created_body["ticket"]["number"], 1);
    assert_eq!(created_body["ticket"]["status"], "open");
    assert_eq!(created_body["ticket"]["priority"], "high");
    assert_eq!(created_body["ticket"]["assignee"], "source");
    let parent_id = created_body["ticket"]["id"].as_str().unwrap().to_owned();

    // 2. Unit `source` splits #1 into child ticket #2 assigned to direct subordinate `source/game-core`.
    let source_token = fixture.issue_agent_token("source");
    let split_resp = fixture
        .client
        .post(format!("{base}/api/v1/agent/tool/ticket_create"))
        .header("Authorization", format!("Bearer {source_token}"))
        .json(&json!({
            "title": "Implement EquipSlot table in GameCore",
            "assignee": "source/game-core",
            "parent_id": "1",
            "priority": "urgent"
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(split_resp.status(), StatusCode::OK);
    let split_body: Value = split_resp.json().await.unwrap();
    assert_eq!(split_body["result"]["ticket"]["number"], 2);
    assert_eq!(split_body["result"]["ticket"]["parent_id"], parent_id);

    // 3. Unrelated unit `docs` cannot assign to `source/game-core` or update #2.
    let docs_token = fixture.issue_agent_token("docs");
    let forbidden_create = fixture
        .client
        .post(format!("{base}/api/v1/agent/tool/ticket_create"))
        .header("Authorization", format!("Bearer {docs_token}"))
        .json(&json!({
            "title": "Cross-branch attempt",
            "assignee": "source/game-core"
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(forbidden_create.status(), StatusCode::UNPROCESSABLE_ENTITY);

    let forbidden_update = fixture
        .client
        .post(format!("{base}/api/v1/agent/tool/ticket_update"))
        .header("Authorization", format!("Bearer {docs_token}"))
        .json(&json!({
            "id": "2",
            "status": "done"
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(forbidden_update.status(), StatusCode::UNPROCESSABLE_ENTITY);

    // 4. Assignee `source/game-core` moves #2 to `in_review` with an atomic comment.
    let gc_token = fixture.issue_agent_token("source/game-core");
    let review_resp = fixture
        .client
        .post(format!("{base}/api/v1/agent/tool/ticket_update"))
        .header("Authorization", format!("Bearer {gc_token}"))
        .json(&json!({
            "id": "2",
            "status": "in_review",
            "comment": "Implemented slot table and verified combat tests."
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(review_resp.status(), StatusCode::OK);
    let review_body: Value = review_resp.json().await.unwrap();
    assert_eq!(review_body["result"]["ticket"]["status"], "in_review");
    assert_eq!(review_body["result"]["ticket"]["comment_count"], 1);

    // 5. Parent #1 now reflects child progress (1 total, 1 in_review).
    let parent_detail: Value = fixture
        .client
        .get(format!("{base}/api/v1/workspaces/{ws}/tickets/1"))
        .header(HEADER_MELLOS_KEY, &fixture.daemon_key)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(parent_detail["ticket"]["child_progress"]["total"], 1);
    assert_eq!(parent_detail["ticket"]["child_progress"]["in_review"], 1);
    assert_eq!(parent_detail["children"].as_array().unwrap().len(), 1);

    // 6. BOSS accepts #2 (`done`) and posts a comment on #1.
    let accept_resp = fixture
        .client
        .patch(format!("{base}/api/v1/workspaces/{ws}/tickets/2"))
        .header(HEADER_MELLOS_KEY, &fixture.daemon_key)
        .json(&json!({ "status": "done", "comment": "Looks clean." }))
        .send()
        .await
        .unwrap();
    assert_eq!(accept_resp.status(), StatusCode::OK);
    let accept_body: Value = accept_resp.json().await.unwrap();
    assert_eq!(accept_body["ticket"]["status"], "done");
    assert!(accept_body["ticket"]["closed_at"].is_string());

    let comment_resp = fixture
        .client
        .post(format!("{base}/api/v1/workspaces/{ws}/tickets/1/comments"))
        .header(HEADER_MELLOS_KEY, &fixture.daemon_key)
        .json(&json!({ "body": "Ready to wrap up parent ticket." }))
        .send()
        .await
        .unwrap();
    assert_eq!(comment_resp.status(), StatusCode::CREATED);

    // 7. Verify rolled-up parent progress is 1/1 done and comment_count is 1.
    let final_parent: Value = fixture
        .client
        .get(format!("{base}/api/v1/workspaces/{ws}/tickets/1"))
        .header(HEADER_MELLOS_KEY, &fixture.daemon_key)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(final_parent["ticket"]["child_progress"]["done"], 1);
    assert_eq!(final_parent["ticket"]["child_progress"]["total"], 1);
    assert_eq!(final_parent["comments"].as_array().unwrap().len(), 1);

    fixture.shutdown().await;
}
