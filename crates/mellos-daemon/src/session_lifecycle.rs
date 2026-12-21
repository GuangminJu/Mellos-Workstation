use std::fs;
use std::path::PathBuf;
use std::sync::Arc;

use mellos_adapters::adapter::{
    LaunchPlan, LaunchRequest, LoopbackDaemonUrl, SecretEnvVar, SessionStartMode, resolve_adapter,
};
use mellos_core::data::identity::{Envelope, Sender};
use mellos_core::data::node::{AgentKind, CodexAppListing, NodeId};
use mellos_core::data::paths::RelDirPath;
use mellos_core::data::runtime::NodeRuntimeState;
use mellos_core::data::text::NonEmptyText;
use mellos_core::data::timestamp::TimestampMs;
use mellos_core::rules::charter_compiler::{BriefInput, compile_session_brief};
use mellos_pty::protocol::{PtyExitInfo, PtyId};
use mellos_store::workspaces::WorkspaceId;
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::agent_start::{OpeningMessages, StartedAgent};
use crate::api_error::{ApiError, ApiErrorCode};
use crate::id_gen::{generate_non_empty_id, now_timestamp_ms};
use crate::orchestrator::{Orchestrator, WorkspaceContext, node_not_found};
use crate::runtime_files::atomic_write_bytes;
use crate::security::AgentPrincipal;
use crate::terminal_delivery::{MessageOrigin, QueuedTerminalMessage, TerminalDeliveryStatus};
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

