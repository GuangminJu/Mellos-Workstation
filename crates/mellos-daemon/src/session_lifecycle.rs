use std::path::PathBuf;
use std::sync::Arc;

use mellos_adapters::adapter::{
    LaunchPlan, LaunchRequest, SecretEnvVar, SessionStartMode, resolve_adapter,
};
use mellos_core::data::daemon_location::LoopbackDaemonUrl;
use mellos_core::data::node::{AgentKind, CodexAppListing, ModelName, NodeId};
use mellos_core::data::paths::RelDirPath;
use mellos_core::data::runtime::NodeRuntimeState;
use mellos_core::data::text::NonEmptyText;
use mellos_core::data::timestamp::TimestampMs;
use mellos_core::data::workspace::WorkspaceId;
use mellos_pty::protocol::{PtyExitInfo, PtyId};
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::agent_start::{OpeningMessages, StartedAgent};
use crate::api_error::{ApiError, ApiErrorCode};
use crate::id_gen::{generate_non_empty_id, now_timestamp_ms};
use crate::orchestrator::{Orchestrator, WorkspaceContext, node_not_found};
use crate::security::AgentPrincipal;
use crate::terminal_delivery::TerminalDeliveryStatus;
use crate::unit_conversation::{ConversationRecord, UnitConversation};
use crate::workspace_loader::{node_abs_dir, node_mellos_dir};

#[derive(Debug, Clone, Default, Deserialize)]
pub struct WakeNodeRequest {
    pub clicked_rel_path: Option<String>,
    pub initial_prompt: Option<String>,
    #[serde(default)]
    pub attachment_ids: Vec<String>,
    #[serde(default)]
    pub force_fresh_session: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct WakeNodeResponse {
    pub node_id: NodeId,
    pub pty_id: PtyId,
    pub session_id: Option<NonEmptyText>,
    pub agent: AgentKind,
    pub runtime_state: NodeRuntimeState,
}

#[derive(Debug, Clone, Serialize)]
pub struct ConfirmTerminalReadyResponse {
    pub node_id: NodeId,
    pub confirmed: bool,
    pub awaiting_boss_key: bool,
    pub queued_terminal_messages: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ExistingSession {
    KeepRunning,
    RestartContinuing,
    RestartFresh,
}

struct PreparedNodeLaunch {
    agent: AgentKind,
    model: Option<ModelName>,
    launch_id: NonEmptyText,
    plan: LaunchPlan,
    working_dir: PathBuf,
    start_mode: SessionStartMode,
    new_conversation_demanded: bool,
    conversation: ConversationRecord,
    /// The brief, and whether the program reads it by itself or has to be told it.
    brief: NonEmptyText,
    program_reads_brief: bool,
    opening: OpeningMessages,
}

impl Orchestrator {
    /// Starts the unit's agent, or answers with its terminal when the agent already runs.
    /// The start goes on to its end when the caller stops waiting for it: a start left half
    /// done leaves programs running that nothing ends (a caller that gave up after 15 s left
    /// the builder of Codex's conversation list holding its files, and no unit could start).
    pub async fn wake_node(
        self: &Arc<Self>,
        workspace_id: &WorkspaceId,
        node_id: &NodeId,
        req: &WakeNodeRequest,
    ) -> Result<WakeNodeResponse, ApiError> {
        let existing = if req.force_fresh_session {
            ExistingSession::RestartFresh
        } else {
            ExistingSession::KeepRunning
        };
        self.run_wake(workspace_id, node_id, req, existing).await
    }

    /// Restarts the unit's agent while continuing its existing conversation (used when a
    /// launch-time setting like `model` changes for the same agent).
    pub(crate) async fn restart_unit_continuing(
        self: &Arc<Self>,
        workspace_id: &WorkspaceId,
        node_id: &NodeId,
    ) -> Result<WakeNodeResponse, ApiError> {
        self.run_wake(
            workspace_id,
            node_id,
            &WakeNodeRequest::default(),
            ExistingSession::RestartContinuing,
        )
        .await
    }

    async fn run_wake(
        self: &Arc<Self>,
        workspace_id: &WorkspaceId,
        node_id: &NodeId,
        req: &WakeNodeRequest,
        existing: ExistingSession,
    ) -> Result<WakeNodeResponse, ApiError> {
        let orchestrator = Arc::clone(self);
        let (workspace_id, node_id, req) = (workspace_id.clone(), node_id.clone(), req.clone());
        tokio::spawn(async move {
            orchestrator
                .wake_node_to_the_end(&workspace_id, &node_id, &req, existing)
                .await
        })
        .await
        .map_err(|err| ApiError::internal(format!("starting the unit broke off: {err}")))?
    }

    async fn wake_node_to_the_end(
        self: &Arc<Self>,
        workspace_id: &WorkspaceId,
        node_id: &NodeId,
        req: &WakeNodeRequest,
        existing: ExistingSession,
    ) -> Result<WakeNodeResponse, ApiError> {
        let _starting = self.start_order.of_unit(workspace_id, node_id).await;
        if self.is_stopping() {
            return Err(ApiError::unprocessable(
                ApiErrorCode::AgentUnavailable,
                "mellosd is stopping",
                json!({ "node_id": node_id.as_str() }),
            ));
        }
        let now = now_timestamp_ms();
        let running = self.with_workspace_mut(workspace_id, |ws| {
            let node = ws
                .config
                .topology
                .get(node_id)
                .ok_or_else(|| node_not_found(node_id))?;
            let Some(live) = ws.nodes_runtime.get_mut(node_id) else {
                return Ok(None);
            };
            let alive_pty = live.active_pty_id.clone().filter(|pty_id| {
                existing == ExistingSession::KeepRunning
                    && self
                        .pty_registry
                        .get(pty_id)
                        .is_some_and(|session| session.is_alive())
            });
            let session_id = live.session_id.clone();
            let agent = node.agent().clone();
            let runtime_state = self.node_runtime_dto(ws, node).runtime_state;
            Ok(alive_pty.map(|pty_id| WakeNodeResponse {
                node_id: node_id.clone(),
                pty_id,
                session_id,
                agent,
                runtime_state,
            }))
        })?;
        if let Some(running) = running {
            return Ok(running);
        }

        self.stop_node_session(workspace_id, node_id, now)?;
        self.with_workspace(workspace_id, |ws| {
            self.persist_node_session_as(ws, node_id, NodeRuntimeState::Waiting, now)
        })?;
        let fresh_conversation = existing == ExistingSession::RestartFresh;
        let started = self
            .spawn_node_pty(workspace_id, node_id, req, fresh_conversation, now)
            .await;
        if started.is_err() {
            self.with_workspace(workspace_id, |ws| {
                self.persist_node_session(ws, node_id, now)
            })?;
        }
        started
    }

