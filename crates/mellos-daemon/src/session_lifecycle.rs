use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use mellos_adapters::adapter::{
    LaunchRequest, LaunchSpec, LoopbackDaemonUrl, SecretEnvVar, SessionStartMode, resolve_adapter,
};
use mellos_core::data::boss_profile::BossProfile;
use mellos_core::data::identity::{Envelope, Sender};
use mellos_core::data::node::{AgentKind, NodeId};
use mellos_core::data::paths::RelDirPath;
use mellos_core::data::project::WakePolicy;
use mellos_core::data::runtime::NodeRuntimeState;
use mellos_core::data::text::NonEmptyText;
use mellos_core::data::timestamp::TimestampMs;
use mellos_core::rules::charter_compiler::{BriefInput, compile_session_brief};
use mellos_pty::protocol::{PtyExitInfo, PtyId};
use mellos_pty::spawn::{SecretEnvEntry, SpawnSpec};
use mellos_store::workspaces::WorkspaceId;
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::api_error::{ApiError, ApiErrorCode};
use crate::id_gen::{generate_non_empty_id, now_timestamp_ms};
use crate::orchestrator::{Orchestrator, WorkspaceContext, node_not_found};
use crate::runtime_files::DAEMON_PRIVATE_ENV;
use crate::security::AgentPrincipal;
use crate::terminal_delivery::QueuedTerminalMessage;
use crate::workspace_loader::node_abs_dir;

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
    pub evicted_node_id: Option<NodeId>,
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
    launch_spec: LaunchSpec,
    /// Hold every message until the BOSS has pressed a key in the new terminal.
    awaits_boss_key: bool,
    emergency_brake_active: bool,
    first_messages: Vec<QueuedTerminalMessage>,
}