struct PreparedNodeLaunch {
    agent: AgentKind,
    launch_id: NonEmptyText,
    plan: LaunchPlan,
    working_dir: PathBuf,
    start_mode: SessionStartMode,
    new_conversation_demanded: bool,
    conversation: ConversationRecord,
    emergency_brake_active: bool,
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
        let orchestrator = Arc::clone(self);
        let (workspace_id, node_id, req) = (workspace_id.clone(), node_id.clone(), req.clone());
        tokio::spawn(async move {
            orchestrator
                .wake_node_to_the_end(&workspace_id, &node_id, &req)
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
    ) -> Result<WakeNodeResponse, ApiError> {
        let _starting = self.starting.lock().await;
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
                !req.force_fresh_session
                    && self
                        .pty_registry
                        .get(pty_id)
                        .is_some_and(|session| session.is_alive())
            });
            Ok(alive_pty.map(|pty_id| WakeNodeResponse {
                node_id: node_id.clone(),
                pty_id,
                session_id: live.session_id.clone(),
                agent: node.agent().clone(),
                runtime_state: live.runtime_state,
            }))
        })?;
        if let Some(running) = running {
            return Ok(running);
        }

        self.stop_node_session(workspace_id, node_id, now)?;
        self.spawn_node_pty(workspace_id, node_id, req, now).await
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

    /// Queues `envelope` for the unit's live agent; returns the id of its terminal, or `None`
    /// when the unit has no live agent.
    pub(crate) fn deliver_envelope_to_live_pty(
        &self,
        workspace_id: &WorkspaceId,
        node_id: &NodeId,
        envelope: &Envelope,
    ) -> Option<PtyId> {
        let pty_id = self
            .with_workspace(workspace_id, |ws| {
                Ok(ws
                    .nodes_runtime
                    .get(node_id)
                    .and_then(|live| live.active_pty_id.clone()))
            })
            .ok()
            .flatten()?;
        self.terminal_mailboxes
            .post(
                &pty_id,
                envelope.format_rendered(),
                (&envelope.sender).into(),
            )
            .then_some(pty_id)
    }

    /// Tells the unit that sent `message` that `recipient`'s agent ended before reading it. What
    /// the BOSS and Mellos said is only logged: the BOSS sees the ended terminal.
    fn return_undelivered(
        &self,
        workspace_id: &WorkspaceId,
        recipient: &NodeId,
        message: &QueuedTerminalMessage,
        now: TimestampMs,
    ) {
        let MessageOrigin::Unit(sender) = &message.origin else {
            eprintln!("mellosd: a message to '{recipient}' was not delivered: its agent ended");
            return;
        };
        let notice = Envelope {
            sender: Sender::Mellos,
            body: NonEmptyText::parse(&format!(
                "Your message to unit `{recipient}` was NOT delivered: its agent ended before \
                 reading it. Send it again when the unit can run. The message was:\n\n{}",
                message.rendered
            ))
            .expect("the notice is not empty"),
            image_attachments: Vec::new(),
            created_at: now,
        };
        if self
            .deliver_envelope_to_live_pty(workspace_id, sender, &notice)
            .is_none()
        {
            eprintln!(
                "mellosd: a message from '{sender}' to '{recipient}' was not delivered, and \
                 '{sender}' is not running to be told"
            );
        }
    }

    /// Ends the unit's agent process, if it has one, and leaves the unit dormant.
    fn stop_node_session(
        &self,
        workspace_id: &WorkspaceId,
        node_id: &NodeId,
        now: TimestampMs,
    ) -> Result<(), ApiError> {
        let stopped = self.with_workspace_mut(workspace_id, |ws| {
            let Some(pty_id) = ws
                .nodes_runtime
                .get_mut(node_id)
                .and_then(|live| live.active_pty_id.take())
            else {
                return Ok(None);
            };
            if let Some(live) = ws.nodes_runtime.get_mut(node_id) {
                live.runtime_state = NodeRuntimeState::Dormant;
            }
            self.persist_node_session(ws, node_id, now)?;
            Ok(Some((pty_id, self.node_runtime_changed_event(ws, node_id))))
        })?;
        if let Some((pty_id, event)) = stopped {
            self.auth.agent_tokens().revoke_node(workspace_id, node_id);
            let _ = self.pty_registry.shutdown_session(&pty_id);
            if let Some(event) = event {
                let _ = self.events.publish(workspace_id.clone(), event);
            }
        }
        Ok(())
    }

    async fn spawn_node_pty(
        self: &Arc<Self>,
        workspace_id: &WorkspaceId,
        node_id: &NodeId,
        req: &WakeNodeRequest,
        now: TimestampMs,
    ) -> Result<WakeNodeResponse, ApiError> {
        let prep = self.prepare_launch(workspace_id, node_id, req, now)?;
        let on_status_change = {
            let orchestrator = Arc::clone(self);
            let workspace_id = workspace_id.clone();
            let node_id = node_id.clone();
            move |_: TerminalDeliveryStatus| {
                orchestrator.publish_node_runtime_changed(&workspace_id, &node_id);
            }
        };
        let started = match prep.plan {
            LaunchPlan::Terminal(launch) => self.start_in_terminal(
                &launch,
                prep.emergency_brake_active,
                prep.opening,
                on_status_change,
            ),
            LaunchPlan::CodexAppServer(launch) => {
                let which = prep
                    .conversation
                    .thread_to_open(prep.start_mode, prep.new_conversation_demanded);
                match which {
                    Ok(which) => {
                        self.start_behind_codex_server(
                            *launch,
                            UnitConversation {
                                working_dir: prep.working_dir,
                                which,
                                record: prep.conversation,
                            },
                            prep.emergency_brake_active,
                            prep.opening,
                            on_status_change,
                        )
                        .await
                    }
                    Err(reason) => Err(reason),
                }
            }
        };
        let StartedAgent {
            terminal: session,
            awaits_start,
            undelivered,
        } = started.map_err(|reason| {
            self.auth.agent_tokens().revoke_node(workspace_id, node_id);
            ApiError::unprocessable(
                ApiErrorCode::AgentUnavailable,
                format!("failed starting agent '{}': {reason}", prep.agent),
                json!({ "agent": prep.agent.as_str(), "node_id": node_id.as_str() }),
            )
        })?;
        let pty_id = session.id().clone();

        let runtime_event = self.with_workspace_mut(workspace_id, |ws| {
            let live = ws
                .nodes_runtime
                .get_mut(node_id)
                .ok_or_else(|| node_not_found(node_id))?;
            live.active_pty_id = Some(pty_id.clone());
            live.session_id = Some(prep.launch_id.clone());
            live.session_agent = Some(prep.agent.clone());
            live.runtime_state = NodeRuntimeState::Working;
            self.persist_node_session(ws, node_id, now)?;
            Ok(self.node_runtime_changed_event(ws, node_id))
        })?;
        if let Some(event) = runtime_event {
            let _ = self.events.publish(workspace_id.clone(), event);
        }
        spawn_pty_exit_monitor(
            Arc::clone(self),
            workspace_id.clone(),
            node_id.clone(),
            pty_id.clone(),
            session.watch_exit(),
            undelivered,
        );
        if awaits_start {
            self.ask_superior_to_start(workspace_id, node_id);
        }

        Ok(WakeNodeResponse {
            node_id: node_id.clone(),
            pty_id,
            session_id: Some(prep.launch_id),
            agent: prep.agent,
            runtime_state: NodeRuntimeState::Working,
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

    /// Keeps the unit's brief in Mellos's own data folder, outside the project.
    fn write_brief_file(
        &self,
        workspace_id: &WorkspaceId,
        node_id: &NodeId,
        brief: &NonEmptyText,
    ) -> Result<PathBuf, ApiError> {
        let brief_file = self
            .paths
            .data_dir
            .join("briefs")
            .join(workspace_id.as_str())
            .join(format!("{}.md", node_id.as_str().replace('/', "--")));
        if fs::read(&brief_file).ok().as_deref() != Some(brief.as_str().as_bytes()) {
            atomic_write_bytes(&brief_file, brief.as_str().as_bytes())
                .map_err(|err| ApiError::internal(format!("cannot write the brief: {err}")))?;
        }
        Ok(brief_file)
    }

    fn prepare_launch(
        &self,
        workspace_id: &WorkspaceId,
        node_id: &NodeId,
        req: &WakeNodeRequest,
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
            codex_app_listing,
            working_dir,
            conversation,
            launched_here_before,
            emergency_brake_active,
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
                node.codex_app_listing(),
                node_abs_dir(&ws.repo_root, node.dir()),
                ConversationRecord::of_unit(&node_mellos_dir(&ws.repo_root, node.dir())),
                launched_here_before,
                ws.emergency_brake_active,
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
        let brief_file = self.write_brief_file(workspace_id, node_id, &brief)?;
        let start_mode = if !req.force_fresh_session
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
                    brief_file,
                    daemon_url,
                    start_mode,
                    private_codex_index: self.private_codex_index(codex_app_listing),
                    mellos_program: self.mellos_bin.clone(),
                },
                secret_token,
            )
            .map_err(|err| agent_unavailable(&err))?;

        Ok(PreparedNodeLaunch {
            agent,
            launch_id,
            plan,
            working_dir,
            start_mode,
            new_conversation_demanded: req.force_fresh_session,
            conversation,
            emergency_brake_active,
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

    fn compile_node_session_brief(
        &self,
        ws: &WorkspaceContext,
        node_id: &NodeId,
    ) -> Result<NonEmptyText, ApiError> {
        let superior_charters = ws
            .config
            .topology
            .ancestors_of(node_id)
            .into_iter()
            .filter_map(|superior| {
                let charter = ws.config.charters.get(&superior)?.clone();
                Some((superior, charter))
            })
            .collect();
        let brief = compile_session_brief(
            &ws.config.topology,
            &BriefInput {
                project_name: ws.config.project.name.clone(),
                node_id: node_id.clone(),
                node_charter: ws.config.charters.get(node_id).cloned(),
                node_instructions: ws.config.instructions.get(node_id).cloned(),
                superior_charters,
                mellos_command: format!("\"{}\"", self.mellos_bin.display()),
                boss_language: self.boss_language(),
            },
        )
        .map_err(|err| ApiError::internal(format!("session brief failed: {err}")))?;
        NonEmptyText::parse(&brief)
            .map_err(|err| ApiError::internal(format!("session brief is empty: {err}")))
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
    mut exit_rx: tokio::sync::watch::Receiver<Option<PtyExitInfo>>,
    undelivered: tokio::task::JoinHandle<Vec<QueuedTerminalMessage>>,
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
        let event = orchestrator
            .with_workspace_mut(&workspace_id, |ws| {
                let Some(live) = ws.nodes_runtime.get_mut(&node_id) else {
                    return Ok(None);
                };
                if live.active_pty_id.as_ref() != Some(&pty_id) {
                    return Ok(None);
                }
                live.active_pty_id = None;
                live.runtime_state = if crashed {
                    NodeRuntimeState::Crashed
                } else {
                    NodeRuntimeState::Dormant
                };
                let _ = orchestrator.persist_node_session(ws, &node_id, now);
                Ok(orchestrator.node_runtime_changed_event(ws, &node_id))
            })
            .ok()
            .flatten();

        if let Some(event) = event {
            orchestrator
                .auth
                .agent_tokens()
                .revoke_node(&workspace_id, &node_id);
            let _ = orchestrator.events.publish(workspace_id.clone(), event);
        }
        for message in undelivered.await.unwrap_or_default() {
            orchestrator.return_undelivered(&workspace_id, &node_id, &message, now);
        }
    });
}
