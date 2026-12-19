use std::collections::BTreeMap;
use std::ffi::OsString;

use mellos_core::data::boss_profile::BossProfile;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use mellos_adapters::adapter::{
    AgentAdapter, LaunchRequest, LaunchSpec, LoopbackDaemonUrl, SecretEnvVar, SessionStartMode,
    resolve_adapter,
};
use mellos_adapters::handoff::{
    FailoverTrigger, HandoffContext, HandoffDocument, plan_failover_hotswap,
};
use mellos_adapters::session_launcher::write_handoff_file;
use mellos_core::data::identity::{BossTrigger, Envelope, SenderIdentity, SystemEventKind};
use mellos_core::data::node::{AgentKind, GitMode, NodeId};
use mellos_core::data::paths::{RelDirPath, RepoRoot};
use mellos_core::data::project::WakePolicy;
use mellos_core::data::text::NonEmptyText;
use mellos_core::data::thought::{NodeGateState, NodeRuntimeState};
use mellos_core::data::timestamp::TimestampMs;
use mellos_core::data::tree::TreeTopology;
use mellos_core::rules::charter_compiler::{CharterInput, compile_charter_brief};
use mellos_core::rules::path_ownership::{compute_worktree_sparse_dirs, resolve_dir_owner};
use mellos_pty::protocol::PtyId;
use mellos_pty::spawn::{SecretEnvEntry, SpawnSpec};
use mellos_store::sessions::SessionRepository;
use mellos_store::thoughts::ThoughtRepository;
use mellos_store::work_orders::WorkOrderRepository;
use mellos_store::workspaces::WorkspaceId;
use percent_encoding::{NON_ALPHANUMERIC, utf8_percent_encode};
use serde::{Deserialize, Serialize};
use serde_json::json;
use sha2::{Digest, Sha256};

use crate::api_error::{ApiError, ApiErrorCode};
use crate::dto::effective_git_mode;
use crate::events::ServerEvent;
use crate::git_ops::{
    cold_start_diff_summary, ensure_node_worktree, head_commit_full, resolve_node_git_root,
};
use crate::id_gen::{generate_non_empty_id, now_timestamp_ms};
use crate::orchestrator::{Orchestrator, WorkspaceContext};
use crate::runtime_files::DAEMON_PRIVATE_ENV;
use crate::scope_gate_run::snapshot_baseline_external_digests;
use crate::security::AgentPrincipal;
use crate::terminal_delivery::QueuedTerminalMessage;
use crate::workspace_loader::{node_abs_dir, recent_decision_lines};

#[derive(Debug, Clone, Deserialize)]
pub struct OpenPathRequest {
    pub abs_path: String,
    #[serde(default = "default_ui_mode")]
    pub ui_mode: String,
    #[serde(default)]
    pub agent: Option<String>,
}

fn default_ui_mode() -> String {
    "focus_main".to_owned()
}

#[derive(Debug, Clone, Serialize)]
pub struct OpenPathResponse {
    pub outcome: &'static str,
    pub workspace_id: Option<WorkspaceId>,
    pub branch: Option<String>,
    pub node_id: Option<NodeId>,
    pub clicked_rel_path: Option<String>,
    pub agent: Option<AgentKind>,
    pub pty_id: Option<String>,
    pub session_id: Option<String>,
    pub popup_url: Option<String>,
}

impl OpenPathResponse {
    const fn unmanaged() -> Self {
        Self {
            outcome: "unmanaged_directory",
            workspace_id: None,
            branch: None,
            node_id: None,
            clicked_rel_path: None,
            agent: None,
            pty_id: None,
            session_id: None,
            popup_url: None,
        }
    }
}

fn parse_optional_agent_override(raw: Option<&str>) -> Result<Option<AgentKind>, ApiError> {
    match raw {
        Some(val) if !val.trim().is_empty() => AgentKind::parse(val).map(Some).map_err(|err| {
            ApiError::invalid_request(format!("invalid agent override '{val}': {err}"))
        }),
        _ => Ok(None),
    }
}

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
    pub branch: String,
    pub pty_id: String,
    /// Mellos launch/session identifier for this PTY run.
    pub session_id: Option<String>,
    pub agent: AgentKind,
    pub runtime_state: NodeRuntimeState,
    pub cold_start_diff_injected: bool,
    pub evicted_node_id: Option<NodeId>,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct HandoffNodeRequest {
    pub summary_lines: Option<Vec<String>>,
    #[serde(default = "default_true")]
    pub auto_restart: bool,
    pub reason: Option<String>,
}

const fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, Serialize)]
pub struct HandoffNodeResponse {
    pub node_id: NodeId,
    pub handoff_path: String,
    pub handoff_lines: Vec<String>,
    pub new_pty_id: Option<String>,
    pub new_session_id: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct SwitchAgentRequest {
    pub target_agent: String,
    #[serde(default)]
    pub persist_to_node_toml: bool,
    pub reason: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct SwitchAgentResponse {
    pub node_id: NodeId,
    pub previous_agent: Option<AgentKind>,
    pub active_agent: AgentKind,
    pub pty_id: String,
    pub session_id: Option<String>,
    pub handoff_injected: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct ConfirmTerminalReadyResponse {
    pub node_id: NodeId,
    pub confirmed: bool,
    pub awaiting_boss_key: bool,
    pub queued_terminal_messages: usize,
}

impl Orchestrator {
    /// Deterministic 4-state router for `POST /api/v1/open` (Explorer right-click, IDE, CLI).
    pub fn open_path(
        self: &Arc<Self>,
        req: &OpenPathRequest,
    ) -> Result<OpenPathResponse, ApiError> {
        let abs_trimmed = req.abs_path.trim();
        if abs_trimmed.is_empty() {
            return Err(ApiError::invalid_request("abs_path cannot be empty"));
        }

        let Some((workspace_id, clicked_rel_dir, clicked_rel_display)) =
            self.locate_workspace_for_abs_path(abs_trimmed)?
        else {
            return Ok(OpenPathResponse::unmanaged());
        };

        let (node_id, branch, has_live_pty, has_prior_session, has_agent) =
            self.with_workspace(&workspace_id, |ws| {
                let resolved = resolve_dir_owner(&ws.config.topology, &clicked_rel_dir);
                let node = ws
                    .config
                    .topology
                    .get(&resolved.owner_id)
                    .expect("resolved owner always exists");
                let live = ws.nodes_runtime.get(&resolved.owner_id);
                let live_pty = live.is_some_and(|l| {
                    l.active_pty_id
                        .as_ref()
                        .is_some_and(|id| self.pty_registry.get(id).is_some())
                });
                let prior_session = live.is_some_and(|l| l.session_id.is_some());
                Ok((
                    resolved.owner_id,
                    ws.branch.as_str().to_owned(),
                    live_pty,
                    prior_session,
                    node.agent().is_some(),
                ))
            })?;

        let popup_url = build_popup_url(&workspace_id, &node_id, clicked_rel_display.as_deref());
        if !has_agent {
            return Ok(OpenPathResponse {
                outcome: "attached_live",
                workspace_id: Some(workspace_id),
                branch: Some(branch),
                node_id: Some(node_id),
                clicked_rel_path: clicked_rel_display,
                agent: None,
                pty_id: None,
                session_id: None,
                popup_url: Some(popup_url),
            });
        }

        let requested_agent = parse_optional_agent_override(req.agent.as_deref())?;
        let wake = self.wake_node(
            &workspace_id,
            &node_id,
            &WakeNodeRequest {
                clicked_rel_path: clicked_rel_display.clone(),
                initial_prompt: None,
                attachment_ids: Vec::new(),
                force_fresh_session: false,
            },
        )?;
        let (final_agent, final_pty_id, final_session_id) = self.maybe_switch_open_agent(
            &workspace_id,
            &node_id,
            wake.agent,
            wake.pty_id,
            wake.session_id,
            requested_agent,
        )?;

        let outcome = if has_live_pty {
            "attached_live"
        } else if has_prior_session {
            "resumed_dormant"
        } else {
            "started_fresh"
        };

        Ok(OpenPathResponse {
            outcome,
            workspace_id: Some(workspace_id),
            branch: Some(wake.branch),
            node_id: Some(wake.node_id),
            clicked_rel_path: clicked_rel_display,
            agent: Some(final_agent),
            pty_id: Some(final_pty_id),
            session_id: final_session_id,
            popup_url: Some(popup_url),
        })
    }

    fn maybe_switch_open_agent(
        self: &Arc<Self>,
        workspace_id: &WorkspaceId,
        node_id: &NodeId,
        active_agent: AgentKind,
        pty_id: String,
        session_id: Option<String>,
        requested: Option<AgentKind>,
    ) -> Result<(AgentKind, String, Option<String>), ApiError> {
        match requested {
            Some(target_agent) if target_agent != active_agent => {
                let switched = self.switch_agent(
                    workspace_id,
                    node_id,
                    &SwitchAgentRequest {
                        target_agent: target_agent.as_str().to_owned(),
                        persist_to_node_toml: false,
                        reason: Some("mellos open --agent override".to_owned()),
                    },
                )?;
                Ok((switched.active_agent, switched.pty_id, switched.session_id))
            }
            _ => Ok((active_agent, pty_id, session_id)),
        }
    }

    /// Wakes a `Dormant` or `Crashed` node (idempotently reusing a live PTY if already running).
    /// Enforces `max_active_agents` + `wake_policy` and injects cold-start git diff + `HANDOFF.md`.
    pub fn wake_node(
        self: &Arc<Self>,
        workspace_id: &WorkspaceId,
        node_id: &NodeId,
        req: &WakeNodeRequest,
    ) -> Result<WakeNodeResponse, ApiError> {
        let now = now_timestamp_ms();
        let existing_live = self.with_workspace(workspace_id, |ws| {
            let node = ws.config.topology.get(node_id).ok_or_else(|| {
                ApiError::not_found(
                    ApiErrorCode::NodeNotFound,
                    format!("node '{node_id}' not found"),
                )
            })?;
            if node.mode().is_frozen() || node.agent().is_none() {
                return Err(ApiError::unprocessable(
                    ApiErrorCode::InvalidNodeMode,
                    format!(
                        "node '{node_id}' has mode '{}' without an active agent and cannot be woken",
                        node.mode().kind_name()
                    ),
                    json!({ "node_id": node_id.as_str(), "mode": node.mode().kind_name() }),
                ));
            }
            if !req.force_fresh_session
                && let Some(live) = ws.nodes_runtime.get(node_id)
                && let Some(pty_id) = &live.active_pty_id
                && let Some(sess) = self.pty_registry.get(pty_id)
                && sess.is_alive()
            {
                let agent = live
                    .active_agent
                    .clone()
                    .or_else(|| node.agent().cloned())
                    .expect("checked agent exists");
                return Ok(Some(WakeNodeResponse {
                    node_id: node_id.clone(),
                    branch: ws.branch.as_str().to_owned(),
                    pty_id: pty_id.as_str().to_owned(),
                    session_id: live.session_id.as_ref().map(|s| s.as_str().to_owned()),
                    agent,
                    runtime_state: live.runtime_state,
                    cold_start_diff_injected: false,
                    evicted_node_id: None,
                }));
            }
            Ok(None)
        })?;

        if let Some(reused) = existing_live {
            let _ = self.with_workspace_mut(workspace_id, |ws| {
                if let Some(live) = ws.nodes_runtime.get_mut(node_id) {
                    live.last_active_at = now;
                }
                Ok(())
            });
            return Ok(reused);
        }

        let evicted_node_id = self.enforce_concurrency_cap(workspace_id, node_id)?;
        self.spawn_node_pty(workspace_id, node_id, req, evicted_node_id)
    }

    /// Graceful Handoff: writes `<= 10`-line `HANDOFF.md`, persists summary in SQLite, stops the
    /// bloated PTY, and optionally starts a fresh session carrying `HANDOFF.md`.
    pub fn handoff_node(
        self: &Arc<Self>,
        workspace_id: &WorkspaceId,
        node_id: &NodeId,
        req: &HandoffNodeRequest,
    ) -> Result<HandoffNodeResponse, ApiError> {
        let now = now_timestamp_ms();
        let (handoff_doc, handoff_rel, old_pty, branch) =
            self.with_workspace_mut(workspace_id, |ws| {
                let node = ws.config.topology.get(node_id).ok_or_else(|| {
                    ApiError::not_found(
                        ApiErrorCode::NodeNotFound,
                        format!("node '{node_id}' not found"),
                    )
                })?;

                let doc = build_handoff_doc(
                    ws,
                    node_id,
                    req.summary_lines.as_deref(),
                    req.reason.as_deref(),
                )?;
                let abs_node_dir = node_abs_dir(&ws.repo_root, node.dir());
                write_handoff_file(&abs_node_dir, &doc).map_err(|err| {
                    ApiError::internal(format!("failed writing HANDOFF.md: {err}"))
                })?;

                let rendered = doc.to_markdown();
                let handoff_rel = if node.dir().is_root() {
                    ".mellos/HANDOFF.md".to_owned()
                } else {
                    format!("{}/.mellos/HANDOFF.md", node.dir().as_str())
                };
                ws.config
                    .node_docs
                    .entry(node_id.clone())
                    .or_default()
                    .handoff_md = Some(rendered.clone());

                let mut old_pty = None;
                if let Some(live) = ws.nodes_runtime.get_mut(node_id) {
                    old_pty = live.active_pty_id.take();
                    live.runtime_state = NodeRuntimeState::Dormant;
                    live.handoff_summary = NonEmptyText::parse(&rendered).ok();
                    live.last_seen_commit = Self::current_head_commit(&ws.repo_root);
                    live.crash_recovery_pending = false;
                }
                self.persist_node_session(ws, node_id, now)?;
                Ok((doc, handoff_rel, old_pty, ws.branch.clone()))
            })?;

        self.auth
            .agent_tokens()
            .revoke_node(workspace_id, &branch, node_id);
        if let Some(pty_id) = old_pty {
            let _ = self.pty_registry.shutdown_session(&pty_id);
        }

        let (new_pty_id, new_session_id) = if req.auto_restart {
            let woken = self.wake_node(
                workspace_id,
                node_id,
                &WakeNodeRequest {
                    clicked_rel_path: None,
                    initial_prompt: None,
                    attachment_ids: Vec::new(),
                    force_fresh_session: true,
                },
            )?;
            (Some(woken.pty_id), woken.session_id)
        } else {
            (None, None)
        };

        let handoff_lines = handoff_doc
            .lines()
            .iter()
            .map(|l| l.as_str().to_owned())
            .collect();

        Ok(HandoffNodeResponse {
            node_id: node_id.clone(),
            handoff_path: handoff_rel,
            handoff_lines,
            new_pty_id,
            new_session_id,
        })
    }

    /// One-click failover hot-swap (e.g. on 429 rate limit or crash) or manual agent switch.
    pub fn switch_agent(
        self: &Arc<Self>,
        workspace_id: &WorkspaceId,
        node_id: &NodeId,
        req: &SwitchAgentRequest,
    ) -> Result<SwitchAgentResponse, ApiError> {
        let target_agent = AgentKind::parse(&req.target_agent).map_err(|err| {
            ApiError::invalid_request(format!(
                "invalid target_agent '{}': {err}",
                req.target_agent
            ))
        })?;
        // Verify adapter exists before mutating live state.
        let _ = resolve_adapter(&target_agent, &self.custom_agents).map_err(|err| {
            ApiError::unprocessable(
                ApiErrorCode::AgentUnavailable,
                err.to_string(),
                json!({ "target_agent": target_agent.as_str() }),
            )
        })?;

        let now = now_timestamp_ms();
        let (previous_agent, old_pty, branch) =
            self.prepare_agent_switch(workspace_id, node_id, &target_agent, req, now)?;

        if req.persist_to_node_toml {
            self.reload_workspace(workspace_id)?;
        }

        self.auth
            .agent_tokens()
            .revoke_node(workspace_id, &branch, node_id);
        if let Some(pty_id) = old_pty {
            let _ = self.pty_registry.shutdown_session(&pty_id);
        }

        let woken = self.wake_node(
            workspace_id,
            node_id,
            &WakeNodeRequest {
                clicked_rel_path: None,
                initial_prompt: None,
                attachment_ids: Vec::new(),
                force_fresh_session: true,
            },
        )?;

        Ok(SwitchAgentResponse {
            node_id: node_id.clone(),
            previous_agent,
            active_agent: woken.agent,
            pty_id: woken.pty_id,
            session_id: woken.session_id,
            handoff_injected: true,
        })
    }

    fn prepare_agent_switch(
        &self,
        workspace_id: &WorkspaceId,
        node_id: &NodeId,
        target_agent: &AgentKind,
        req: &SwitchAgentRequest,
        now: mellos_core::data::timestamp::TimestampMs,
    ) -> Result<(Option<AgentKind>, Option<PtyId>, NonEmptyText), ApiError> {
        self.with_workspace_mut(workspace_id, |ws| {
            let node = ws.config.topology.get(node_id).ok_or_else(|| {
                ApiError::not_found(
                    ApiErrorCode::NodeNotFound,
                    format!("node '{node_id}' not found"),
                )
            })?;
            let current_agent = ws
                .nodes_runtime
                .get(node_id)
                .and_then(|l| l.active_agent.clone())
                .or_else(|| node.agent().cloned());

            let plan = build_failover_plan(
                node,
                current_agent.as_ref(),
                target_agent,
                req.reason.as_deref(),
            )?;
            let abs_node_dir = node_abs_dir(&ws.repo_root, node.dir());
            write_handoff_file(&abs_node_dir, &plan.handoff)
                .map_err(|err| ApiError::internal(format!("failed writing HANDOFF.md: {err}")))?;
            let rendered = plan.handoff.to_markdown();
            ws.config
                .node_docs
                .entry(node_id.clone())
                .or_default()
                .handoff_md = Some(rendered.clone());

            let mut old_pty = None;
            if let Some(live) = ws.nodes_runtime.get_mut(node_id) {
                old_pty = live.active_pty_id.take();
                live.active_agent = Some(target_agent.clone());
                live.runtime_state = NodeRuntimeState::Dormant;
                live.handoff_summary = NonEmptyText::parse(&rendered).ok();
                live.crash_recovery_pending = false;
            }

            if req.persist_to_node_toml {
                let updated_node = mellos_core::data::node::ManagedNode::new(
                    mellos_core::data::node::ManagedNodeParams {
                        id: node.id().clone(),
                        display_name: node.display_name().clone(),
                        dir: node.dir().clone(),
                        mode: node.mode().clone(),
                        agent: Some(target_agent.clone()),
                        fallback_agents: node.fallback_agents().to_vec(),
                        git_mode: node.git_mode(),
                        watch_voice: node.watch_voice(),
                        agent_sandbox: node.agent_sandbox(),
                    },
                )
                .map_err(|err| ApiError::invalid_request(err.to_string()))?;
                crate::workspace_loader::write_node_toml(&ws.repo_root, &updated_node)
                    .map_err(|err| ApiError::internal(err.to_string()))?;
            }

            self.persist_node_session(ws, node_id, now)?;
            Ok((current_agent, old_pty, ws.branch.clone()))
        })
    }

    /// Starts the node's agent when it is not running, so that a message about to be addressed
    /// to it has someone to read it.
    pub(crate) fn ensure_node_awake(
        self: &Arc<Self>,
        workspace_id: &WorkspaceId,
        node_id: &NodeId,
    ) -> Result<(), ApiError> {
        self.wake_node(
            workspace_id,
            node_id,
            &WakeNodeRequest {
                clicked_rel_path: None,
                initial_prompt: None,
                attachment_ids: Vec::new(),
                force_fresh_session: false,
            },
        )
        .map(|_| ())
    }

    /// Queues `envelope` for typing into the node's live terminal; returns that terminal's id,
    /// or `None` when the node has no live terminal.
    fn boss_profile(&self, ws: &WorkspaceContext) -> BossProfile {
        BossProfile {
            language: self.boss_language(),
            familiarity: ws.boss_familiarity,
        }
    }

    pub(crate) fn deliver_envelope_to_live_pty(
        &self,
        workspace_id: &WorkspaceId,
        node_id: &NodeId,
        envelope: &Envelope,
    ) -> Option<String> {
        let pty_id = self
            .with_workspace(workspace_id, |ws| {
                Ok(ws
                    .nodes_runtime
                    .get(node_id)
                    .and_then(|l| l.active_pty_id.clone()))
            })
            .ok()
            .flatten()?;
        let is_boss = matches!(
            envelope.sender,
            SenderIdentity::Boss { .. } | SenderIdentity::System { .. }
        );
        self.terminal_mailboxes
            .post(&pty_id, envelope.format_rendered(), is_boss)
            .then(|| pty_id.as_str().to_owned())
    }

    fn enforce_concurrency_cap(
        self: &Arc<Self>,
        workspace_id: &WorkspaceId,
        waking_node: &NodeId,
    ) -> Result<Option<NodeId>, ApiError> {
        let victim = self.with_workspace(workspace_id, |ws| {
            let cap = usize::from(ws.config.project.concurrency.max_active_agents.get());
            let active: Vec<(NodeId, u64, bool)> = ws
                .nodes_runtime
                .iter()
                .filter(|(nid, live)| *nid != waking_node && live.active_pty_id.is_some())
                .map(|(nid, live)| {
                    (
                        nid.clone(),
                        live.last_active_at.as_epoch_ms(),
                        !matches!(
                            live.gate_state,
                            mellos_core::data::thought::NodeGateState::Open
                        ),
                    )
                })
                .collect();

            if active.len() < cap {
                return Ok(None);
            }

            match ws.config.project.concurrency.wake_policy {
                WakePolicy::RejectWhenFull => Err(ApiError::conflict(
                    ApiErrorCode::ConcurrencyCapReached,
                    format!("active agent concurrency cap ({cap}) reached"),
                    json!({ "max_active_agents": cap, "active_count": active.len() }),
                )),
                WakePolicy::LruEvict | WakePolicy::OnDemand | WakePolicy::Queue => {
                    let chosen = active
                        .into_iter()
                        .min_by_key(|(_, ts, is_gated)| (*is_gated, *ts))
                        .map(|(nid, _, _)| nid);
                    Ok(chosen)
                }
            }
        })?;

        if let Some(evict_id) = victim {
            let _ = self.handoff_node(
                workspace_id,
                &evict_id,
                &HandoffNodeRequest {
                    summary_lines: None,
                    auto_restart: false,
                    reason: Some("lru_concurrency_eviction".to_owned()),
                },
            )?;
            return Ok(Some(evict_id));
        }

        Ok(None)
    }

    fn spawn_node_pty(
        self: &Arc<Self>,
        workspace_id: &WorkspaceId,
        node_id: &NodeId,
        req: &WakeNodeRequest,
        evicted_node_id: Option<NodeId>,
    ) -> Result<WakeNodeResponse, ApiError> {
        let now = now_timestamp_ms();
        let mut prep = self.prepare_launch(workspace_id, node_id, req, now)?;
        let spawn_spec = build_spawn_spec(&prep, &self.mellos_bin)?;

        let session = self
            .pty_registry
            .spawn_session(&spawn_spec)
            .map_err(|err| {
                self.auth
                    .agent_tokens()
                    .revoke_node(workspace_id, &prep.branch, node_id);
                ApiError::unprocessable(
                    ApiErrorCode::AgentUnavailable,
                    format!(
                        "failed spawning agent '{}' ConPTY: {err}",
                        prep.agent.as_str()
                    ),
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
            prep.initially_paused,
            std::mem::take(&mut prep.first_messages),
            move |_| {
                cb_orch.publish_node_runtime_changed(&cb_ws, &cb_node);
            },
        );
        let runtime_event =
            self.record_spawned_node_state(workspace_id, node_id, &mut prep, &pty_id, now)?;
        let _ = self.events.publish(workspace_id.clone(), runtime_event);
        spawn_pty_exit_monitor(
            Arc::clone(self),
            workspace_id.clone(),
            prep.branch.clone(),
            node_id.clone(),
            pty_id.clone(),
            session.watch_exit(),
        );

        Ok(WakeNodeResponse {
            node_id: node_id.clone(),
            branch: prep.branch.as_str().to_owned(),
            pty_id: pty_id.as_str().to_owned(),
            session_id: Some(prep.launch_id.as_str().to_owned()),
            agent: prep.agent,
            runtime_state: NodeRuntimeState::Working,
            cold_start_diff_injected: prep.cold_start_diff_injected,
            evicted_node_id,
        })
    }

    fn record_spawned_node_state(
        &self,
        workspace_id: &WorkspaceId,
        node_id: &NodeId,
        prep: &mut PreparedNodeLaunch,
        pty_id: &PtyId,
        now: TimestampMs,
    ) -> Result<ServerEvent, ApiError> {
        self.with_workspace_mut(workspace_id, |ws| {
            ws.last_launched_branch_by_node
                .insert(node_id.clone(), prep.branch.clone());
            {
                let live = ws.nodes_runtime.entry(node_id.clone()).or_insert_with(|| {
                    let node = ws.config.topology.get(node_id).expect("node exists");
                    crate::orchestrator::NodeLiveState::dormant_for(node, now)
                });
                live.active_agent = Some(prep.agent.clone());
                live.active_pty_id = Some(pty_id.clone());
                live.session_id = Some(prep.launch_id.clone());
                live.base_commit = Some(prep.base_commit.clone());
                if let Some(digests) = prep.baseline_external_digests.take() {
                    live.baseline_external_digests = digests;
                }
                live.last_brief_digest = Some(prep.brief_digest);
                live.runtime_state = NodeRuntimeState::Working;
                live.last_seen_commit.clone_from(&prep.head_commit);
                live.last_active_at = now;
                live.crash_recovery_pending = false;
            }
            let evt = self
                .node_runtime_changed_event(ws, node_id, false, None)
                .expect("spawned live state exists");
            self.persist_node_session(ws, node_id, now)?;
            Ok(evt)
        })
    }

    /// Explicitly confirms that a fresh terminal has passed any CLI startup/trust screen so
    /// queued envelopes can be delivered immediately without sending a stray keystroke.
    pub fn confirm_terminal_ready(
        &self,
        workspace_id: &WorkspaceId,
        node_id: &NodeId,
    ) -> Result<ConfirmTerminalReadyResponse, ApiError> {
        let pty_id = self.with_workspace(workspace_id, |ws| {
            if ws.config.topology.get(node_id).is_none() {
                return Err(ApiError::not_found(
                    ApiErrorCode::NodeNotFound,
                    format!("node '{node_id}' not found"),
                ));
            }
            Ok(ws
                .nodes_runtime
                .get(node_id)
                .and_then(|l| l.active_pty_id.clone()))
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

    fn resolve_launch_baseline(
        &self,
        workspace_id: &WorkspaceId,
        node_id: &NodeId,
        snap: &LaunchContextSnapshot,
        now: TimestampMs,
    ) -> Result<ResolvedLaunchBaseline, ApiError> {
        if let Some(base) = &snap.base_commit {
            return Ok(ResolvedLaunchBaseline {
                base_commit: base.clone(),
                baseline_external_digests: None,
            });
        }
        let git_root = resolve_node_git_root(
            &snap.repo_root,
            &self.paths.worktrees_dir,
            workspace_id,
            &snap.branch,
            node_id,
            snap.eff_git,
        )
        .map_err(|err| ApiError::internal(format!("cannot locate node git root: {err}")))?;
        let head = head_commit_full(&git_root).map_err(|err| {
            ApiError::internal(format!(
                "cannot record the Scope Gate base commit (the repository needs at least one commit): {err}"
            ))
        })?;
        let digests =
            snapshot_baseline_external_digests(&git_root, &snap.tree, node_id, snap.eff_git, now)?;
        Ok(ResolvedLaunchBaseline {
            base_commit: head,
            baseline_external_digests: Some(digests),
        })
    }

    fn issue_launch_spec(
        &self,
        workspace_id: &WorkspaceId,
        node_id: &NodeId,
        snap: &LaunchContextSnapshot,
        adapter: &dyn AgentAdapter,
        working_dir: PathBuf,
        start_mode: SessionStartMode,
    ) -> Result<IssuedLaunchSpec, ApiError> {
        let launch_id = generate_non_empty_id("launch");
        let daemon_url =
            LoopbackDaemonUrl::parse(&format!("http://127.0.0.1:{}", self.daemon_port))
                .map_err(|err| ApiError::internal(format!("invalid loopback daemon url: {err}")))?;
        let raw_token = self
            .auth
            .agent_tokens()
            .issue(AgentPrincipal {
                workspace_id: workspace_id.clone(),
                branch: snap.branch.clone(),
                node_id: node_id.clone(),
                launch_id: launch_id.clone(),
            })
            .map_err(|err| ApiError::internal(format!("failed issuing MELLOS_TOKEN: {err}")))?;
        let secret_token = SecretEnvVar::new("MELLOS_TOKEN", &raw_token)
            .map_err(|err| ApiError::internal(format!("invalid secret env var: {err}")))?;

        let launch_req = LaunchRequest {
            node_id: node_id.clone(),
            launch_id: launch_id.clone(),
            working_dir,
            daemon_url,
            start_mode,
            additional_dirs: Vec::new(),
            model_override: None,
            sandbox: snap.sandbox,
        };
        let launch_spec = adapter
            .build_interactive_launch(&launch_req, secret_token)
            .map_err(|err| {
                ApiError::unprocessable(
                    ApiErrorCode::AgentUnavailable,
                    err.to_string(),
                    json!({ "agent": snap.agent.as_str() }),
                )
            })?;
        Ok(IssuedLaunchSpec {
            launch_id,
            launch_spec,
        })
    }

    fn prepare_launch(
        &self,
        workspace_id: &WorkspaceId,
        node_id: &NodeId,
        req: &WakeNodeRequest,
        now: TimestampMs,
    ) -> Result<PreparedNodeLaunch, ApiError> {
        let snap = self.snapshot_launch_context(workspace_id, node_id, req)?;
        let working_dir = resolve_working_dir(
            &snap.repo_root,
            &self.paths.worktrees_dir,
            workspace_id,
            &snap.branch,
            node_id,
            &snap.node_dir,
            snap.eff_git,
            snap.sparse_dirs.as_deref(),
        )?;
        let adapter = resolve_adapter(&snap.agent, &self.custom_agents).map_err(|err| {
            ApiError::unprocessable(
                ApiErrorCode::AgentUnavailable,
                err.to_string(),
                json!({ "agent": snap.agent.as_str() }),
            )
        })?;

        let baseline = self.resolve_launch_baseline(workspace_id, node_id, &snap, now)?;
        let caps = adapter.capabilities();
        let same_branch = snap.eff_git == GitMode::PerNodeWorktree
            || snap
                .last_launched_branch
                .as_ref()
                .is_some_and(|b| b == &snap.branch);
        let start_mode = if snap.has_prior_launch
            && !req.force_fresh_session
            && caps.continue_last_in_dir
            && same_branch
        {
            SessionStartMode::ContinueLastInDir
        } else {
            SessionStartMode::Fresh
        };
        // Agent CLIs open a fresh session on a choice screen (folder trust, first-run notices)
        // whose default an injected Enter would pick; Claude's defaults to "No, exit". A
        // continued session in the same directory starts at the input prompt, and so does a
        // fresh one of an agent that is launched with its directory already trusted.
        let awaits_boss_key =
            start_mode == SessionStartMode::Fresh && !caps.fresh_session_starts_at_prompt;

        let issued = self.issue_launch_spec(
            workspace_id,
            node_id,
            &snap,
            adapter.as_ref(),
            working_dir,
            start_mode,
        )?;

        let brief_digest = text_sha256(snap.compiled_brief.as_str());
        let governance_changed = snap
            .last_brief_digest
            .is_some_and(|prev| prev != brief_digest);
        let cold_start_diff_injected = snap.diff_summary.is_some();
        let first_messages = session_opening_messages(
            node_id,
            start_mode,
            snap.compiled_brief,
            snap.diff_summary.as_deref(),
            snap.handoff_summary.as_deref(),
            governance_changed,
            snap.boss,
            req.initial_prompt.as_deref(),
            snap.focus_path,
            snap.image_paths,
            now,
        );

        Ok(PreparedNodeLaunch {
            branch: snap.branch,
            agent: snap.agent,
            launch_id: issued.launch_id,
            base_commit: baseline.base_commit,
            baseline_external_digests: baseline.baseline_external_digests,
            brief_digest,
            head_commit: Self::current_head_commit(&snap.repo_root),
            launch_spec: issued.launch_spec,
            awaits_boss_key,
            initially_paused: snap.initially_paused,
            first_messages,
            cold_start_diff_injected,
        })
    }

    fn snapshot_launch_context(
        &self,
        workspace_id: &WorkspaceId,
        node_id: &NodeId,
        req: &WakeNodeRequest,
    ) -> Result<LaunchContextSnapshot, ApiError> {
        let persisted_last_branch = {
            let conn = self
                .store
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            SessionRepository::new(conn.conn())
                .latest_launched_branch_for_node(workspace_id, node_id)?
        };
        self.with_workspace(workspace_id, |ws| {
            let node = ws.config.topology.get(node_id).ok_or_else(|| {
                ApiError::not_found(
                    ApiErrorCode::NodeNotFound,
                    format!("node '{node_id}' not found"),
                )
            })?;
            let live = ws.nodes_runtime.get(node_id);
            let agent = live
                .and_then(|l| l.active_agent.clone())
                .or_else(|| node.agent().cloned())
                .ok_or_else(|| {
                    ApiError::unprocessable(
                        ApiErrorCode::InvalidNodeMode,
                        format!("node '{node_id}' has no configured agent"),
                        json!({ "node_id": node_id.as_str() }),
                    )
                })?;

            let diff_summary = live
                .and_then(|l| l.last_seen_commit.as_ref())
                .and_then(|c| cold_start_diff_summary(&ws.repo_root, c.as_str(), node.dir()));
            let handoff_summary = ws
                .config
                .node_docs
                .get(node_id)
                .and_then(|d| d.handoff_md.clone())
                .or_else(|| {
                    live.and_then(|l| l.handoff_summary.as_ref().map(|s| s.as_str().to_owned()))
                });
            let boss = self.boss_profile(ws);
            let compiled_brief = compile_node_session_brief(
                ws,
                node_id,
                diff_summary.clone(),
                &self.mellos_bin,
                boss,
            )?;
            let image_paths = req
                .attachment_ids
                .iter()
                .map(|id| {
                    ws.attachments
                        .get(id)
                        .and_then(|a| NonEmptyText::parse(&a.file_path.display().to_string()).ok())
                        .ok_or_else(|| {
                            ApiError::invalid_request(format!("unknown attachment '{id}'"))
                        })
                })
                .collect::<Result<_, _>>()?;
            let focus_path = req
                .clicked_rel_path
                .as_deref()
                .map(|p| {
                    RelDirPath::parse(p).map_err(|err| {
                        ApiError::invalid_request(format!("invalid clicked path '{p}': {err}"))
                    })
                })
                .transpose()?;
            let last_launched_branch = ws
                .last_launched_branch_by_node
                .get(node_id)
                .cloned()
                .or(persisted_last_branch);
            let initially_paused = ws.emergency_brake_active
                || live.is_some_and(|l| !matches!(l.gate_state, NodeGateState::Open));

            let sparse_dirs = if ws.config.project.git.sparse_worktree() {
                compute_worktree_sparse_dirs(&ws.config.topology, node_id)
            } else {
                None
            };

            Ok(LaunchContextSnapshot {
                repo_root: ws.repo_root.clone(),
                tree: ws.config.topology.clone(),
                branch: ws.branch.clone(),
                last_launched_branch,
                agent,
                eff_git: effective_git_mode(node, &ws.config.project),
                sparse_dirs,
                node_dir: node.dir().clone(),
                has_prior_launch: live.is_some_and(|l| l.session_id.is_some()),
                sandbox: node.agent_sandbox(),
                base_commit: live.and_then(|l| l.base_commit.clone()),
                last_brief_digest: live.and_then(|l| l.last_brief_digest),
                boss,
                diff_summary,
                handoff_summary,
                compiled_brief,
                focus_path,
                initially_paused,
                image_paths,
            })
        })
    }

    fn locate_workspace_for_abs_path(
        &self,
        abs_path: &str,
    ) -> Result<Option<(WorkspaceId, RelDirPath, Option<String>)>, ApiError> {
        let normalized_abs = normalize_windows_path(abs_path);
        let probe_path = Path::new(abs_path);
        let is_file = probe_path.is_file();

        // The nearest ancestor holding `.mellos/project.toml` is the workspace: a project
        // initialized inside another one is its own workspace, not a node of the outer one.
        let mut cursor = if is_file {
            probe_path.parent().map(Path::to_path_buf)
        } else {
            Some(probe_path.to_path_buf())
        };
        let workspace_dir = loop {
            let Some(dir) = cursor else {
                return Ok(None);
            };
            if dir.join(".mellos").join("project.toml").exists() {
                break dir;
            }
            cursor = dir.parent().map(Path::to_path_buf);
        };
        let workspace_dir_norm = normalize_windows_path(&workspace_dir.display().to_string());

        let already_open = {
            let guard = self
                .workspaces
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            guard
                .values()
                .find(|ws| {
                    prefix_match_len(&workspace_dir_norm, ws.repo_root.as_str())
                        == Some(workspace_dir_norm.trim_end_matches('/').len())
                })
                .map(|ws| (ws.id.clone(), ws.repo_root.as_str().to_owned()))
        };
        let (workspace_id, root) = if let Some(found) = already_open {
            found
        } else {
            let opened = self.open_workspace(&workspace_dir_norm, false, None)?;
            (opened.workspace.id, opened.workspace.repo_root)
        };
        let (rel_dir, rel_display) = relative_dir_from_abs(&normalized_abs, &root, is_file);
        Ok(Some((workspace_id, rel_dir, rel_display)))
    }
}

struct LaunchContextSnapshot {
    repo_root: RepoRoot,
    tree: TreeTopology,
    branch: NonEmptyText,
    last_launched_branch: Option<NonEmptyText>,
    agent: AgentKind,
    eff_git: GitMode,
    sparse_dirs: Option<Vec<RelDirPath>>,
    node_dir: RelDirPath,
    has_prior_launch: bool,
    sandbox: bool,
    base_commit: Option<NonEmptyText>,
    last_brief_digest: Option<[u8; 32]>,
    boss: BossProfile,
    diff_summary: Option<String>,
    handoff_summary: Option<String>,
    compiled_brief: NonEmptyText,
    focus_path: Option<RelDirPath>,
    initially_paused: bool,
    image_paths: Vec<NonEmptyText>,
}

type FileDigestMap = BTreeMap<String, Option<[u8; 32]>>;

struct ResolvedLaunchBaseline {
    base_commit: NonEmptyText,
    baseline_external_digests: Option<FileDigestMap>,
}

struct IssuedLaunchSpec {
    launch_id: NonEmptyText,
    launch_spec: LaunchSpec,
}

struct PreparedNodeLaunch {
    branch: NonEmptyText,
    agent: AgentKind,
    launch_id: NonEmptyText,
    base_commit: NonEmptyText,
    baseline_external_digests: Option<FileDigestMap>,
    brief_digest: [u8; 32],
    head_commit: Option<NonEmptyText>,
    launch_spec: LaunchSpec,
    /// Hold every message until the BOSS has pressed a key in the new terminal.
    awaits_boss_key: bool,
    initially_paused: bool,
    /// Rendered envelopes typed into the terminal once it is ready.
    first_messages: Vec<QueuedTerminalMessage>,
    cold_start_diff_injected: bool,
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

fn build_spawn_spec(prep: &PreparedNodeLaunch, mellos_bin: &Path) -> Result<SpawnSpec, ApiError> {
    let mut spawn_spec = SpawnSpec::new(&prep.launch_spec.program.display().to_string())
        .map_err(|err| ApiError::internal(format!("invalid spawn program: {err}")))?
        .with_args(prep.launch_spec.args.clone())
        .with_cwd(prep.launch_spec.working_dir.clone());
    for key in DAEMON_PRIVATE_ENV {
        spawn_spec = spawn_spec.without_inherited_env(key);
    }
    if let Some(path) = search_path_with_mellos(mellos_bin, std::env::var_os("PATH")) {
        spawn_spec = spawn_spec.with_env("PATH", path);
    }
    for (k, v) in &prep.launch_spec.env {
        spawn_spec = spawn_spec.with_env(k.clone(), v.clone());
    }
    for secret in &prep.launch_spec.secret_env {
        let entry = SecretEnvEntry::parse(secret.key(), secret.expose_for_process_spawn())
            .map_err(|err| ApiError::internal(format!("secret env error: {err}")))?;
        spawn_spec = spawn_spec.with_secret_env(entry);
    }
    Ok(spawn_spec)
}

fn text_sha256(text: &str) -> [u8; 32] {
    let mut hasher = Sha256::new();
    hasher.update(text.as_bytes());
    hasher.finalize().into()
}

fn build_failover_plan(
    node: &mellos_core::data::node::ManagedNode,
    current_agent: Option<&AgentKind>,
    target_agent: &AgentKind,
    reason: Option<&str>,
) -> Result<mellos_adapters::handoff::FailoverPlan, ApiError> {
    let trigger = match reason {
        Some("rate_limit_429") => FailoverTrigger::RateLimit429,
        Some("quota_exhausted") => FailoverTrigger::QuotaExhausted,
        Some("process_crash") => FailoverTrigger::ProcessCrash,
        _ => FailoverTrigger::ManualBossSwitch,
    };
    let ctx = HandoffContext {
        node_id: node.id().clone(),
        reason: NonEmptyText::parse(reason.unwrap_or("manual_boss_switch")).expect("non-empty"),
        current_objective: Some(format!(
            "Continue {} work after agent switch",
            node.display_name().as_str()
        )),
        open_orders: Vec::new(),
        active_thoughts: Vec::new(),
        changed_files: Vec::new(),
        extra_notes: Vec::new(),
    };
    plan_failover_hotswap(
        current_agent.unwrap_or(target_agent),
        std::slice::from_ref(target_agent),
        Some(target_agent),
        trigger,
        &ctx,
    )
    .map_err(|err| {
        ApiError::unprocessable(
            ApiErrorCode::AgentUnavailable,
            err.to_string(),
            json!({ "target_agent": target_agent.as_str() }),
        )
    })
}

#[allow(clippy::too_many_arguments)]
fn resolve_working_dir(
    repo_root: &RepoRoot,
    worktrees_dir: &Path,
    workspace_id: &WorkspaceId,
    branch: &NonEmptyText,
    node_id: &NodeId,
    node_dir: &RelDirPath,
    eff_git: GitMode,
    sparse_dirs: Option<&[RelDirPath]>,
) -> Result<std::path::PathBuf, ApiError> {
    match eff_git {
        GitMode::PerNodeWorktree => {
            let wt_root = ensure_node_worktree(
                repo_root,
                worktrees_dir,
                workspace_id,
                branch,
                node_id,
                sparse_dirs,
            )
            .map_err(|err| ApiError::internal(format!("git worktree setup failed: {err}")))?;
            let dir = if node_dir.is_root() {
                wt_root
            } else {
                wt_root.join(node_dir.as_str())
            };
            std::fs::create_dir_all(&dir).map_err(|err| {
                ApiError::internal(format!(
                    "failed ensuring node working directory '{}': {err}",
                    dir.display()
                ))
            })?;
            Ok(dir)
        }
        GitMode::SingleWorktree | GitMode::Inherit => Ok(node_abs_dir(repo_root, node_dir)),
    }
}

/// Computes the opening terminal envelopes for a launch:
/// - `Fresh`: full `SessionBrief`, followed by optional BOSS prompt/focus.
/// - `ContinueLastInDir`: skips re-pasting the full brief and sends a concise delta-only
///   `SessionResumed` notice only when external diff, handoff, or governance digest changed,
///   followed by optional BOSS prompt/focus.
#[allow(clippy::too_many_arguments)]
fn session_opening_messages(
    node_id: &NodeId,
    start_mode: SessionStartMode,
    brief: NonEmptyText,
    diff_summary: Option<&str>,
    handoff_summary: Option<&str>,
    governance_changed: bool,
    boss: BossProfile,
    initial_prompt: Option<&str>,
    focus_path: Option<RelDirPath>,
    image_paths: Vec<NonEmptyText>,
    now: TimestampMs,
) -> Vec<QueuedTerminalMessage> {
    let mut messages = Vec::new();
    match start_mode {
        SessionStartMode::Fresh => {
            messages.push(QueuedTerminalMessage {
                rendered: Envelope {
                    sender: SenderIdentity::system(SystemEventKind::SessionBrief),
                    recipient: node_id.clone(),
                    body: brief,
                    active_order_id: None,
                    image_attachments: Vec::new(),
                    created_at: now,
                }
                .format_rendered(),
                is_boss: true,
            });
        }
        SessionStartMode::ContinueLastInDir => {
            if let Some(delta_body) =
                build_resumed_delta_notice(diff_summary, handoff_summary, governance_changed, boss)
            {
                messages.push(QueuedTerminalMessage {
                    rendered: Envelope {
                        sender: SenderIdentity::system(SystemEventKind::SessionResumed),
                        recipient: node_id.clone(),
                        body: delta_body,
                        active_order_id: None,
                        image_attachments: Vec::new(),
                        created_at: now,
                    }
                    .format_rendered(),
                    is_boss: true,
                });
            }
        }
    }

    let boss_body = initial_prompt
        .and_then(|p| NonEmptyText::parse(p).ok())
        .or_else(|| {
            focus_path.as_ref().map(|path| {
                NonEmptyText::parse(&format!("I opened this terminal from `{path}`."))
                    .expect("non-empty literal")
            })
        });
    if let Some(body) = boss_body {
        let trigger = if focus_path.is_some() {
            BossTrigger::RightClickOpen
        } else {
            BossTrigger::DirectTerminal
        };
        messages.push(QueuedTerminalMessage {
            rendered: Envelope {
                sender: SenderIdentity::boss(trigger, focus_path),
                recipient: node_id.clone(),
                body,
                active_order_id: None,
                image_attachments: image_paths,
                created_at: now,
            }
            .format_rendered(),
            is_boss: true,
        });
    }
    messages
}

fn build_resumed_delta_notice(
    diff_summary: Option<&str>,
    handoff_summary: Option<&str>,
    governance_changed: bool,
    boss: BossProfile,
) -> Option<NonEmptyText> {
    let mut sections = Vec::new();
    if governance_changed {
        sections.extend(boss.agent_instructions());
        sections.push(
            "Governance or charter files changed since your last turn; review `.mellos/CHARTER.md` before editing."
                .to_owned(),
        );
    }
    if let Some(handoff) = handoff_summary.map(str::trim).filter(|s| !s.is_empty()) {
        sections.push(format!("Updated HANDOFF.md:\n{handoff}"));
    }
    if let Some(diff) = diff_summary.map(str::trim).filter(|s| !s.is_empty()) {
        sections.push(format!("External git diff since your last turn:\n{diff}"));
    }
    if sections.is_empty() {
        return None;
    }
    NonEmptyText::parse(&format!(
        "Resumed conversation in this directory. Updates since last turn:\n\n{}",
        sections.join("\n\n")
    ))
    .ok()
}

fn spawn_pty_exit_monitor(
    orchestrator: Arc<Orchestrator>,
    workspace_id: WorkspaceId,
    branch: NonEmptyText,
    node_id: NodeId,
    pty_id: PtyId,
    mut exit_rx: tokio::sync::watch::Receiver<Option<mellos_pty::protocol::PtyExitInfo>>,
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
        let crashed = exit_status
            .as_ref()
            .is_some_and(|st| st.exit_code.unwrap_or(-1) != 0);
        let reason = exit_status.map(|st| st.reason.as_str().to_owned());

        let now = now_timestamp_ms();
        let event_opt = orchestrator
            .with_workspace_mut(&workspace_id, |ws| {
                {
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
                }
                let evt = orchestrator.node_runtime_changed_event(
                    ws,
                    &node_id,
                    crashed,
                    if crashed { reason } else { None },
                );
                let _ = orchestrator.persist_node_session(ws, &node_id, now);
                Ok(evt)
            })
            .ok()
            .flatten();

        if let Some(evt) = event_opt {
            orchestrator
                .auth
                .agent_tokens()
                .revoke_node(&workspace_id, &branch, &node_id);
            let _ = orchestrator.events.publish(workspace_id, evt);
        }
    });
}

fn compile_node_session_brief(
    ws: &WorkspaceContext,
    node_id: &NodeId,
    external_git_diff_summary: Option<String>,
    mellos_bin: &Path,
    boss: BossProfile,
) -> Result<NonEmptyText, ApiError> {
    let mut ancestor_ids = ws.config.topology.ancestors_of(node_id);
    ancestor_ids.reverse();
    let ancestor_charters = ancestor_ids
        .into_iter()
        .map(|anc| {
            let text = ws
                .config
                .node_docs
                .get(&anc)
                .map(|d| d.charter_md.clone())
                .unwrap_or_default();
            (anc, text)
        })
        .collect();

    let docs = ws.config.node_docs.get(node_id);
    let node_charter = docs.map(|d| d.charter_md.clone()).unwrap_or_default();
    let recent_decisions = docs
        .map(|d| recent_decision_lines(&d.decisions_md, 10))
        .unwrap_or_default();
    let handoff_summary = docs.and_then(|d| d.handoff_md.clone()).or_else(|| {
        ws.nodes_runtime
            .get(node_id)
            .and_then(|l| l.handoff_summary.as_ref().map(|s| s.as_str().to_owned()))
    });

    let input = CharterInput {
        project_name: ws.config.project.name.clone(),
        node_id: node_id.clone(),
        global_standards: ws.config.standards_md.clone(),
        ancestor_charters,
        node_charter,
        recent_decisions,
        handoff_summary,
        external_git_diff_summary,
        mellos_command: format!("\"{}\"", mellos_bin.display()),
        boss,
    };

    let brief = compile_charter_brief(&ws.config.topology, &input)
        .map_err(|err| ApiError::internal(format!("charter compile failed: {err}")))?;
    NonEmptyText::parse(&brief.markdown)
        .map_err(|err| ApiError::internal(format!("charter brief is empty: {err}")))
}

fn build_handoff_doc(
    ws: &WorkspaceContext,
    node_id: &NodeId,
    summary_lines: Option<&[String]>,
    reason: Option<&str>,
) -> Result<HandoffDocument, ApiError> {
    if let Some(lines) = summary_lines {
        return HandoffDocument::from_strict_lines(lines).map_err(|err| {
            ApiError::invalid_request(format!("invalid handoff summary_lines: {err}"))
        });
    }

    let display = ws.config.topology.get(node_id).map_or_else(
        || node_id.as_str().to_owned(),
        |n| n.display_name().as_str().to_owned(),
    );
    let ctx = HandoffContext {
        node_id: node_id.clone(),
        reason: NonEmptyText::parse(reason.unwrap_or("context_compaction")).expect("non-empty"),
        current_objective: Some(format!("Continue chartered work in {display}")),
        open_orders: Vec::new(),
        active_thoughts: Vec::new(),
        changed_files: Vec::new(),
        extra_notes: vec!["Honor CHARTER.md boundaries and open work orders".to_owned()],
    };
    Ok(HandoffDocument::synthesize(&ctx))
}

fn build_popup_url(
    workspace_id: &WorkspaceId,
    node_id: &NodeId,
    clicked_rel_path: Option<&str>,
) -> String {
    let encoded_node = utf8_percent_encode(node_id.as_str(), NON_ALPHANUMERIC).to_string();
    match clicked_rel_path {
        Some(rel) if !rel.is_empty() => {
            let encoded_path = utf8_percent_encode(rel, NON_ALPHANUMERIC).to_string();
            format!(
                "index.html?mode=popup&workspace={}&node={encoded_node}&clicked_path={encoded_path}",
                workspace_id.as_str()
            )
        }
        _ => format!(
            "index.html?mode=popup&workspace={}&node={encoded_node}",
            workspace_id.as_str()
        ),
    }
}

fn normalize_windows_path(raw: &str) -> String {
    raw.trim()
        .replace('\\', "/")
        .trim_end_matches('/')
        .to_owned()
}

fn prefix_match_len(abs_norm: &str, root_norm: &str) -> Option<usize> {
    let root_clean = root_norm.trim_end_matches('/');
    let (a, r) = if cfg!(windows) {
        (
            abs_norm.to_ascii_lowercase(),
            root_clean.to_ascii_lowercase(),
        )
    } else {
        (abs_norm.to_owned(), root_clean.to_owned())
    };
    if a == r {
        return Some(r.len());
    }
    if a.starts_with(&format!("{r}/")) {
        return Some(r.len());
    }
    None
}

fn relative_dir_from_abs(
    abs_norm: &str,
    root_norm: &str,
    is_file: bool,
) -> (RelDirPath, Option<String>) {
    let root_clean = root_norm.trim_end_matches('/');
    if abs_norm.len() <= root_clean.len() {
        return (RelDirPath::root(), None);
    }
    let rel_raw = abs_norm[root_clean.len()..].trim_start_matches('/');
    if rel_raw.is_empty() {
        return (RelDirPath::root(), None);
    }
    let dir_part = if is_file {
        rel_raw.rsplit_once('/').map_or("", |(parent, _)| parent)
    } else {
        rel_raw
    };
    let rel_dir = if dir_part.is_empty() {
        RelDirPath::root()
    } else {
        RelDirPath::parse(dir_part).unwrap_or_else(|_| RelDirPath::root())
    };
    (rel_dir, Some(rel_raw.to_owned()))
}

/// Helper used by governance actions to look up recent work orders & thoughts for a workspace.
pub(crate) fn load_branch_thoughts_and_orders(
    orchestrator: &Orchestrator,
    workspace_id: &WorkspaceId,
    branch: &NonEmptyText,
) -> Result<
    (
        Vec<mellos_core::data::thought::Thought>,
        Vec<mellos_core::data::work_order::WorkOrder>,
    ),
    ApiError,
> {
    let conn = orchestrator
        .store
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let thoughts = ThoughtRepository::new(conn.conn()).list_for_branch(workspace_id, branch)?;
    let orders = WorkOrderRepository::new(conn.conn()).list_for_branch(workspace_id, branch)?;
    Ok((thoughts, orders))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn opening_messages_send_full_brief_on_fresh_and_delta_only_on_resume() {
        let node = NodeId::parse("source/game-core").expect("node");
        let brief =
            NonEmptyText::parse("# Full Mellos Session Brief\nLong charter...").expect("brief");
        let now = TimestampMs::from_epoch_ms(1_700_000_000_000);

        // Fresh launch sends full SessionBrief.
        let fresh = session_opening_messages(
            &node,
            SessionStartMode::Fresh,
            brief.clone(),
            None,
            None,
            false,
            BossProfile::default(),
            None,
            None,
            Vec::new(),
            now,
        );
        assert_eq!(fresh.len(), 1);
        assert!(fresh[0].is_boss);
        assert!(fresh[0].rendered.contains("SYSTEM:session_brief"));
        assert!(fresh[0].rendered.contains("Full Mellos Session Brief"));

        // Resume with no delta and no BOSS prompt sends zero messages (no re-pasted brief).
        let resume_quiet = session_opening_messages(
            &node,
            SessionStartMode::ContinueLastInDir,
            brief.clone(),
            None,
            None,
            false,
            BossProfile::default(),
            None,
            None,
            Vec::new(),
            now,
        );
        assert_eq!(resume_quiet.len(), 0);

        // Resume with external diff + governance change sends concise SessionResumed delta only.
        let resume_delta = session_opening_messages(
            &node,
            SessionStartMode::ContinueLastInDir,
            brief,
            Some(" Source/GameCore/Combat/Hit.cpp | 2 +-"),
            None,
            true,
            BossProfile {
                language: Some(mellos_core::data::language::BossLanguage::SimplifiedChinese),
                familiarity: None,
            },
            Some("Continue combat refactor"),
            None,
            Vec::new(),
            now,
        );
        assert_eq!(resume_delta.len(), 2);
        assert!(resume_delta[0].rendered.contains("SYSTEM:session_resumed"));
        assert!(resume_delta[0].rendered.contains("Simplified Chinese"));
        assert!(
            !resume_delta[0]
                .rendered
                .contains("Full Mellos Session Brief")
        );
        assert!(
            resume_delta[0]
                .rendered
                .contains("Governance or charter files changed")
        );
        assert!(resume_delta[0].rendered.contains("Hit.cpp"));
        assert!(resume_delta[1].rendered.contains("BOSS"));
        assert!(
            resume_delta[1]
                .rendered
                .contains("Continue combat refactor")
        );
    }
}