impl Orchestrator {
    /// Starts the unit's agent, or answers with its terminal when the agent already runs.
    pub fn wake_node(
        self: &Arc<Self>,
        workspace_id: &WorkspaceId,
        node_id: &NodeId,
        req: &WakeNodeRequest,
    ) -> Result<WakeNodeResponse, ApiError> {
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
            Ok(alive_pty.map(|pty_id| {
                live.last_active_at = now;
                WakeNodeResponse {
                    node_id: node_id.clone(),
                    pty_id,
                    session_id: live.session_id.clone(),
                    agent: node.agent().clone(),
                    runtime_state: live.runtime_state,
                    evicted_node_id: None,
                }
            }))
        })?;
        if let Some(running) = running {
            return Ok(running);
        }

        self.stop_node_session(workspace_id, node_id, now)?;
        let evicted_node_id = self.enforce_concurrency_cap(workspace_id, node_id, now)?;
        self.spawn_node_pty(workspace_id, node_id, req, evicted_node_id, now)
    }

    /// Starts the unit's agent when it is not running, so that a message about to be addressed
    /// to it has someone to read it.
    pub(crate) fn ensure_node_awake(
        self: &Arc<Self>,
        workspace_id: &WorkspaceId,
        node_id: &NodeId,
    ) -> Result<(), ApiError> {
        self.wake_node(workspace_id, node_id, &WakeNodeRequest::default())
            .map(|_| ())
    }

    /// Queues `envelope` for typing into the unit's live terminal; returns that terminal's id,
    /// or `None` when the unit has no live terminal.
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
        let passes_emergency_stop = matches!(envelope.sender, Sender::Boss { .. } | Sender::Mellos);
        self.terminal_mailboxes
            .post(&pty_id, envelope.format_rendered(), passes_emergency_stop)
            .then_some(pty_id)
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

    /// Makes room for `waking_node` under `max_active_agents`: refuses when the policy says so,
    /// otherwise stops the agent that has been idle longest and returns its unit.
    fn enforce_concurrency_cap(
        &self,
        workspace_id: &WorkspaceId,
        waking_node: &NodeId,
        now: TimestampMs,
    ) -> Result<Option<NodeId>, ApiError> {
        let victim = self.with_workspace(workspace_id, |ws| {
            let cap = usize::from(ws.config.project.concurrency.max_active_agents.get());
            let running: Vec<(&NodeId, TimestampMs)> = ws
                .nodes_runtime
                .iter()
                .filter(|(node_id, live)| *node_id != waking_node && live.active_pty_id.is_some())
                .map(|(node_id, live)| (node_id, live.last_active_at))
                .collect();
            if running.len() < cap {
                return Ok(None);
            }
            match ws.config.project.concurrency.wake_policy {
                WakePolicy::RejectWhenFull => Err(ApiError::conflict(
                    ApiErrorCode::ConcurrencyCapReached,
                    format!("{cap} agents are running, which is the workspace's limit"),
                    json!({ "max_active_agents": cap, "active_count": running.len() }),
                )),
                WakePolicy::LruEvict | WakePolicy::OnDemand | WakePolicy::Queue => Ok(running
                    .into_iter()
                    .min_by_key(|(_, last_active_at)| last_active_at.as_epoch_ms())
                    .map(|(node_id, _)| node_id.clone())),
            }
        })?;
        if let Some(evicted) = &victim {
            self.stop_node_session(workspace_id, evicted, now)?;
        }
        Ok(victim)
    }

    fn spawn_node_pty(
        self: &Arc<Self>,
        workspace_id: &WorkspaceId,
        node_id: &NodeId,
        req: &WakeNodeRequest,
        evicted_node_id: Option<NodeId>,
        now: TimestampMs,
    ) -> Result<WakeNodeResponse, ApiError> {
        let mut prep = self.prepare_launch(workspace_id, node_id, req, now)?;
        let spawn_spec = build_spawn_spec(&prep.launch_spec, &self.mellos_bin)?;

        let session = self
            .pty_registry
            .spawn_session(&spawn_spec)
            .map_err(|err| {
                self.auth.agent_tokens().revoke_node(workspace_id, node_id);
                ApiError::unprocessable(
                    ApiErrorCode::AgentUnavailable,
                    format!("failed starting agent '{}': {err}", prep.agent),
                    json!({ "agent": prep.agent.as_str(), "node_id": node_id.as_str() }),
                )
            })?;

        let pty_id = session.id().clone();
        let cb_orch = Arc::clone(self);
        let cb_ws = workspace_id.clone();
        let cb_node = node_id.clone();
        self.terminal_mailboxes.open(
            Arc::clone(&session),
            prep.awaits_boss_key,
            prep.emergency_brake_active,
            std::mem::take(&mut prep.first_messages),
            move |_| {
                cb_orch.publish_node_runtime_changed(&cb_ws, &cb_node);
            },
        );

        let runtime_event = self.with_workspace_mut(workspace_id, |ws| {
            let live = ws
                .nodes_runtime
                .get_mut(node_id)
                .ok_or_else(|| node_not_found(node_id))?;
            live.active_pty_id = Some(pty_id.clone());
            live.session_id = Some(prep.launch_id.clone());
            live.session_agent = Some(prep.agent.clone());
            live.runtime_state = NodeRuntimeState::Working;
            live.last_active_at = now;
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
        );

        Ok(WakeNodeResponse {
            node_id: node_id.clone(),
            pty_id,
            session_id: Some(prep.launch_id),
            agent: prep.agent,
            runtime_state: NodeRuntimeState::Working,
            evicted_node_id,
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

        let (agent, working_dir, continues, emergency_brake_active, first_messages) = self
            .with_workspace(workspace_id, |ws| {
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
                let continues = !req.force_fresh_session
                    && ws.nodes_runtime.get(node_id).is_some_and(|live| {
                        live.session_id.is_some()
                            && live.session_agent.as_ref() == Some(node.agent())
                    });
                Ok((
                    node.agent().clone(),
                    node_abs_dir(&ws.repo_root, node.dir()),
                    continues,
                    ws.emergency_brake_active,
                    session_opening_messages(
                        brief,
                        req.initial_prompt.as_deref(),
                        focus_path,
                        image_paths,
                        now,
                    ),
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
        let caps = adapter.capabilities();
        let start_mode = if continues && caps.continue_last_in_dir {
            SessionStartMode::ContinueLastInDir
        } else {
            SessionStartMode::Fresh
        };
        // An injected Enter would pick the default of a choice screen in front of the prompt;
        // a continued session in the same directory has none.
        let awaits_boss_key = start_mode == SessionStartMode::Fresh
            && !adapter.fresh_session_starts_at_prompt(&working_dir);

        let launch_id = generate_non_empty_id("launch");
        let daemon_url =
            LoopbackDaemonUrl::parse(&format!("http://127.0.0.1:{}", self.daemon_port))
                .map_err(|err| ApiError::internal(format!("invalid loopback daemon url: {err}")))?;
        let raw_token = self
            .auth
            .agent_tokens()
            .issue(AgentPrincipal {
                workspace_id: workspace_id.clone(),
                node_id: node_id.clone(),
                launch_id: launch_id.clone(),
            })
            .map_err(|err| ApiError::internal(format!("failed issuing MELLOS_TOKEN: {err}")))?;
        let secret_token = SecretEnvVar::new("MELLOS_TOKEN", &raw_token)
            .map_err(|err| ApiError::internal(format!("invalid secret env var: {err}")))?;
        let launch_spec = adapter
            .build_interactive_launch(
                &LaunchRequest {
                    node_id: node_id.clone(),
                    launch_id: launch_id.clone(),
                    working_dir,
                    daemon_url,
                    start_mode,
                },
                secret_token,
            )
            .map_err(|err| agent_unavailable(&err))?;

        Ok(PreparedNodeLaunch {
            agent,
            launch_id,
            launch_spec,
            awaits_boss_key,
            emergency_brake_active,
            first_messages,
        })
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
                superior_charters,
                mellos_command: format!("\"{}\"", self.mellos_bin.display()),
                boss: BossProfile {
                    language: self.boss_language(),
                    familiarity: ws.boss_familiarity,
                },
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

/// The search path for an agent's shell: the daemon's own, led by the directory holding
/// `mellos`, so the bare command `mellos` runs wherever the agent learned of it. `None` when
/// `mellos_bin` names no directory.
fn search_path_with_mellos(mellos_bin: &Path, inherited: Option<OsString>) -> Option<String> {
    let dir = mellos_bin.parent().filter(|dir| dir.is_absolute())?;
    let rest = inherited.unwrap_or_default();
    let joined = std::env::join_paths(
        std::iter::once(dir.to_path_buf()).chain(std::env::split_paths(&rest)),
    )
    .ok()?;
    joined.into_string().ok()
}

fn build_spawn_spec(launch: &LaunchSpec, mellos_bin: &Path) -> Result<SpawnSpec, ApiError> {
    let mut spawn_spec = SpawnSpec::new(&launch.program.display().to_string())
        .map_err(|err| ApiError::internal(format!("invalid spawn program: {err}")))?
        .with_args(launch.args.clone())
        .with_cwd(PathBuf::from(&launch.working_dir));
    for key in DAEMON_PRIVATE_ENV {
        spawn_spec = spawn_spec.without_inherited_env(key);
    }
    if let Some(path) = search_path_with_mellos(mellos_bin, std::env::var_os("PATH")) {
        spawn_spec = spawn_spec.with_env("PATH", path);
    }
    for (k, v) in &launch.env {
        spawn_spec = spawn_spec.with_env(k.clone(), v.clone());
    }
    for secret in &launch.secret_env {
        let entry = SecretEnvEntry::parse(secret.key(), secret.expose_for_process_spawn())
            .map_err(|err| ApiError::internal(format!("secret env error: {err}")))?;
        spawn_spec = spawn_spec.with_secret_env(entry);
    }
    Ok(spawn_spec)
}

/// What a starting agent is told first: the session brief, then what the BOSS asked for when
/// the BOSS started it with a prompt or from a directory.
fn session_opening_messages(
    brief: NonEmptyText,
    initial_prompt: Option<&str>,
    focus_path: Option<RelDirPath>,
    image_paths: Vec<NonEmptyText>,
    now: TimestampMs,
) -> Vec<QueuedTerminalMessage> {
    let queued = |envelope: Envelope| QueuedTerminalMessage {
        rendered: envelope.format_rendered(),
        passes_emergency_stop: true,
    };
    let mut messages = vec![queued(Envelope {
        sender: Sender::Mellos,
        body: brief,
        image_attachments: Vec::new(),
        created_at: now,
    })];

    let boss_body = initial_prompt
        .and_then(|prompt| NonEmptyText::parse(prompt).ok())
        .or_else(|| {
            focus_path.as_ref().map(|path| {
                NonEmptyText::parse(&format!("I opened this terminal from `{path}`."))
                    .expect("non-empty literal")
            })
        });
    if let Some(body) = boss_body {
        messages.push(queued(Envelope {
            sender: Sender::Boss {
                clicked_path: focus_path,
            },
            body,
            image_attachments: image_paths,
            created_at: now,
        }));
    }
    messages
}

fn spawn_pty_exit_monitor(
    orchestrator: Arc<Orchestrator>,
    workspace_id: WorkspaceId,
    node_id: NodeId,
    pty_id: PtyId,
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
            let _ = orchestrator.events.publish(workspace_id, event);
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_starting_agent_gets_the_brief_and_then_what_the_boss_asked() {
        let brief = NonEmptyText::parse("# Mellos session brief").expect("brief");
        let now = TimestampMs::from_epoch_ms(1_700_000_000_000);

        let brief_only = session_opening_messages(brief.clone(), None, None, Vec::new(), now);
        assert_eq!(brief_only.len(), 1);
        assert!(brief_only[0].rendered.contains("FROM: MELLOS"));

        let from_a_directory = session_opening_messages(
            brief,
            None,
            Some(RelDirPath::parse("Source/Combat").expect("dir")),
            Vec::new(),
            now,
        );
        assert_eq!(from_a_directory.len(), 2);
        assert!(
            from_a_directory[1]
                .rendered
                .contains("FROM: BOSS | PATH: Source/Combat")
        );
        assert!(
            from_a_directory
                .iter()
                .all(|message| message.passes_emergency_stop)
        );
    }
}