    /// Starts the unit's agent when it is not running, so that a message about to be addressed
    /// to it has someone to read it.
    pub(crate) async fn ensure_node_awake(
        self: &Arc<Self>,
        workspace_id: &WorkspaceId,
        node_id: &NodeId,
    ) -> Result<(), ApiError> {
        self.wake_node(workspace_id, node_id, &WakeNodeRequest::default())
            .await
            .map(|_| ())
    }

    /// Ends the unit's agent process, if it has one, and leaves the unit dormant.
    fn stop_node_session(
        &self,
        workspace_id: &WorkspaceId,
        node_id: &NodeId,
        now: TimestampMs,
    ) -> Result<(), ApiError> {
        let stopped_pty = self.with_workspace_mut(workspace_id, |ws| {
            let Some(live) = ws.nodes_runtime.get_mut(node_id) else {
                return Ok(None);
            };
            let Some(pty_id) = live.active_pty_id.take() else {
                return Ok(None);
            };
            live.runtime_state = NodeRuntimeState::Dormant;
            let launch_id = live.session_id.clone();
            self.persist_node_session(ws, node_id, now)?;
            if let Some(launch_id) = launch_id.as_ref() {
                self.auth
                    .agent_tokens()
                    .revoke_launch(workspace_id, node_id, launch_id);
            }
            if let Some(event) = self.node_runtime_changed_event(ws, node_id) {
                let _ = self.events.publish(workspace_id.clone(), event);
            }
            Ok(Some(pty_id))
        })?;
        if let Some(pty_id) = stopped_pty {
            self.terminal_mailboxes.close(&pty_id);
            let _ = self.pty_registry.shutdown_session(&pty_id);
        }
        Ok(())
    }

    async fn spawn_node_pty(
        self: &Arc<Self>,
        workspace_id: &WorkspaceId,
        node_id: &NodeId,
        req: &WakeNodeRequest,
        fresh_conversation: bool,
        now: TimestampMs,
    ) -> Result<WakeNodeResponse, ApiError> {
        let prep = self.prepare_launch(workspace_id, node_id, req, fresh_conversation, now)?;
        let OpeningMessages { brief, from_boss } = prep.opening;
        let StartedAgent {
            terminal: session,
            awaits_start,
        } = self
            .start_prepared_agent(
                workspace_id,
                node_id,
                prep.plan,
                prep.working_dir,
                prep.start_mode,
                prep.new_conversation_demanded,
                prep.model,
                prep.conversation,
                prep.program_reads_brief,
                brief,
            )
            .await
            .map_err(|reason| {
                self.auth
                    .agent_tokens()
                    .revoke_launch(workspace_id, node_id, &prep.launch_id);
                ApiError::unprocessable(
                    ApiErrorCode::AgentUnavailable,
                    format!("failed starting agent '{}': {reason}", prep.agent),
                    json!({ "agent": prep.agent.as_str(), "node_id": node_id.as_str() }),
                )
            })?;
        let pty_id = session.id().clone();
        let runtime_state = self
            .commit_spawned_session(
                workspace_id,
                node_id,
                &pty_id,
                &prep.launch_id,
                &prep.agent,
                prep.brief,
                from_boss.as_ref(),
                now,
            )
            .inspect_err(|_| {
                self.auth
                    .agent_tokens()
                    .revoke_launch(workspace_id, node_id, &prep.launch_id);
                self.terminal_mailboxes.close(&pty_id);
                let _ = self.pty_registry.shutdown_session(&pty_id);
            })?;
        spawn_pty_exit_monitor(
            Arc::clone(self),
            workspace_id.clone(),
            node_id.clone(),
            pty_id.clone(),
            prep.launch_id.clone(),
            session.watch_exit(),
        );
        // A text that changed while the program was starting reached only the units running then.
        self.bring_briefs_up_to_date(workspace_id)?;
        if awaits_start {
            self.ask_superior_to_start(workspace_id, node_id);
        }

        Ok(WakeNodeResponse {
            node_id: node_id.clone(),
            pty_id,
            session_id: Some(prep.launch_id),
            agent: prep.agent,
            runtime_state,
        })
    }

