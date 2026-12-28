use std::sync::Arc;

use mellos_core::data::identity::{Envelope, Sender};
use mellos_core::data::language::BossLanguage;
use mellos_core::data::node::{AgentKind, NodeId};
use mellos_core::data::paths::RelDirPath;
use mellos_core::data::text::NonEmptyText;
use mellos_core::data::workspace::WorkspaceId;
use mellos_pty::protocol::PtyId;
use mellos_store::workspaces::WorkspaceRepository;
use serde::{Deserialize, Serialize};

use crate::api_error::ApiError;
use crate::events::ServerEvent;
use crate::id_gen::{generate_prefixed_id, now_timestamp_ms};
use crate::orchestrator::{Orchestrator, StoredScreenshot, node_not_found};
use crate::session_lifecycle::attachment_path;
use crate::waiting_messages::QueuedMessage;

#[derive(Debug, Clone, Deserialize)]
pub struct BossMessageRequest {
    pub message: String,
    pub clicked_path: Option<String>,
    #[serde(default)]
    pub attachment_ids: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct BossMessageResponse {
    pub delivered: bool,
    pub pty_id: Option<PtyId>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub interrupted_wait: Option<bool>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ScreenshotResponse {
    pub attachment_id: String,
    pub file_path: String,
    pub mime_type: String,
    pub size_bytes: usize,
}

#[derive(Debug, Clone, Serialize)]
pub struct NodeCharterResponse {
    pub node_id: NodeId,
    pub charter_md: Option<String>,
    pub instructions_md: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct EmergencyBrakeRequest {
    pub active: bool,
    pub reason: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct EmergencyBrakeResponse {
    pub active: bool,
    pub reason: Option<NonEmptyText>,
}

impl Orchestrator {
    /// Puts what the BOSS said into the unit's inbox, starting its agent when needed.
    pub async fn send_boss_message(
        self: &Arc<Self>,
        workspace_id: &WorkspaceId,
        node_id: &NodeId,
        req: &BossMessageRequest,
    ) -> Result<BossMessageResponse, ApiError> {
        let body = NonEmptyText::parse(&req.message)
            .map_err(|_| ApiError::invalid_request("message cannot be empty"))?;
        let clicked_path = req
            .clicked_path
            .as_deref()
            .map(|path| {
                RelDirPath::parse(path).map_err(|err| {
                    ApiError::invalid_request(format!("invalid clicked_path '{path}': {err}"))
                })
            })
            .transpose()?;
        let (is_claude, image_attachments) = self.with_workspace(workspace_id, |ws| {
            let node = ws
                .config
                .topology
                .get(node_id)
                .ok_or_else(|| node_not_found(node_id))?;
            let attachments = req
                .attachment_ids
                .iter()
                .map(|id| attachment_path(ws, id))
                .collect::<Result<Vec<_>, _>>()?;
            Ok((node.agent() == &AgentKind::Claude, attachments))
        })?;

        self.ensure_node_awake(workspace_id, node_id).await?;
        let pty_id = self.queue_for(
            workspace_id,
            node_id,
            &Envelope {
                sender: Sender::Boss { clicked_path },
                body,
                image_attachments,
                created_at: now_timestamp_ms(),
            },
            None,
        )?;
        let interrupted_wait = if is_claude
            && pty_id
                .as_ref()
                .and_then(|id| self.terminal_mailboxes.live_status(id))
                .is_some_and(|st| st.interrupted)
        {
            Some(true)
        } else {
            None
        };
        Ok(BossMessageResponse {
            delivered: pty_id.is_some(),
            pty_id,
            interrupted_wait,
        })
    }

    pub fn save_screenshot(
        &self,
        workspace_id: &WorkspaceId,
        node_id: &NodeId,
        mime_type: &str,
        bytes: &[u8],
    ) -> Result<ScreenshotResponse, ApiError> {
        self.with_workspace(workspace_id, |ws| {
            ws.config
                .topology
                .get(node_id)
                .map(|_| ())
                .ok_or_else(|| node_not_found(node_id))
        })?;

        let attachment_id = generate_prefixed_id("att");
        let file_path = self
            .paths
            .save_screenshot_bytes(workspace_id, &attachment_id, mime_type, bytes)
            .map_err(|err| ApiError::invalid_request(err.to_string()))?;
        let response = ScreenshotResponse {
            attachment_id: attachment_id.clone(),
            file_path: file_path.to_string_lossy().replace('\\', "/"),
            mime_type: mime_type.to_owned(),
            size_bytes: bytes.len(),
        };
        self.with_workspace_mut(workspace_id, |ws| {
            ws.attachments
                .insert(attachment_id, StoredScreenshot { file_path });
            Ok(())
        })?;
        Ok(response)
    }

    pub fn get_node_charter(
        &self,
        workspace_id: &WorkspaceId,
        node_id: &NodeId,
    ) -> Result<NodeCharterResponse, ApiError> {
        self.with_workspace(workspace_id, |ws| {
            if ws.config.topology.get(node_id).is_none() {
                return Err(node_not_found(node_id));
            }
            Ok(NodeCharterResponse {
                node_id: node_id.clone(),
                charter_md: ws.config.charters.get(node_id).cloned(),
                instructions_md: ws.config.instructions.get(node_id).cloned(),
            })
        })
    }

    /// Turning the emergency stop on tells every running agent to stop and holds the messages
    /// between units; turning it off delivers them and starts the units that waited for it.
    pub fn set_emergency_brake(
        self: &Arc<Self>,
        workspace_id: &WorkspaceId,
        req: &EmergencyBrakeRequest,
    ) -> Result<EmergencyBrakeResponse, ApiError> {
        let active = req.active;
        let reason = req
            .reason
            .as_deref()
            .filter(|_| active)
            .and_then(|reason| NonEmptyText::parse(reason).ok());
        let now = now_timestamp_ms();

        let stop_notice = active.then(|| emergency_stop_notice(reason.as_ref()));
        self.with_workspace_mut(workspace_id, |ws| {
            WorkspaceRepository::new(self.lock_store().conn()).update_emergency_brake(
                &ws.id,
                active,
                reason.as_ref(),
                now,
            )?;
            ws.emergency_brake_active = active;
            ws.emergency_brake_reason.clone_from(&reason);
            for pty_id in ws
                .nodes_runtime
                .values()
                .filter_map(|live| live.active_pty_id.as_ref())
            {
                self.terminal_mailboxes.emergency_stop(pty_id, active);
                if let Some(stop_notice) = &stop_notice {
                    self.terminal_mailboxes.post(pty_id, stop_notice.clone());
                }
            }
            Ok(())
        })?;
        let _ = self.events.publish(
            workspace_id.clone(),
            ServerEvent::EmergencyBrakeChanged {
                active,
                reason: reason.clone(),
            },
        );
        if !active {
            self.want_units_with_messages_running(workspace_id)?;
            self.start_units_that_should_run(workspace_id);
        }
        Ok(EmergencyBrakeResponse { active, reason })
    }

    #[must_use]
    pub fn boss_language(&self) -> Option<BossLanguage> {
        *self
            .boss_language
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Records the BOSS's language, which agents read in their brief.
    pub fn set_boss_language(&self, language: BossLanguage) -> Result<(), ApiError> {
        self.paths
            .save_boss_language(language)
            .map_err(|err| ApiError::internal(format!("cannot save the language: {err}")))?;
        *self
            .boss_language
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(language);
        let open: Vec<WorkspaceId> = self
            .workspaces
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .keys()
            .cloned()
            .collect();
        open.iter()
            .try_for_each(|workspace_id| self.bring_briefs_up_to_date(workspace_id))
    }
}

/// What every agent that runs during the emergency stop is told.
pub(crate) fn emergency_stop_notice(reason: Option<&NonEmptyText>) -> QueuedMessage {
    let because = reason.map_or_else(String::new, |reason| format!(": {reason}"));
    QueuedMessage::for_this_run(&Envelope {
        sender: Sender::Mellos,
        body: NonEmptyText::parse(&format!(
            "EMERGENCY STOP BY THE BOSS{because}. Stop what you are doing now and wait for the BOSS."
        ))
        .expect("the notice is not empty"),
        image_attachments: Vec::new(),
        created_at: now_timestamp_ms(),
    })
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::time::Duration;

    use mellos_adapters::adapter::{CallPath, InputReadiness, MidTurnDelivery};
    use mellos_core::data::runtime::{NodeRuntimeState, ProgramActivity};
    use mellos_pty::spawn::SpawnSpec;

    use super::*;
    use crate::program_activity_fusion::OutOfBandSource;
    use crate::server::{DaemonOptions, start_daemon};
    use crate::terminal_delivery::StartedTerminal;

    #[tokio::test]
    async fn claude_boss_message_reports_interrupted_wait_only_while_interrupted() {
        let dir = tempfile::tempdir().expect("tempdir");
        let repo = dir.path().join("repo");
        let data = dir.path().join("data");
        fs::create_dir_all(repo.join(".mellos")).expect("mellos");
        fs::write(
            repo.join(".mellos/project.toml"),
            "schema_version = 1\nname = \"Test\"\n",
        )
        .expect("project");
        fs::write(
            repo.join(".mellos/node.toml"),
            "schema_version = 1\nid = \"root\"\ndisplay_name = \"Root\"\nagent = \"claude\"\n",
        )
        .expect("node");
        fs::write(repo.join(".mellos/CHARTER.md"), "# Root\n").expect("charter");

        let daemon = start_daemon(DaemonOptions {
            data_dir: Some(data),
            port: 0,
            fallback_ephemeral_port: true,
            write_discovery_file: false,
            ..DaemonOptions::default()
        })
        .await
        .expect("start");
        let orch = daemon.orchestrator();
        let opened = orch
            .open_workspace(&repo.display().to_string())
            .expect("open");
        let ws_id = opened.workspace.id;
        let root_id = NodeId::parse("root").expect("root");

        let spec = if cfg!(windows) {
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
        let pty = orch.pty_registry().spawn_session(&spec).expect("pty");
        let pty_id = pty.id().clone();
        orch.terminal_mailboxes.open(
            StartedTerminal {
                session: Arc::clone(&pty),
                call_path: CallPath::Typed {
                    readiness: InputReadiness::Immediate,
                    mid_turn: MidTurnDelivery::Hooks,
                },
                awaits_boss_key: false,
                start_turn: None,
                first: None,
            },
            |_| {},
        );
        orch.with_workspace_mut(&ws_id, |ws| {
            let live = ws.nodes_runtime.get_mut(&root_id).expect("live");
            live.active_pty_id = Some(pty_id.clone());
            live.runtime_state = NodeRuntimeState::Working;
            Ok(())
        })
        .expect("attach");

        orch.terminal_mailboxes.program_activity_reported(
            &pty_id,
            OutOfBandSource::ClaudeHook,
            ProgramActivity::AtInput,
            true,
        );
        tokio::time::sleep(Duration::from_millis(60)).await;

        let req = BossMessageRequest {
            message: "Continue".to_owned(),
            clicked_path: None,
            attachment_ids: Vec::new(),
        };
        let resp_interrupted = orch
            .send_boss_message(&ws_id, &root_id, &req)
            .await
            .expect("boss message");
        assert_eq!(resp_interrupted.interrupted_wait, Some(true));

        orch.terminal_mailboxes.program_activity_reported(
            &pty_id,
            OutOfBandSource::ClaudeHook,
            ProgramActivity::Working,
            false,
        );
        tokio::time::sleep(Duration::from_millis(60)).await;

        let resp_working = orch
            .send_boss_message(&ws_id, &root_id, &req)
            .await
            .expect("boss message 2");
        assert_eq!(resp_working.interrupted_wait, None);

        daemon.shutdown().await;
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    #[allow(clippy::too_many_lines)]
    async fn rapid_emergency_brake_toggles_keep_every_live_mailbox_matching_workspace_state() {
        use std::sync::Barrier;

        let dir = tempfile::tempdir().expect("tempdir");
        let repo = dir.path().join("repo");
        let data = dir.path().join("data");
        fs::create_dir_all(repo.join(".mellos")).expect("mellos");
        fs::create_dir_all(repo.join("sub_a/.mellos")).expect("sub_a");
        fs::create_dir_all(repo.join("sub_b/.mellos")).expect("sub_b");
        fs::write(
            repo.join(".mellos/project.toml"),
            "schema_version = 1\nname = \"Test\"\n",
        )
        .expect("project");
        fs::write(
            repo.join(".mellos/node.toml"),
            "schema_version = 1\nid = \"root\"\ndisplay_name = \"Root\"\nagent = \"claude\"\n",
        )
        .expect("root node");
        fs::write(
            repo.join("sub_a/.mellos/node.toml"),
            "schema_version = 1\nid = \"sub_a\"\ndisplay_name = \"Sub A\"\nagent = \"claude\"\n",
        )
        .expect("sub_a node");
        fs::write(
            repo.join("sub_b/.mellos/node.toml"),
            "schema_version = 1\nid = \"sub_b\"\ndisplay_name = \"Sub B\"\nagent = \"claude\"\n",
        )
        .expect("sub_b node");
        fs::write(repo.join(".mellos/CHARTER.md"), "# Root\n").expect("charter");
        fs::write(repo.join("sub_a/.mellos/CHARTER.md"), "# Sub A\n").expect("charter a");
        fs::write(repo.join("sub_b/.mellos/CHARTER.md"), "# Sub B\n").expect("charter b");

        let daemon = start_daemon(DaemonOptions {
            data_dir: Some(data),
            port: 0,
            fallback_ephemeral_port: true,
            write_discovery_file: false,
            ..DaemonOptions::default()
        })
        .await
        .expect("start");
        let orch = daemon.orchestrator();
        let opened = orch
            .open_workspace(&repo.display().to_string())
            .expect("open");
        let ws_id = opened.workspace.id;

        let node_ids = [
            NodeId::parse("root").expect("root"),
            NodeId::parse("sub_a").expect("sub_a"),
            NodeId::parse("sub_b").expect("sub_b"),
        ];
        let mut pty_ids = Vec::new();
        for node_id in &node_ids {
            let spec = if cfg!(windows) {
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
            let pty = orch.pty_registry().spawn_session(&spec).expect("pty");
            let pty_id = pty.id().clone();
            orch.terminal_mailboxes.open(
                StartedTerminal {
                    session: Arc::clone(&pty),
                    call_path: CallPath::Typed {
                        readiness: InputReadiness::Immediate,
                        mid_turn: MidTurnDelivery::Hooks,
                    },
                    awaits_boss_key: false,
                    start_turn: None,
                    first: None,
                },
                |_| {},
            );
            orch.with_workspace_mut(&ws_id, |ws| {
                let live = ws.nodes_runtime.get_mut(node_id).expect("live");
                live.active_pty_id = Some(pty_id.clone());
                live.runtime_state = NodeRuntimeState::Working;
                Ok(())
            })
            .expect("attach");
            pty_ids.push(pty_id);
        }

        // Run multiple concurrent toggle storms across OS threads and verify every mailbox
        // matches ws.emergency_brake_active after each storm.
        for round in 0..4 {
            let workers = 8;
            let barrier = Arc::new(Barrier::new(workers));
            let mut handles = Vec::with_capacity(workers);
            for worker in 0..workers {
                let orch = Arc::clone(orch);
                let ws_id = ws_id.clone();
                let barrier = Arc::clone(&barrier);
                handles.push(tokio::task::spawn_blocking(move || {
                    barrier.wait();
                    for step in 0..20 {
                        let active = (worker + step + round) % 2 == 0;
                        orch.set_emergency_brake(
                            &ws_id,
                            &EmergencyBrakeRequest {
                                active,
                                reason: active.then(|| format!("round-{round}-step-{step}")),
                            },
                        )
                        .expect("set_emergency_brake");
                    }
                }));
            }
            for handle in handles {
                handle.await.expect("toggle worker");
            }

            let expected_active = orch
                .with_workspace(&ws_id, |ws| Ok(ws.emergency_brake_active))
                .expect("read brake state");
            let probe = format!("PROBE_ROUND_{round}");
            for pty_id in &pty_ids {
                assert!(orch.terminal_mailboxes.post(
                    pty_id,
                    QueuedMessage {
                        stored: None,
                        waits_out_stop: true,
                        rendered: probe.clone(),
                    },
                ));
                let collected = orch
                    .terminal_mailboxes
                    .collect(pty_id)
                    .expect("mailbox exists")
                    .await
                    .expect("collect reply");
                let saw_probe = collected.iter().any(|msg| msg.rendered == probe);
                assert_eq!(
                    saw_probe,
                    !expected_active,
                    "mailbox {} stop state diverged from ws.emergency_brake_active={expected_active} in round {round}",
                    pty_id.as_str()
                );
            }
        }

        // Explicit final release must leave every mailbox unfrozen.
        orch.set_emergency_brake(
            &ws_id,
            &EmergencyBrakeRequest {
                active: false,
                reason: None,
            },
        )
        .expect("final release");
        for pty_id in &pty_ids {
            assert!(orch.terminal_mailboxes.post(
                pty_id,
                QueuedMessage {
                    stored: None,
                    waits_out_stop: true,
                    rendered: "FINAL_RELEASE_PROBE".to_owned(),
                },
            ));
            let collected = orch
                .terminal_mailboxes
                .collect(pty_id)
                .expect("mailbox exists")
                .await
                .expect("collect reply");
            assert!(
                collected
                    .iter()
                    .any(|msg| msg.rendered == "FINAL_RELEASE_PROBE"),
                "mailbox {} remained frozen after brake release",
                pty_id.as_str()
            );
        }

        daemon.shutdown().await;
    }
}