    #[allow(clippy::too_many_arguments)]
    async fn start_prepared_agent(
        self: &Arc<Self>,
        workspace_id: &WorkspaceId,
        node_id: &NodeId,
        plan: LaunchPlan,
        working_dir: PathBuf,
        start_mode: SessionStartMode,
        new_conversation_demanded: bool,
        model: Option<ModelName>,
        conversation: ConversationRecord,
        program_reads_brief: bool,
        brief: crate::waiting_messages::QueuedMessage,
    ) -> Result<StartedAgent, String> {
        let on_status_change = {
            let orchestrator = Arc::clone(self);
            let workspace_id = workspace_id.clone();
            let node_id = node_id.clone();
            move |_: TerminalDeliveryStatus| {
                orchestrator.program_status_changed(&workspace_id, &node_id);
            }
        };
        match plan {
            LaunchPlan::Terminal(launch) => {
                self.start_in_terminal(
                    &launch,
                    (!program_reads_brief).then_some(brief),
                    on_status_change,
                )
                .await
            }
            LaunchPlan::CodexAppServer(launch) => {
                let which = conversation.thread_to_open(start_mode, new_conversation_demanded)?;
                let on_reply = {
                    let orchestrator = Arc::clone(self);
                    let workspace_id = workspace_id.clone();
                    let node_id = node_id.clone();
                    move |reply| {
                        orchestrator.record_live_reply(&workspace_id, &node_id, reply);
                    }
                };
                self.start_behind_codex_server(
                    *launch,
                    UnitConversation {
                        working_dir,
                        which,
                        model,
                        record: conversation,
                    },
                    brief,
                    self.taking_read_messages_out(),
                    on_reply,
                    on_status_change,
                )
                .await
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn commit_spawned_session(
        &self,
        workspace_id: &WorkspaceId,
        node_id: &NodeId,
        pty_id: &PtyId,
        launch_id: &NonEmptyText,
        agent: &AgentKind,
        brief: NonEmptyText,
        from_boss: Option<&mellos_core::data::identity::Envelope>,
        now: TimestampMs,
    ) -> Result<NodeRuntimeState, ApiError> {
        self.queue_opening(workspace_id, node_id, from_boss)?;
        self.with_workspace_mut(workspace_id, |ws| {
            let live = ws
                .nodes_runtime
                .get_mut(node_id)
                .ok_or_else(|| node_not_found(node_id))?;
            live.active_pty_id = Some(pty_id.clone());
            live.session_id = Some(launch_id.clone());
            live.session_agent = Some(agent.clone());
            live.brief_at_launch = Some(brief);
            live.runtime_state = NodeRuntimeState::Working;
            self.fill_mailbox(ws, node_id, pty_id)?;
            ws.to_start.retain(|unit| unit != node_id);
            self.persist_node_session(ws, node_id, now)?;
            let runtime_state = ws
                .config
                .topology
                .get(node_id)
                .map_or(NodeRuntimeState::Working, |node| {
                    self.node_runtime_dto(ws, node).runtime_state
                });
            if let Some(event) = self.node_runtime_changed_event(ws, node_id) {
                let _ = self.events.publish(workspace_id.clone(), event);
            }
            Ok(runtime_state)
        })
    }

    /// Says that a fresh terminal is past its agent's startup screen, so the queued messages
    /// can be typed without the BOSS pressing a key in it.
    pub fn confirm_terminal_ready(
        &self,
        workspace_id: &WorkspaceId,
        node_id: &NodeId,
    ) -> Result<ConfirmTerminalReadyResponse, ApiError> {
        let pty_id = self.with_workspace(workspace_id, |ws| {
            if ws.config.topology.get(node_id).is_none() {
                return Err(node_not_found(node_id));
            }
            Ok(ws
                .nodes_runtime
                .get(node_id)
                .and_then(|live| live.active_pty_id.clone()))
        })?;
        let Some(pty_id) = pty_id else {
            return Ok(ConfirmTerminalReadyResponse {
                node_id: node_id.clone(),
                confirmed: false,
                awaiting_boss_key: false,
                queued_terminal_messages: 0,
            });
        };
        let status = self
            .terminal_mailboxes
            .confirm_ready(&pty_id)
            .unwrap_or_default();
        self.publish_node_runtime_changed(workspace_id, node_id);
        Ok(ConfirmTerminalReadyResponse {
            node_id: node_id.clone(),
            confirmed: true,
            awaiting_boss_key: status.awaiting_boss_key,
            queued_terminal_messages: status.queued_messages,
        })
    }

    fn private_codex_index(&self, listing: CodexAppListing) -> Option<PathBuf> {
        match listing {
            CodexAppListing::Listed => None,
            CodexAppListing::Unlisted => Some(self.paths.data_dir.join("codex-index")),
        }
    }

    #[allow(clippy::too_many_lines)]
    fn prepare_launch(
        &self,
        workspace_id: &WorkspaceId,
        node_id: &NodeId,
        req: &WakeNodeRequest,
        fresh_conversation: bool,
        now: TimestampMs,
    ) -> Result<PreparedNodeLaunch, ApiError> {
        let focus_path = req
            .clicked_rel_path
            .as_deref()
            .map(|path| {
                RelDirPath::parse(path).map_err(|err| {
                    ApiError::invalid_request(format!("invalid clicked path '{path}': {err}"))
                })
            })
            .transpose()?;

        let (
            agent,
            model,
            codex_app_listing,
            working_dir,
            conversation,
            launched_here_before,
            brief,
            image_paths,
        ) = self.with_workspace(workspace_id, |ws| {
            let node = ws
                .config
                .topology
                .get(node_id)
                .ok_or_else(|| node_not_found(node_id))?;
            let brief = self.compile_node_session_brief(ws, node_id)?;
            let image_paths = req
                .attachment_ids
                .iter()
                .map(|id| attachment_path(ws, id))
                .collect::<Result<Vec<_>, _>>()?;
            let launched_here_before = ws.nodes_runtime.get(node_id).is_some_and(|live| {
                live.session_id.is_some() && live.session_agent.as_ref() == Some(node.agent())
            });
            Ok((
                node.agent().clone(),
                node.model().cloned(),
                node.codex_app_listing(),
                node_abs_dir(&ws.repo_root, node.dir()),
                ConversationRecord::of_unit(&node_mellos_dir(&ws.repo_root, node.dir())),
                launched_here_before,
                brief,
                image_paths,
            ))
        })?;

        let agent_unavailable = |err: &dyn std::fmt::Display| {
            ApiError::unprocessable(
                ApiErrorCode::AgentUnavailable,
                err.to_string(),
                json!({ "agent": agent.as_str() }),
            )
        };
        let adapter =
            resolve_adapter(&agent, &self.custom_agents).map_err(|err| agent_unavailable(&err))?;
        let brief_files = adapter
            .standing_brief(brief.as_str(), &self.mellos_bin)
            .map_err(|err| agent_unavailable(&err))?;
        let brief_folder = self.brief_folder(workspace_id, node_id);
        let program_reads_brief = self.write_launch_brief(&brief_folder, &brief_files)?;
        let start_mode = if !fresh_conversation
            && adapter.has_conversation_to_continue(&working_dir, launched_here_before)
        {
            SessionStartMode::ContinueLastInDir
        } else {
            SessionStartMode::Fresh
        };

        let launch_id = generate_non_empty_id("launch");
        let daemon_url =
            LoopbackDaemonUrl::parse(&format!("http://127.0.0.1:{}", self.daemon_port))
                .map_err(|err| ApiError::internal(format!("invalid loopback daemon url: {err}")))?;
        let secret_token = self.issue_agent_token(workspace_id, node_id, &launch_id)?;
        let plan = adapter
            .plan_launch(
                &LaunchRequest {
                    node_id: node_id.clone(),
                    launch_id: launch_id.clone(),
                    working_dir: working_dir.clone(),
                    brief_folder,
                    daemon_url,
                    start_mode,
                    model: model.clone(),
                    private_codex_index: self.private_codex_index(codex_app_listing),
                    mellos_program: self.mellos_bin.clone(),
                },
                secret_token,
            )
            .map_err(|err| {
                self.auth
                    .agent_tokens()
                    .revoke_launch(workspace_id, node_id, &launch_id);
                agent_unavailable(&err)
            })?;

        Ok(PreparedNodeLaunch {
            agent,
            model,
            launch_id,
            plan,
            working_dir,
            start_mode,
            new_conversation_demanded: fresh_conversation,
            conversation,
            program_reads_brief,
            brief: brief.clone(),
            opening: OpeningMessages::of(brief, req, focus_path, image_paths, now),
        })
    }

    /// Makes the token the launch `launch_id` of the unit calls Mellos with.
    fn issue_agent_token(
        &self,
        workspace_id: &WorkspaceId,
        node_id: &NodeId,
        launch_id: &NonEmptyText,
    ) -> Result<SecretEnvVar, ApiError> {
        let raw_token = self
            .auth
            .agent_tokens()
            .issue(AgentPrincipal {
                workspace_id: workspace_id.clone(),
                node_id: node_id.clone(),
                launch_id: launch_id.clone(),
            })
            .map_err(|err| ApiError::internal(format!("failed issuing MELLOS_TOKEN: {err}")))?;
        SecretEnvVar::new("MELLOS_TOKEN", &raw_token)
            .map_err(|err| ApiError::internal(format!("invalid secret env var: {err}")))
    }
    /// Checks whether `launch_id` is still the unit's latest launch and no replacement session
    /// has started since it exited.
    fn is_launch_still_latest_stopped(
        &self,
        workspace_id: &WorkspaceId,
        node_id: &NodeId,
        launch_id: &NonEmptyText,
    ) -> bool {
        self.with_workspace(workspace_id, |ws| {
            Ok(ws.nodes_runtime.get(node_id).is_some_and(|live| {
                live.active_pty_id.is_none() && live.session_id.as_ref() == Some(launch_id)
            }))
        })
        .unwrap_or(false)
    }
}

pub(crate) fn attachment_path(ws: &WorkspaceContext, id: &str) -> Result<NonEmptyText, ApiError> {
    ws.attachments
        .get(id)
        .and_then(|attachment| {
            NonEmptyText::parse(&attachment.file_path.display().to_string()).ok()
        })
        .ok_or_else(|| ApiError::invalid_request(format!("unknown attachment '{id}'")))
}

fn spawn_pty_exit_monitor(
    orchestrator: Arc<Orchestrator>,
    workspace_id: WorkspaceId,
    node_id: NodeId,
    pty_id: PtyId,
    launch_id: NonEmptyText,
    mut exit_rx: tokio::sync::watch::Receiver<Option<PtyExitInfo>>,
) {
    tokio::spawn(async move {
        while exit_rx.borrow().is_none() {
            if exit_rx.changed().await.is_err() {
                return;
            }
        }
        let exit_status = exit_rx.borrow().clone();
        if let Some(status) = &exit_status {
            eprintln!(
                "mellosd: {} session of '{}' ended (exit code {:?}, {})",
                pty_id.as_str(),
                node_id.as_str(),
                status.exit_code,
                status.reason.as_str()
            );
        }
        let crashed = exit_status.is_some_and(|status| status.exit_code.unwrap_or(-1) != 0);
        if crashed && let Some(session) = orchestrator.pty_registry.get(&pty_id) {
            eprintln!(
                "mellosd: last output of {}:\n{}",
                pty_id.as_str(),
                session.replay_snapshot().last_text_lines(30).join("\n")
            );
        }

        let now = now_timestamp_ms();
        let owned_exit = orchestrator
            .with_workspace_mut(&workspace_id, |ws| {
                let Some(live) = ws.nodes_runtime.get_mut(&node_id) else {
                    return Ok(false);
                };
                if live.active_pty_id.as_ref() != Some(&pty_id) {
                    return Ok(false);
                }
                live.active_pty_id = None;
                live.runtime_state = if crashed {
                    NodeRuntimeState::Crashed
                } else {
                    NodeRuntimeState::Dormant
                };
                let _ = orchestrator.persist_node_session(ws, &node_id, now);
                orchestrator
                    .auth
                    .agent_tokens()
                    .revoke_launch(&workspace_id, &node_id, &launch_id);
                if let Some(event) = orchestrator.node_runtime_changed_event(ws, &node_id) {
                    let _ = orchestrator.events.publish(workspace_id.clone(), event);
                }
                Ok(true)
            })
            .unwrap_or(false);

        // Close the mailbox entry only AFTER `live.active_pty_id` has been cleared under the
        // workspace lock, so no reader ever observes `(Working, None)` during process exit.
        orchestrator.terminal_mailboxes.close(&pty_id);
        let _ = orchestrator.pty_registry.remove(&pty_id);

        if owned_exit
            && orchestrator.is_launch_still_latest_stopped(&workspace_id, &node_id, &launch_id)
        {
            orchestrator.tell_senders_agent_ended(&workspace_id, &node_id);
        }
    });
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::fs;
    use std::path::PathBuf;
    use std::time::Duration;

    use mellos_adapters::generic::{CustomAgentRegistry, CustomAgentSpec};
    use mellos_core::data::node::CustomAgentName;

    use super::*;
    use crate::server::{DaemonHandle, DaemonOptions, start_daemon};

    fn shell_agent_spec(name: &str, unix_cmd: &str, windows_cmd: &str) -> CustomAgentSpec {
        let (program, start_args) = if cfg!(windows) {
            (
                PathBuf::from("cmd.exe"),
                vec!["/Q".to_owned(), "/C".to_owned(), windows_cmd.to_owned()],
            )
        } else {
            (
                PathBuf::from("/bin/sh"),
                vec!["-c".to_owned(), unix_cmd.to_owned()],
            )
        };
        CustomAgentSpec {
            name: CustomAgentName::parse(name).expect("valid custom agent name"),
            program,
            start_args,
            continue_args: None,
            extra_env: BTreeMap::new(),
        }
    }

    async fn setup_daemon_with_agent(
        agent_spec: CustomAgentSpec,
    ) -> (tempfile::TempDir, DaemonHandle, WorkspaceId, NodeId) {
        let dir = tempfile::tempdir().expect("tempdir");
        let repo = dir.path().join("repo");
        let data = dir.path().join("data");
        let agent_name = agent_spec.name.as_str().to_owned();

        fs::create_dir_all(repo.join(".mellos")).expect("mellos dir");
        fs::write(
            repo.join(".mellos/project.toml"),
            "schema_version = 1\nname = \"Test\"\n",
        )
        .expect("project.toml");
        fs::write(
            repo.join(".mellos/node.toml"),
            format!(
                "schema_version = 1\nid = \"root\"\ndisplay_name = \"Root\"\nagent = \"{agent_name}\"\n"
            ),
        )
        .expect("node.toml");
        fs::write(repo.join(".mellos/CHARTER.md"), "# Root\n").expect("charter");

        let mut custom_agents = CustomAgentRegistry::empty();
        custom_agents.insert(agent_spec);

        let daemon = start_daemon(DaemonOptions {
            data_dir: Some(data),
            port: 0,
            fallback_ephemeral_port: true,
            write_discovery_file: false,
            custom_agents: Some(custom_agents),
            ..DaemonOptions::default()
        })
        .await
        .expect("start daemon");

        let opened = daemon
            .orchestrator()
            .open_workspace(&repo.display().to_string())
            .expect("open workspace");
        let root_id = NodeId::parse("root").expect("root");
        (dir, daemon, opened.workspace.id, root_id)
    }

    async fn wait_until<F>(mut predicate: F)
    where
        F: FnMut() -> bool,
    {
        let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
        while tokio::time::Instant::now() < deadline {
            if predicate() {
                return;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        assert!(predicate(), "condition was not met before timeout");
    }

    #[tokio::test]
    async fn exit_monitor_evicts_pty_from_registry_on_normal_exit() {
        let (_dir, daemon, ws_id, root_id) =
            setup_daemon_with_agent(shell_agent_spec("exit-ok", "exit 0", "exit /B 0")).await;
        let orch = daemon.orchestrator();

        let resp = orch
            .wake_node(&ws_id, &root_id, &WakeNodeRequest::default())
            .await
            .expect("wake node");
        let pty_id = resp.pty_id;

        wait_until(|| orch.pty_registry().get(&pty_id).is_none()).await;

        assert!(orch.pty_registry().is_empty());
        let (active_pty, state) = orch
            .with_workspace(&ws_id, |ws| {
                let live = ws.nodes_runtime.get(&root_id).expect("live");
                Ok((live.active_pty_id.clone(), live.runtime_state))
            })
            .expect("workspace");
        assert!(active_pty.is_none());
        assert_eq!(state, NodeRuntimeState::Dormant);

        daemon.shutdown().await;
    }

    #[tokio::test]
    async fn exit_monitor_evicts_pty_from_registry_on_crash_exit() {
        let (_dir, daemon, ws_id, root_id) = setup_daemon_with_agent(shell_agent_spec(
            "exit-crash",
            "echo CRASH_OUTPUT_LINE; exit 7",
            "echo CRASH_OUTPUT_LINE& exit /B 7",
        ))
        .await;
        let orch = daemon.orchestrator();

        let resp = orch
            .wake_node(&ws_id, &root_id, &WakeNodeRequest::default())
            .await
            .expect("wake node");
        let pty_id = resp.pty_id;

        wait_until(|| orch.pty_registry().get(&pty_id).is_none()).await;

        assert!(orch.pty_registry().is_empty());
        let (active_pty, state) = orch
            .with_workspace(&ws_id, |ws| {
                let live = ws.nodes_runtime.get(&root_id).expect("live");
                Ok((live.active_pty_id.clone(), live.runtime_state))
            })
            .expect("workspace");
        assert!(active_pty.is_none());
        assert_eq!(state, NodeRuntimeState::Crashed);

        daemon.shutdown().await;
    }

    #[tokio::test]
    async fn commit_spawned_session_rollback_evicts_and_shuts_down_pty() {
        let (_dir, daemon, ws_id, root_id) = setup_daemon_with_agent(shell_agent_spec(
            "long-lived",
            "sleep 30",
            "ping -n 30 127.0.0.1 >nul",
        ))
        .await;
        let orch = daemon.orchestrator();

        // Removing the runtime entry lets `prepare_launch` and `start_prepared_agent` succeed
        // while forcing `commit_spawned_session` to fail and execute its rollback handler.
        orch.with_workspace_mut(&ws_id, |ws| {
            ws.nodes_runtime.remove(&root_id);
            Ok(())
        })
        .expect("remove runtime entry");

        let err = orch
            .spawn_node_pty(
                &ws_id,
                &root_id,
                &WakeNodeRequest::default(),
                true,
                now_timestamp_ms(),
            )
            .await
            .expect_err("commit_spawned_session should fail");
        assert_eq!(err.code, ApiErrorCode::NodeNotFound);
        assert!(
            orch.pty_registry().is_empty(),
            "failed commit rollback must remove spawned PTY from registry"
        );

        daemon.shutdown().await;
    }

    #[tokio::test]
    async fn connected_ws_receives_exit_frame_while_post_exit_ws_gets_not_found() {
        use futures_util::{SinkExt, StreamExt};
        use tokio_tungstenite::connect_async;
        use tokio_tungstenite::tungstenite::{Error as WsError, Message as WsMessage};

        let (_dir, daemon, ws_id, root_id) = setup_daemon_with_agent(shell_agent_spec(
            "exit-on-input",
            "read _line; exit 0",
            "set /p _line=& exit /B 0",
        ))
        .await;
        let orch = daemon.orchestrator();

        let resp = orch
            .wake_node(&ws_id, &root_id, &WakeNodeRequest::default())
            .await
            .expect("wake node");
        let pty_id = resp.pty_id;

        let ticket1 = orch
            .auth()
            .ws_tickets()
            .issue(now_timestamp_ms())
            .expect("ticket1")
            .expose_for_response()
            .to_owned();
        let url1 = format!("{}/ws/pty/{pty_id}?ticket={ticket1}", daemon.ws_base_url());
        let (mut ws, _) = connect_async(&url1).await.expect("connect ws/pty");

        // Wait for ReplayEnd before triggering process exit.
        let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
        loop {
            let msg = tokio::time::timeout_at(deadline, ws.next())
                .await
                .expect("replay timeout")
                .expect("ws open")
                .expect("ws frame");
            if let WsMessage::Text(text) = msg
                && let Ok(val) = serde_json::from_str::<serde_json::Value>(&text)
                && val["type"] == "ReplayEnd"
            {
                break;
            }
        }

        // Trigger normal exit while the WebSocket is connected.
        ws.send(WsMessage::Binary(b"done\r\n".to_vec().into()))
            .await
            .expect("send newline");

        // Connected socket still receives the exit control frame.
        let mut saw_exit_frame = false;
        let exit_deadline = tokio::time::Instant::now() + Duration::from_secs(5);
        while tokio::time::Instant::now() < exit_deadline {
            let Some(Ok(msg)) = tokio::time::timeout_at(exit_deadline, ws.next())
                .await
                .ok()
                .flatten()
            else {
                break;
            };
            if let WsMessage::Text(text) = msg
                && let Ok(val) = serde_json::from_str::<serde_json::Value>(&text)
                && val["type"] == "PtyExited"
            {
                saw_exit_frame = true;
                break;
            }
        }
        assert!(
            saw_exit_frame,
            "connected /ws/pty socket must still receive PtyExited frame"
        );

        wait_until(|| orch.pty_registry().get(&pty_id).is_none()).await;

        // New connections after exit receive 404 PtyNotFound.
        let ticket2 = orch
            .auth()
            .ws_tickets()
            .issue(now_timestamp_ms())
            .expect("ticket2")
            .expose_for_response()
            .to_owned();
        let url2 = format!("{}/ws/pty/{pty_id}?ticket={ticket2}", daemon.ws_base_url());
        let err = connect_async(&url2)
            .await
            .expect_err("post-exit /ws/pty connection should be rejected");
        match err {
            WsError::Http(response) => assert_eq!(response.status().as_u16(), 404),
            other => panic!("expected HTTP 404 PtyNotFound, got {other:?}"),
        }

        let _ = ws.close(None).await;
        daemon.shutdown().await;
    }

    async fn setup_daemon_with_two_units(
        root_spec: CustomAgentSpec,
        child_spec: CustomAgentSpec,
    ) -> (tempfile::TempDir, DaemonHandle, WorkspaceId, NodeId, NodeId) {
        let dir = tempfile::tempdir().expect("tempdir");
        let repo = dir.path().join("repo");
        let data = dir.path().join("data");
        let root_agent = root_spec.name.as_str().to_owned();
        let child_agent = child_spec.name.as_str().to_owned();

        fs::create_dir_all(repo.join(".mellos")).expect("root mellos dir");
        fs::create_dir_all(repo.join("child/.mellos")).expect("child mellos dir");
        fs::write(
            repo.join(".mellos/project.toml"),
            "schema_version = 1\nname = \"Test\"\n",
        )
        .expect("project.toml");
        fs::write(
            repo.join(".mellos/node.toml"),
            format!(
                "schema_version = 1\nid = \"root\"\ndisplay_name = \"Root\"\nagent = \"{root_agent}\"\n"
            ),
        )
        .expect("root node.toml");
        fs::write(repo.join(".mellos/CHARTER.md"), "# Root\n").expect("root charter");
        fs::write(
            repo.join("child/.mellos/node.toml"),
            format!(
                "schema_version = 1\nid = \"child\"\ndisplay_name = \"Child\"\nagent = \"{child_agent}\"\n"
            ),
        )
        .expect("child node.toml");
        fs::write(repo.join("child/.mellos/CHARTER.md"), "# Child\n").expect("child charter");

        let mut custom_agents = CustomAgentRegistry::empty();
        custom_agents.insert(root_spec);
        custom_agents.insert(child_spec);

        let daemon = start_daemon(DaemonOptions {
            data_dir: Some(data),
            port: 0,
            fallback_ephemeral_port: true,
            write_discovery_file: false,
            custom_agents: Some(custom_agents),
            ..DaemonOptions::default()
        })
        .await
        .expect("start daemon");

        let opened = daemon
            .orchestrator()
            .open_workspace(&repo.display().to_string())
            .expect("open workspace");
        let root_id = NodeId::parse("root").expect("root");
        let child_id = NodeId::parse("child").expect("child");
        (dir, daemon, opened.workspace.id, root_id, child_id)
    }

    #[tokio::test]
    #[allow(clippy::too_many_lines)]
    async fn interleaved_exit_and_relaunch_preserves_token_and_orders_events() {
        use crate::events::ServerEvent;

        let scratch = tempfile::tempdir().expect("scratch tempdir");
        let token_file = scratch.path().join("latest_token.txt");
        let exit_flag = scratch.path().join("crash_once.flag");
        fs::write(&exit_flag, "1").expect("write crash flag");

        let unix_cmd = format!(
            "printf '%s' \"$MELLOS_TOKEN\" > '{token}'; if [ -f '{flag}' ]; then rm -f '{flag}'; exit 7; else sleep 30; fi",
            token = token_file.display(),
            flag = exit_flag.display(),
        );
        let windows_cmd = format!(
            "echo|set /p=\"%MELLOS_TOKEN%\" > \"{token}\" & if exist \"{flag}\" (del \"{flag}\" & exit /B 7) else (ping -n 30 127.0.0.1 >nul)",
            token = token_file.display(),
            flag = exit_flag.display(),
        );

        let (_dir, daemon, ws_id, root_id) =
            setup_daemon_with_agent(shell_agent_spec("crash-then-stay", &unix_cmd, &windows_cmd))
                .await;
        let orch = daemon.orchestrator();
        let mut events_rx = orch.events().subscribe();

        // First launch crashes immediately; wait until active_pty_id clears and relaunch right away.
        let first = orch
            .wake_node(&ws_id, &root_id, &WakeNodeRequest::default())
            .await
            .expect("first wake");
        let first_launch_id = first.session_id.expect("first launch id");

        wait_until(|| {
            orch.with_workspace(&ws_id, |ws| {
                Ok(ws
                    .nodes_runtime
                    .get(&root_id)
                    .is_some_and(|live| live.active_pty_id.is_none()))
            })
            .unwrap_or(false)
        })
        .await;

        let second = orch
            .wake_node_to_the_end(
                &ws_id,
                &root_id,
                &WakeNodeRequest::default(),
                ExistingSession::KeepRunning,
            )
            .await
            .expect("replacement wake");
        let second_launch_id = second.session_id.expect("second launch id");
        assert_ne!(first_launch_id, second_launch_id);

        // Wait for the replacement process to write its MELLOS_TOKEN and ensure the first PTY is evicted.
        wait_until(|| {
            orch.pty_registry().get(&first.pty_id).is_none()
                && fs::read_to_string(&token_file)
                    .ok()
                    .and_then(|tok| orch.auth().agent_tokens().authenticate(tok.trim()))
                    .is_some_and(|p| p.launch_id == second_launch_id)
        })
        .await;

        let replacement_token = fs::read_to_string(&token_file)
            .expect("read replacement token")
            .trim()
            .to_owned();

        // Verify the replacement MELLOS_TOKEN authenticates on a real daemon agent HTTP route.
        let client = reqwest::Client::new();
        let status_resp = client
            .post(format!("{}/api/v1/agent/tool/get_tree", daemon.base_url()))
            .header("Authorization", format!("Bearer {replacement_token}"))
            .json(&json!({}))
            .send()
            .await
            .expect("call agent get_tree API");
        assert_eq!(
            status_resp.status(),
            reqwest::StatusCode::OK,
            "replacement agent token must stay valid for daemon API calls"
        );

        // Drain events and verify Crashed for the first launch precedes Working for the replacement.
        let mut transitions: Vec<(u64, Option<NonEmptyText>, NodeRuntimeState)> = Vec::new();
        while let Ok(env) = events_rx.try_recv() {
            if let ServerEvent::NodeRuntimeChanged { node_id, runtime } = env.event
                && node_id == root_id
            {
                transitions.push((env.seq, runtime.session_id, runtime.runtime_state));
            }
        }
        let crashed_idx = transitions
            .iter()
            .position(|(_, sid, state)| {
                sid.as_ref() == Some(&first_launch_id) && *state == NodeRuntimeState::Crashed
            })
            .expect("must emit Crashed for first launch");
        let replacement_working_idx = transitions
            .iter()
            .position(|(_, sid, state)| {
                sid.as_ref() == Some(&second_launch_id) && *state == NodeRuntimeState::Working
            })
            .expect("must emit Working for replacement launch");
        assert!(
            crashed_idx < replacement_working_idx,
            "Crashed event must strictly precede replacement Working event: {transitions:?}"
        );
        assert!(
            transitions[crashed_idx].0 < transitions[replacement_working_idx].0,
            "Crashed event seq must be strictly lower than replacement Working seq"
        );
        assert!(
            !transitions[replacement_working_idx + 1..]
                .iter()
                .any(|(_, _, state)| matches!(
                    state,
                    NodeRuntimeState::Crashed | NodeRuntimeState::Dormant
                )),
            "no stale Crashed/Dormant event may appear after replacement Working: {transitions:?}"
        );

        daemon.shutdown().await;
    }

    #[tokio::test]
    #[allow(clippy::too_many_lines)]
    async fn delayed_exit_monitor_does_not_revoke_token_overwrite_state_or_notify_senders() {
        use mellos_core::data::identity::{Envelope, Sender};
        use mellos_pty::protocol::PtyExitReason;

        use crate::events::ServerEvent;

        let (_dir, daemon, ws_id, root_id, child_id) = setup_daemon_with_two_units(
            shell_agent_spec("stay-root", "sleep 30", "ping -n 30 127.0.0.1 >nul"),
            shell_agent_spec("stay-child", "sleep 30", "ping -n 30 127.0.0.1 >nul"),
        )
        .await;
        let orch = daemon.orchestrator();

        let root_resp = orch
            .wake_node(&ws_id, &root_id, &WakeNodeRequest::default())
            .await
            .expect("wake root");

        let child_resp = orch
            .wake_node(&ws_id, &child_id, &WakeNodeRequest::default())
            .await
            .expect("wake child");
        let active_launch_id = child_resp.session_id.expect("child launch id");

        // Drain any initial messages (including the subordinate startup notice) on root.
        if let Some(rx) = orch.terminal_mailboxes.collect(&root_resp.pty_id) {
            let _ = rx.await;
        }

        // Issue a known token for the active child launch so we can assert it stays valid.
        let active_token = orch
            .auth()
            .agent_tokens()
            .issue(AgentPrincipal {
                workspace_id: ws_id.clone(),
                node_id: child_id.clone(),
                launch_id: active_launch_id.clone(),
            })
            .expect("issue active token");

        // Place an unread message from `root` in `child`'s stored inbox.
        let envelope = Envelope {
            sender: Sender::Superior(root_id.clone()),
            body: NonEmptyText::parse("please inspect this").expect("body"),
            image_attachments: Vec::new(),
            created_at: now_timestamp_ms(),
        };
        orch.queue_for(&ws_id, &child_id, &envelope, None)
            .expect("queue unread message for child");

        let mut events_rx = orch.events().subscribe();

        // Spawn a delayed exit monitor for an older, replaced PTY & launch_id.
        let stale_pty_id = PtyId::parse("pty_stale_old_launch").expect("stale pty id");
        let stale_launch_id = NonEmptyText::parse("launch_stale_old").expect("stale launch id");
        let (exit_tx, exit_rx) = tokio::sync::watch::channel(None);
        spawn_pty_exit_monitor(
            Arc::clone(orch),
            ws_id.clone(),
            child_id.clone(),
            stale_pty_id,
            stale_launch_id.clone(),
            exit_rx,
        );
        exit_tx
            .send(Some(PtyExitInfo {
                exit_code: Some(1),
                reason: PtyExitReason::ProcessExited,
                signal: None,
            }))
            .expect("send delayed exit");
        tokio::time::sleep(Duration::from_millis(100)).await;

        // Replacement launch token must still authenticate.
        let principal = orch
            .auth()
            .agent_tokens()
            .authenticate(&active_token)
            .expect("active launch token must not be revoked by delayed exit monitor");
        assert_eq!(principal.launch_id, active_launch_id);

        // Runtime state must still be Working on the active PTY.
        let (active_pty, state) = orch
            .with_workspace(&ws_id, |ws| {
                let live = ws.nodes_runtime.get(&child_id).expect("child live");
                Ok((live.active_pty_id.clone(), live.runtime_state))
            })
            .expect("workspace");
        assert_eq!(active_pty, Some(child_resp.pty_id.clone()));
        assert_eq!(state, NodeRuntimeState::Working);

        // No stale Crashed/Dormant NodeRuntimeChanged event was emitted for child.
        while let Ok(env) = events_rx.try_recv() {
            if let ServerEvent::NodeRuntimeChanged { node_id, runtime } = env.event
                && node_id == child_id
            {
                assert_eq!(
                    runtime.runtime_state,
                    NodeRuntimeState::Working,
                    "delayed exit monitor must not publish Crashed/Dormant for replaced launch"
                );
                assert_eq!(
                    runtime.session_id.as_ref(),
                    Some(&active_launch_id),
                    "delayed exit monitor must not publish stale launch_id"
                );
            }
        }

        // Sender (`root`) must NOT have received a false termination notice.
        let root_notices = orch
            .terminal_mailboxes
            .collect(&root_resp.pty_id)
            .expect("root mailbox")
            .await
            .expect("collect root notices");
        assert!(
            root_notices.is_empty(),
            "sender must not receive false termination notice for replaced launch: {root_notices:?}"
        );

        // Also verify the guard helper rejects a superseded launch even when stopped.
        assert!(!orch.is_launch_still_latest_stopped(&ws_id, &child_id, &stale_launch_id));
        assert!(!orch.is_launch_still_latest_stopped(&ws_id, &child_id, &active_launch_id));
        daemon.shutdown().await;
    }

    #[tokio::test]
    async fn exit_monitor_notifies_sender_when_unit_genuinely_ends_without_replacement() {
        use mellos_core::data::identity::{Envelope, Sender};

        let (_dir, daemon, ws_id, root_id, child_id) = setup_daemon_with_two_units(
            shell_agent_spec("stay-root", "sleep 30", "ping -n 30 127.0.0.1 >nul"),
            shell_agent_spec(
                "exit-child",
                "sleep 0.2; exit 1",
                "ping -n 2 127.0.0.1 >nul & exit /B 1",
            ),
        )
        .await;
        let orch = daemon.orchestrator();

        let root_resp = orch
            .wake_node(&ws_id, &root_id, &WakeNodeRequest::default())
            .await
            .expect("wake root");
        if let Some(rx) = orch.terminal_mailboxes.collect(&root_resp.pty_id) {
            let _ = rx.await;
        }

        let child_resp = orch
            .wake_node(&ws_id, &child_id, &WakeNodeRequest::default())
            .await
            .expect("wake child");

        // Queue an unread message from `root` to `child` before `child` exits.
        let envelope = Envelope {
            sender: Sender::Superior(root_id.clone()),
            body: NonEmptyText::parse("unread work item").expect("body"),
            image_attachments: Vec::new(),
            created_at: now_timestamp_ms(),
        };
        orch.queue_for(&ws_id, &child_id, &envelope, None)
            .expect("queue unread message for child");

        wait_until(|| orch.pty_registry().get(&child_resp.pty_id).is_none()).await;
        wait_until(|| {
            orch.terminal_mailboxes
                .status(&root_resp.pty_id)
                .queued_messages
                > 0
        })
        .await;

        let notices = orch
            .terminal_mailboxes
            .collect(&root_resp.pty_id)
            .expect("root mailbox")
            .await
            .expect("collect root notices");
        assert!(
            notices
                .iter()
                .any(|m| m.rendered.contains("ended before it read your message")),
            "sender should be notified when recipient genuinely exits without replacement: {notices:?}"
        );

        daemon.shutdown().await;
    }
}
