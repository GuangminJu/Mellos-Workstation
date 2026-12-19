use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use mellos_adapters::generic::CustomAgentRegistry;
use mellos_core::data::boss_profile::BossFamiliarity;
use mellos_core::data::identity::BossTrigger;
use mellos_core::data::language::BossLanguage;
use mellos_core::data::node::{AgentKind, BoundaryLevel, ManagedNode, NodeId};
use mellos_core::data::paths::RepoRoot;
use mellos_core::data::thought::{
    NodeGateState, NodeRuntimeState, ParticipationMode, ThoughtStatus,
};
use mellos_core::data::timestamp::TimestampMs;
use mellos_core::data::waiver::Waiver;
use mellos_core::rules::pulse_routing::{NodePulse, compute_tree_pulses};
use mellos_core::rules::voice_policy::{VoiceEvent, VoicePriority};
use mellos_pty::protocol::PtyId;
use mellos_pty::registry::PtyRegistry;
use mellos_store::approvals::ApprovalRepository;
use mellos_store::db::StoreConnection;
use mellos_store::metrics_repo::AntiDemoFindingRecord;
use mellos_store::sessions::{SessionKey, SessionRecord, SessionRepository};
use mellos_store::thoughts::ThoughtRepository;
use mellos_store::work_orders::WorkOrderRepository;
use mellos_store::workspaces::{WorkspaceId, WorkspaceRecord, WorkspaceRepository};
use mellos_voice::announce_queue::{AnnounceQueue, EnqueueOutcome};
use mellos_voice::remote_provider::{PreparedVoiceProfile, SystemEnvLookup, VoiceProviderSlot};
use mellos_voice::winrt_tts::WinRtTtsWorker;
use serde::Serialize;
use serde_json::json;
use tokio::sync::mpsc;

use crate::api_error::{ApiError, ApiErrorCode};
use crate::branch_watcher::{
    WorkspaceWatchSignal, WorkspaceWatcherHandle, spawn_workspace_watcher,
};
use crate::build_runner::BuildRunner;
use crate::dto::{
    DependencyEdgeDto, TreeNodeDto, TreeNodeViewInput, UnmanagedDirDto, VoiceConfigDto,
    WorkspaceSummaryDto, compute_dependency_edges, effective_git_mode,
};
use crate::events::{AncestorPulseUpdate, EventHub, ServerEvent};
use crate::git_ops::{detect_current_branch, head_commit_short};
use crate::id_gen::{now_timestamp_ms, workspace_id_for_root};
use crate::runtime_files::RuntimePaths;
use crate::security::DaemonAuth;
use crate::subtree_lock::SubtreeWriteLock;
use crate::workspace_loader::{
    LoadedWorkspaceConfig, initialize_minimal_workspace, load_workspace_from_disk,
};

#[derive(Debug, Clone, Serialize)]
pub struct BossInboxEvent {
    pub id: String,
    pub message: String,
    pub trigger: BossTrigger,
    pub created_at: TimestampMs,
}

#[derive(Debug, Clone)]
pub struct StoredScreenshot {
    pub attachment_id: String,
    pub node_id: NodeId,
    pub file_path: PathBuf,
    pub mime_type: String,
    pub size_bytes: usize,
}

#[derive(Debug, Clone)]
pub struct NodeLiveState {
    pub runtime_state: NodeRuntimeState,
    pub gate_state: NodeGateState,
    pub active_agent: Option<AgentKind>,
    pub active_pty_id: Option<PtyId>,
    pub session_id: Option<mellos_core::data::text::NonEmptyText>,
    pub last_seen_commit: Option<mellos_core::data::text::NonEmptyText>,
    /// Full hash of the commit the current session started from in the node's git root,
    /// advanced only by Scope Gate commits; the gate judges every change since it.
    pub base_commit: Option<mellos_core::data::text::NonEmptyText>,
    /// Pre-existing dirty/untracked out-of-scope file SHA-256 digests snapshotted at session start
    /// (and gate-commit advancement) in `single_worktree` mode so untouched BOSS edits do not block.
    pub baseline_external_digests: BTreeMap<String, Option<[u8; 32]>>,
    /// SHA-256 digest of the last compiled `SessionBrief` delivered to this node, used to detect
    /// governance changes on `ContinueLastInDir` session resume.
    pub last_brief_digest: Option<[u8; 32]>,
    pub handoff_summary: Option<mellos_core::data::text::NonEmptyText>,
    pub last_active_at: TimestampMs,
    pub crash_recovery_pending: bool,
    pub boss_inbox: Vec<BossInboxEvent>,
}

impl NodeLiveState {
    #[must_use]
    pub fn dormant_for(node: &ManagedNode, now: TimestampMs) -> Self {
        Self {
            runtime_state: NodeRuntimeState::Dormant,
            gate_state: NodeGateState::Open,
            active_agent: node.agent().cloned(),
            active_pty_id: None,
            session_id: None,
            last_seen_commit: None,
            base_commit: None,
            baseline_external_digests: BTreeMap::new(),
            last_brief_digest: None,
            handoff_summary: None,
            last_active_at: now,
            crash_recovery_pending: false,
            boss_inbox: Vec::new(),
        }
    }
}

#[derive(Debug)]
pub struct WorkspaceContext {
    pub id: WorkspaceId,
    pub repo_root: RepoRoot,
    pub branch: mellos_core::data::text::NonEmptyText,
    pub config: LoadedWorkspaceConfig,
    pub topology_error: Option<String>,
    /// Set when governance files on disk differ from the applied configuration. Disk edits
    /// take effect only when the BOSS applies them, so an agent cannot widen its own scope.
    pub disk_config_pending: Option<String>,
    pub participation_mode: ParticipationMode,
    pub boss_familiarity: Option<BossFamiliarity>,
    pub emergency_brake_active: bool,
    pub emergency_brake_reason: Option<mellos_core::data::text::NonEmptyText>,
    pub nodes_runtime: BTreeMap<NodeId, NodeLiveState>,
    /// Tracks the branch on which each node most recently spawned an agent CLI process in-memory,
    /// guarding `single_worktree` `ContinueLastInDir` against cross-branch session reuse.
    pub last_launched_branch_by_node: BTreeMap<NodeId, mellos_core::data::text::NonEmptyText>,
    pub attachments: BTreeMap<String, StoredScreenshot>,
    pub announce_queue: AnnounceQueue,
    pub voice_slot: VoiceProviderSlot,
    pub boundary_blocks_count: BTreeMap<NodeId, u32>,
    pub last_anti_demo_findings: BTreeMap<NodeId, Vec<AntiDemoFindingRecord>>,
    pub watcher: Option<WorkspaceWatcherHandle>,
}

#[derive(Debug, Clone, Serialize)]
pub struct TreeSnapshotResponse {
    pub workspace: WorkspaceSummaryDto,
    pub root_node_id: NodeId,
    pub nodes: Vec<TreeNodeDto>,
    pub unmanaged_dirs: Vec<UnmanagedDirDto>,
    pub dependency_edges: Vec<DependencyEdgeDto>,
    pub topology_error: Option<String>,
    pub disk_config_pending: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct OpenWorkspaceResponse {
    pub workspace: WorkspaceSummaryDto,
    pub initialized: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct ReloadWorkspaceResponse {
    pub reloaded: bool,
    pub node_count: usize,
    pub reloaded_at: TimestampMs,
}

/// Explicit direct-reaction daemon orchestrator (zero callback soup, zero grab-bags).
#[derive(Debug)]
pub struct Orchestrator {
    pub(crate) paths: RuntimePaths,
    pub(crate) auth: Arc<DaemonAuth>,
    pub(crate) store: Arc<Mutex<StoreConnection>>,
    pub(crate) pty_registry: Arc<PtyRegistry>,
    pub(crate) terminal_mailboxes: Arc<crate::terminal_delivery::TerminalMailboxes>,
    pub(crate) events: Arc<EventHub>,
    pub(crate) build_runner: BuildRunner,
    pub(crate) subtree_locks: Mutex<BTreeMap<WorkspaceId, Arc<SubtreeWriteLock>>>,
    pub(crate) merge_locks: Mutex<BTreeMap<WorkspaceId, Arc<Mutex<()>>>>,
    pub(crate) custom_agents: CustomAgentRegistry,
    pub(crate) daemon_port: u16,
    pub(crate) mellos_bin: PathBuf,
    pub(crate) watch_tx: mpsc::UnboundedSender<WorkspaceWatchSignal>,
    pub(crate) tts_worker: Option<Arc<WinRtTtsWorker>>,
    pub(crate) workspaces: Mutex<BTreeMap<WorkspaceId, WorkspaceContext>>,
    pub(crate) boss_language: Mutex<Option<BossLanguage>>,
    stop_requested: tokio::sync::Notify,
}

#[derive(Debug)]
pub struct OrchestratorInit {
    pub paths: RuntimePaths,
    pub auth: Arc<DaemonAuth>,
    pub store: Arc<Mutex<StoreConnection>>,
    pub pty_registry: Arc<PtyRegistry>,
    pub events: Arc<EventHub>,
    pub custom_agents: CustomAgentRegistry,
    pub daemon_port: u16,
    pub mellos_bin: PathBuf,
    pub watch_tx: mpsc::UnboundedSender<WorkspaceWatchSignal>,
    pub tts_worker: Option<Arc<WinRtTtsWorker>>,
    pub boss_language: Option<BossLanguage>,
}

impl Orchestrator {
    #[must_use]
    pub fn new(init: OrchestratorInit) -> Self {
        let build_runner = BuildRunner::new(Arc::clone(&init.events), Arc::clone(&init.store));
        Self {
            paths: init.paths,
            auth: init.auth,
            store: init.store,
            pty_registry: init.pty_registry,
            terminal_mailboxes: Arc::default(),
            events: init.events,
            build_runner,
            subtree_locks: Mutex::new(BTreeMap::new()),
            merge_locks: Mutex::new(BTreeMap::new()),
            custom_agents: init.custom_agents,
            daemon_port: init.daemon_port,
            mellos_bin: init.mellos_bin,
            watch_tx: init.watch_tx,
            tts_worker: init.tts_worker,
            workspaces: Mutex::new(BTreeMap::new()),
            boss_language: Mutex::new(init.boss_language),
            stop_requested: tokio::sync::Notify::new(),
        }
    }

    /// Asks the process hosting this daemon to shut it down.
    pub fn request_stop(&self) {
        self.stop_requested.notify_one();
    }

    /// Completes once [`Self::request_stop`] has been called.
    pub async fn stop_requested(&self) {
        self.stop_requested.notified().await;
    }

    #[must_use]
    pub fn auth(&self) -> &Arc<DaemonAuth> {
        &self.auth
    }

    #[must_use]
    pub fn events(&self) -> &Arc<EventHub> {
        &self.events
    }

    #[must_use]
    pub fn pty_registry(&self) -> &Arc<PtyRegistry> {
        &self.pty_registry
    }

    #[must_use]
    pub fn build_runner(&self) -> &BuildRunner {
        &self.build_runner
    }

    #[must_use]
    pub fn subtree_lock_for(&self, workspace_id: &WorkspaceId) -> Arc<SubtreeWriteLock> {
        let mut guard = self
            .subtree_locks
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        Arc::clone(
            guard
                .entry(workspace_id.clone())
                .or_insert_with(|| Arc::new(SubtreeWriteLock::new())),
        )
    }

    #[must_use]
    pub(crate) fn workspace_merge_lock(&self, workspace_id: &WorkspaceId) -> Arc<Mutex<()>> {
        let mut guard = self
            .merge_locks
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        Arc::clone(
            guard
                .entry(workspace_id.clone())
                .or_insert_with(|| Arc::new(Mutex::new(()))),
        )
    }

    pub(crate) fn terminal_delivery_status_for(
        &self,
        live: Option<&NodeLiveState>,
    ) -> crate::terminal_delivery::TerminalDeliveryStatus {
        live.and_then(|l| l.active_pty_id.as_ref())
            .map(|pty_id| self.terminal_mailboxes.status(pty_id))
            .unwrap_or_default()
    }

    pub(crate) fn node_runtime_changed_event(
        &self,
        ws: &WorkspaceContext,
        node_id: &NodeId,
        failover_recommended: bool,
        error_reason: Option<String>,
    ) -> Option<ServerEvent> {
        let live = ws.nodes_runtime.get(node_id)?;
        let delivery = self.terminal_delivery_status_for(Some(live));
        Some(ServerEvent::NodeRuntimeChanged {
            node_id: node_id.clone(),
            branch: ws.branch.as_str().to_owned(),
            runtime_state: live.runtime_state,
            gate_state: effective_gate_state(
                ws.emergency_brake_active,
                ws.emergency_brake_reason.as_ref(),
                &live.gate_state,
            ),
            agent: live.active_agent.clone(),
            active_pty_id: live.active_pty_id.as_ref().map(|p| p.as_str().to_owned()),
            awaiting_boss_key: delivery.awaiting_boss_key,
            queued_terminal_messages: delivery.queued_messages,
            session_id: live.session_id.as_ref().map(|s| s.as_str().to_owned()),
            failover_recommended,
            error_reason,
        })
    }

    pub(crate) fn publish_node_runtime_changed(
        &self,
        workspace_id: &WorkspaceId,
        node_id: &NodeId,
    ) {
        let evt = self
            .with_workspace(workspace_id, |ws| {
                Ok(self.node_runtime_changed_event(ws, node_id, false, None))
            })
            .ok()
            .flatten();
        if let Some(evt) = evt {
            let _ = self.events.publish(workspace_id.clone(), evt);
        }
    }

    /// Re-opens all persisted workspaces from SQLite WAL on daemon startup/reboot.
    pub fn restore_persisted_workspaces(&self) -> Result<(), mellos_store::error::StoreError> {
        let records = {
            let conn = self
                .store
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            WorkspaceRepository::new(conn.conn()).list()?
        };

        for rec in records {
            let root = rec.repo_root.as_str();
            if !PathBuf::from(root)
                .join(".mellos")
                .join("project.toml")
                .exists()
            {
                eprintln!("mellosd: workspace '{root}' not restored: .mellos/project.toml is gone");
                continue;
            }
            if let Err(err) = self.open_workspace(root, false, None) {
                eprintln!("mellosd: workspace '{root}' not restored: {}", err.message);
            }
        }
        Ok(())
    }

    /// Lists summaries for all open workspaces.
    pub fn list_workspaces(&self) -> Result<Vec<WorkspaceSummaryDto>, ApiError> {
        let guard = self
            .workspaces
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let mut summaries = Vec::with_capacity(guard.len());
        for ws in guard.values() {
            summaries.push(self.build_workspace_summary(ws)?);
        }
        Ok(summaries)
    }

    /// Opens (and optionally initializes) a workspace, hydrating persisted SQLite WAL state
    /// including crash recovery, active pulses, Soft-Pauses, and Emergency Brake.
    pub fn open_workspace(
        &self,
        raw_repo_root: &str,
        initialize_if_missing: bool,
        default_agent: Option<AgentKind>,
    ) -> Result<OpenWorkspaceResponse, ApiError> {
        let repo_root = RepoRoot::parse(raw_repo_root)
            .map_err(|err| ApiError::invalid_request(format!("invalid repo_root: {err}")))?;
        let root_path = PathBuf::from(repo_root.as_str());
        if !root_path.is_dir() {
            return Err(ApiError::invalid_request(format!(
                "repo_root '{}' does not exist or is not a directory",
                repo_root.as_str()
            )));
        }

        let mut initialized = false;
        let project_toml_path = root_path.join(".mellos").join("project.toml");
        if !project_toml_path.exists() {
            if !initialize_if_missing {
                return Err(ApiError::unprocessable(
                    ApiErrorCode::TopologyValidationFailed,
                    format!("missing .mellos/project.toml in '{}'", repo_root.as_str()),
                    json!({ "repo_root": repo_root.as_str() }),
                ));
            }
            let name = root_path
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("Workspace");
            let agent = default_agent.unwrap_or(AgentKind::Agy);
            initialize_minimal_workspace(&repo_root, name, &agent).map_err(|err| {
                ApiError::internal(format!("failed initializing workspace: {err}"))
            })?;
            initialized = true;
        }

        let loaded = load_workspace_from_disk(&repo_root).map_err(|err| {
            ApiError::unprocessable(
                ApiErrorCode::TopologyValidationFailed,
                err.to_string(),
                json!({ "repo_root": repo_root.as_str() }),
            )
        })?;

        let workspace_id = workspace_id_for_root(&repo_root);
        let branch = detect_current_branch(&repo_root);
        let now = now_timestamp_ms();

        let (persisted_ws, persisted_sessions) = self.upsert_and_hydrate_workspace_record(
            &workspace_id,
            &repo_root,
            &branch,
            &loaded,
            now,
        )?;

        let mut nodes_runtime = build_hydrated_node_states(&loaded, &persisted_sessions, now);

        let voice_profile = prepare_voice_profile_with_fallback(&loaded.project.voice);
        let watcher = match spawn_workspace_watcher(
            workspace_id.clone(),
            &repo_root,
            self.watch_tx.clone(),
        ) {
            Ok(handle) => Some(handle),
            Err(err) => {
                eprintln!(
                    "mellosd: branch switches and governance edits in '{repo_root}' go unnoticed: {err}"
                );
                None
            }
        };

        let summary = {
            let mut guard = self
                .workspaces
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let mut last_launched_branch_by_node = BTreeMap::new();
            if let Some(existing_ctx) = guard.get(&workspace_id) {
                preserve_live_sessions(&mut nodes_runtime, &existing_ctx.nodes_runtime);
                last_launched_branch_by_node.clone_from(&existing_ctx.last_launched_branch_by_node);
            }

            let ctx = WorkspaceContext {
                id: workspace_id.clone(),
                repo_root,
                branch,
                config: loaded,
                topology_error: None,
                disk_config_pending: None,
                participation_mode: persisted_ws.participation_mode,
                boss_familiarity: persisted_ws.boss_familiarity,
                emergency_brake_active: persisted_ws.emergency_brake_active,
                emergency_brake_reason: persisted_ws.emergency_brake_reason,
                nodes_runtime,
                last_launched_branch_by_node,
                attachments: BTreeMap::new(),
                announce_queue: AnnounceQueue::new_default(),
                voice_slot: VoiceProviderSlot::new(voice_profile),
                boundary_blocks_count: BTreeMap::new(),
                last_anti_demo_findings: BTreeMap::new(),
                watcher,
            };
            let summary = self.build_workspace_summary(&ctx)?;
            guard.insert(workspace_id, ctx);
            summary
        };

        Ok(OpenWorkspaceResponse {
            workspace: summary,
            initialized,
        })
    }

    fn upsert_and_hydrate_workspace_record(
        &self,
        workspace_id: &WorkspaceId,
        repo_root: &RepoRoot,
        branch: &mellos_core::data::text::NonEmptyText,
        loaded: &LoadedWorkspaceConfig,
        now: TimestampMs,
    ) -> Result<(WorkspaceRecord, Vec<SessionRecord>), ApiError> {
        let already_loaded = self
            .workspaces
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .contains_key(workspace_id);

        let conn = self
            .store
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let ws_repo = WorkspaceRepository::new(conn.conn());
        let existing = ws_repo.get(workspace_id)?;

        let ws_record = if let Some(mut rec) = existing {
            rec.name = loaded.project.name.clone();
            rec.active_branch = branch.clone();
            rec.updated_at = now;
            ws_repo.upsert(&rec)?;
            rec
        } else {
            let rec = WorkspaceRecord {
                id: workspace_id.clone(),
                name: loaded.project.name.clone(),
                repo_root: repo_root.clone(),
                active_branch: branch.clone(),
                participation_mode: loaded.project.governance.default_participation,
                emergency_brake_active: false,
                emergency_brake_reason: None,
                boss_familiarity: None,
                created_at: now,
                updated_at: now,
            };
            ws_repo.upsert(&rec)?;
            rec
        };

        let sess_repo = SessionRepository::new(conn.conn());
        if !already_loaded {
            let _ = sess_repo.mark_orphaned_working_sessions_for_recovery(workspace_id, now)?;
        }
        let sessions = sess_repo.list_for_branch(workspace_id, branch)?;
        Ok((ws_record, sessions))
    }

    /// Transactionally reloads `.mellos/` configuration (`Verify -> Prepare -> Commit`).
    /// On verification failure, retains the previous valid topology and returns `422`.
    pub fn reload_workspace(
        &self,
        workspace_id: &WorkspaceId,
    ) -> Result<ReloadWorkspaceResponse, ApiError> {
        let repo_root = self.with_workspace(workspace_id, |ws| Ok(ws.repo_root.clone()))?;

        match load_workspace_from_disk(&repo_root) {
            Ok(next_config) => {
                let now = now_timestamp_ms();
                let (node_count, tree_event) = self.with_workspace_mut(workspace_id, |ws| {
                    ws.config = next_config;
                    ws.topology_error = None;
                    ws.disk_config_pending = None;
                    sync_node_runtime_map(ws, now);
                    let node_count = ws.config.topology.nodes().count();
                    let snap = self.build_tree_snapshot_locked(ws)?;
                    Ok((node_count, tree_updated_event(&snap)))
                })?;
                let _ = self.events.publish(workspace_id.clone(), tree_event);
                Ok(ReloadWorkspaceResponse {
                    reloaded: true,
                    node_count,
                    reloaded_at: now,
                })
            }
            Err(err) => {
                let msg = err.to_string();
                let _ = self.with_workspace_mut(workspace_id, |ws| {
                    ws.topology_error = Some(msg.clone());
                    Ok(())
                });
                Err(ApiError::unprocessable(
                    ApiErrorCode::TopologyValidationFailed,
                    msg,
                    json!({ "workspace_id": workspace_id.as_str() }),
                ))
            }
        }
    }

    /// Records whether governance files on disk now differ from the applied configuration,
    /// without applying them.
    pub fn note_disk_config_change(&self, workspace_id: &WorkspaceId) -> Result<(), ApiError> {
        let repo_root = self.with_workspace(workspace_id, |ws| Ok(ws.repo_root.clone()))?;
        let on_disk = load_workspace_from_disk(&repo_root);
        let evt = self.with_workspace_mut(workspace_id, |ws| {
            let pending = match &on_disk {
                Ok(cfg) if cfg.governance_digest == ws.config.governance_digest => None,
                Ok(_) => Some(
                    "Governance files changed on disk; they apply only when the BOSS reloads them."
                        .to_owned(),
                ),
                Err(err) => Some(format!(
                    "Governance files on disk are invalid and were not applied: {err}"
                )),
            };
            if pending == ws.disk_config_pending {
                return Ok(None);
            }
            ws.disk_config_pending = pending;
            let snap = self.build_tree_snapshot_locked(ws)?;
            Ok(Some(tree_updated_event(&snap)))
        })?;
        if let Some(evt) = evt {
            let _ = self.events.publish(workspace_id.clone(), evt);
        }
        Ok(())
    }

    /// Handles `.git/HEAD` changes: detects branch switch, suspends active PTYs, re-keys sessions,
    /// reloads topology for the new branch, and broadcasts `BranchSwitched` + `TreeUpdated`.
    pub fn handle_branch_check(&self, workspace_id: &WorkspaceId) {
        let check = self.with_workspace(workspace_id, |ws| {
            let detected = detect_current_branch(&ws.repo_root);
            Ok((ws.branch.clone(), detected, ws.repo_root.clone()))
        });
        let Ok((prev_branch, next_branch, repo_root)) = check else {
            return;
        };
        if prev_branch == next_branch {
            return;
        }

        let now = now_timestamp_ms();
        let next_config = load_workspace_from_disk(&repo_root);

        let (suspended_nodes, ptys_to_close, tree_event) = {
            let mut guard = self
                .workspaces
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let Some(ws) = guard.get_mut(workspace_id) else {
                return;
            };

            let mut suspended = Vec::new();
            let mut ptys = Vec::new();
            for (nid, live) in &mut ws.nodes_runtime {
                if let Some(pty_id) = live.active_pty_id.take() {
                    suspended.push(nid.clone());
                    ptys.push(pty_id);
                    live.runtime_state = NodeRuntimeState::Dormant;
                }
            }

            match next_config {
                Ok(cfg) => {
                    ws.config = cfg;
                    ws.topology_error = None;
                    ws.disk_config_pending = None;
                }
                Err(err) => ws.topology_error = Some(err.to_string()),
            }
            ws.branch = next_branch.clone();

            let persisted_sessions = {
                let conn = self
                    .store
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                if let Err(err) = WorkspaceRepository::new(conn.conn()).update_branch(
                    workspace_id,
                    &next_branch,
                    now,
                ) {
                    eprintln!(
                        "mellosd: branch '{next_branch}' of {} not persisted: {err}",
                        workspace_id.as_str()
                    );
                }
                SessionRepository::new(conn.conn())
                    .list_for_branch(workspace_id, &next_branch)
                    .unwrap_or_default()
            };

            ws.nodes_runtime = build_hydrated_node_states(&ws.config, &persisted_sessions, now);

            let tree_evt = self
                .build_tree_snapshot_locked(ws)
                .ok()
                .map(|snap| tree_updated_event(&snap));
            (suspended, ptys, tree_evt)
        };

        self.auth
            .agent_tokens()
            .revoke_branch(workspace_id, &prev_branch);
        for pty_id in ptys_to_close {
            let _ = self.pty_registry.shutdown_session(&pty_id);
        }

        let _ = self.events.publish(
            workspace_id.clone(),
            ServerEvent::BranchSwitched {
                previous_branch: prev_branch.as_str().to_owned(),
                current_branch: next_branch.as_str().to_owned(),
                suspended_nodes,
            },
        );
        if let Some(evt) = tree_event {
            let _ = self.events.publish(workspace_id.clone(), evt);
        }
    }

    /// Returns the complete validated tree snapshot for `GET /api/v1/workspaces/:id/tree`.
    pub fn get_tree_snapshot(
        &self,
        workspace_id: &WorkspaceId,
    ) -> Result<TreeSnapshotResponse, ApiError> {
        self.with_workspace(workspace_id, |ws| self.build_tree_snapshot_locked(ws))
    }

    /// Evaluates voice policy for an event, enqueues it in `AnnounceQueue`, broadcasts `VoiceAnnounce`,
    /// and dispatches native Windows TTS if configured and available.
    pub(crate) fn trigger_voice_event(
        &self,
        ws: &mut WorkspaceContext,
        event: &VoiceEvent,
        now: TimestampMs,
    ) -> bool {
        let outcome = ws.announce_queue.enqueue_event(
            &ws.config.project.voice,
            ws.participation_mode,
            event,
            now,
        );
        let utterance = match outcome {
            EnqueueOutcome::Queued { utterance } | EnqueueOutcome::Coalesced { utterance } => {
                utterance
            }
            EnqueueOutcome::Silent | EnqueueOutcome::DroppedCapacity { .. } => return false,
        };

        let priority_str = match utterance.priority {
            VoicePriority::Red => "red",
            VoicePriority::Approval => "approval",
            VoicePriority::WatchedYellow => "watched_yellow",
        };
        let provider_str = ws.config.project.voice.tts_provider.as_str();

        let _ = self.events.publish(
            ws.id.clone(),
            ServerEvent::VoiceAnnounce {
                utterance_id: utterance.utterance_id.as_str().to_owned(),
                node_id: utterance.node_id.clone(),
                node_display_name: utterance.display_name.as_str().to_owned(),
                priority: priority_str,
                spoken_text: utterance.spoken_text.as_str().to_owned(),
                provider: provider_str,
                state: "queued",
            },
        );

        if ws.config.project.voice.tts_provider == mellos_core::data::project::TtsProvider::WinRt
            && let Some(worker) = &self.tts_worker
            && let Some(next_utt) = ws.announce_queue.pop_next()
        {
            let _ = worker.submit(next_utt.to_speech_request());
        }

        true
    }

    /// Active waivers. SQLite is their only authority; `.mellos/waivers.toml` is an export.
    pub(crate) fn collect_active_waivers(
        &self,
        ws: &WorkspaceContext,
        now: TimestampMs,
    ) -> Result<Vec<Waiver>, ApiError> {
        let conn = self
            .store
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        Ok(ApprovalRepository::new(conn.conn()).list_active_waivers(&ws.id, now)?)
    }

    /// Publishes a `PulseChanged` event for `node_id` and all its ancestors.
    pub(crate) fn emit_pulse_changed(
        &self,
        ws: &WorkspaceContext,
        node_id: &NodeId,
        pulses: &BTreeMap<NodeId, NodePulse>,
    ) {
        let Some(node_pulse) = pulses.get(node_id) else {
            return;
        };
        let affected_ancestors = ws
            .config
            .topology
            .ancestors_of(node_id)
            .into_iter()
            .filter_map(|anc_id| {
                let p = pulses.get(&anc_id)?;
                Some(AncestorPulseUpdate {
                    node_id: anc_id,
                    effective_pulse: p.effective_color,
                    bubbled_red_count: p.subtree_open_red,
                    bubbled_yellow_count: p.subtree_open_yellow,
                })
            })
            .collect();

        let _ = self.events.publish(
            ws.id.clone(),
            ServerEvent::PulseChanged {
                node_id: node_id.clone(),
                own_pulse: node_pulse.own_color,
                effective_pulse: node_pulse.effective_color,
                affected_ancestors,
            },
        );
    }

    pub(crate) fn persist_node_session(
        &self,
        ws: &WorkspaceContext,
        node_id: &NodeId,
        now: TimestampMs,
    ) -> Result<(), ApiError> {
        let Some(live) = ws.nodes_runtime.get(node_id) else {
            return Ok(());
        };
        let Some(agent) = live.active_agent.clone().or_else(|| {
            ws.config
                .topology
                .get(node_id)
                .and_then(|n| n.agent().cloned())
        }) else {
            return Ok(());
        };
        let rec = SessionRecord {
            key: SessionKey {
                workspace_id: ws.id.clone(),
                branch: ws.branch.clone(),
                node_id: node_id.clone(),
            },
            agent,
            session_id: live.session_id.clone(),
            last_seen_commit: live.last_seen_commit.clone(),
            base_commit: live.base_commit.clone(),
            handoff_summary: live.handoff_summary.clone(),
            runtime_state: live.runtime_state,
            gate_state: live.gate_state.clone(),
            crash_recovery_pending: live.crash_recovery_pending,
            updated_at: now,
        };
        let conn = self
            .store
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        SessionRepository::new(conn.conn()).upsert(&rec)?;
        Ok(())
    }

    pub(crate) fn build_workspace_summary(
        &self,
        ws: &WorkspaceContext,
    ) -> Result<WorkspaceSummaryDto, ApiError> {
        let active_agent_count = ws
            .nodes_runtime
            .values()
            .filter(|n| n.active_pty_id.is_some())
            .count();
        let pending_boss_decisions = self.count_pending_boss_decisions(&ws.id, &ws.branch)?;

        Ok(WorkspaceSummaryDto {
            id: ws.id.clone(),
            name: ws.config.project.name.as_str().to_owned(),
            repo_root: ws.repo_root.as_str().to_owned(),
            branch: ws.branch.as_str().to_owned(),
            participation_mode: ws.participation_mode,
            boss_familiarity: ws.boss_familiarity,
            emergency_brake_active: ws.emergency_brake_active,
            emergency_brake_reason: ws
                .emergency_brake_reason
                .as_ref()
                .map(|r| r.as_str().to_owned()),
            max_active_agents: ws.config.project.concurrency.max_active_agents.get(),
            wake_policy: ws.config.project.concurrency.wake_policy,
            active_agent_count,
            pending_boss_decisions,
            voice_config: VoiceConfigDto::from_domain(&ws.config.project.voice),
        })
    }

    pub(crate) fn count_pending_boss_decisions(
        &self,
        workspace_id: &WorkspaceId,
        branch: &mellos_core::data::text::NonEmptyText,
    ) -> Result<usize, ApiError> {
        let conn = self
            .store
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let approvals = ApprovalRepository::new(conn.conn());
        let pending_deletes = approvals.list_pending_delete_approvals(workspace_id)?.len();
        let pending_waivers = approvals.list_pending_waivers(workspace_id)?.len();
        let open_reds = ThoughtRepository::new(conn.conn())
            .list_active_for_pulse_recovery(workspace_id, branch)?
            .into_iter()
            .filter(|t| {
                t.level() == mellos_core::data::thought::ThoughtLevel::Red
                    && matches!(t.status(), ThoughtStatus::Open)
            })
            .count();
        Ok(pending_deletes + pending_waivers + open_reds)
    }

    pub(crate) fn build_tree_snapshot_locked(
        &self,
        ws: &WorkspaceContext,
    ) -> Result<TreeSnapshotResponse, ApiError> {
        let (thoughts, orders) = {
            let conn = self
                .store
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let thoughts = ThoughtRepository::new(conn.conn())
                .list_active_for_pulse_recovery(&ws.id, &ws.branch)?;
            let orders =
                WorkOrderRepository::new(conn.conn()).list_for_branch(&ws.id, &ws.branch)?;
            (thoughts, orders)
        };

        let pulses = compute_tree_pulses(&ws.config.topology, &thoughts);
        let mut unread_counts: BTreeMap<NodeId, usize> = BTreeMap::new();
        for t in &thoughts {
            if matches!(t.status(), ThoughtStatus::Open) {
                *unread_counts.entry(t.node_id().clone()).or_insert(0) += 1;
            }
        }

        let mut nodes = Vec::with_capacity(ws.config.topology.nodes().count());
        for node in ws.config.topology.nodes() {
            let dto = self.build_node_dto(ws, node, &pulses, &unread_counts);
            nodes.push(dto);
        }

        let summary = self.build_workspace_summary(ws)?;
        let dependency_edges = compute_dependency_edges(&ws.config.topology, &orders);

        Ok(TreeSnapshotResponse {
            workspace: summary,
            root_node_id: ws.config.topology.root_id().clone(),
            nodes,
            unmanaged_dirs: ws.config.unmanaged_dirs.clone(),
            dependency_edges,
            topology_error: ws.topology_error.clone(),
            disk_config_pending: ws.disk_config_pending.clone(),
        })
    }

    pub(crate) fn build_node_dto(
        &self,
        ws: &WorkspaceContext,
        node: &ManagedNode,
        pulses: &BTreeMap<NodeId, NodePulse>,
        unread_counts: &BTreeMap<NodeId, usize>,
    ) -> TreeNodeDto {
        let eff_git = effective_git_mode(node, &ws.config.project);
        let live = ws.nodes_runtime.get(node.id());
        let delivery = self.terminal_delivery_status_for(live);
        let active_agent = live
            .and_then(|l| l.active_agent.clone())
            .or_else(|| node.agent().cloned());
        let boundary_level = BoundaryLevel::of(eff_git, node.agent_sandbox());
        let default_pulse = NodePulse {
            own_color: mellos_core::data::thought::PulseColor::Green,
            effective_color: mellos_core::data::thought::PulseColor::Green,
            own_open_red: 0,
            own_open_yellow: 0,
            subtree_open_red: 0,
            subtree_open_yellow: 0,
        };
        let pulse = pulses.get(node.id()).unwrap_or(&default_pulse);
        let has_handoff = ws
            .config
            .node_docs
            .get(node.id())
            .is_some_and(|d| d.handoff_md.is_some())
            || live.is_some_and(|l| l.handoff_summary.is_some());

        TreeNodeDto::build(TreeNodeViewInput {
            node,
            active_agent,
            parent_id: ws.config.topology.parent_of(node.id()).cloned(),
            children: ws.config.topology.children_of(node.id()).to_vec(),
            effective_git_mode: eff_git,
            boundary_level,
            runtime_state: live.map_or(NodeRuntimeState::Dormant, |l| l.runtime_state),
            gate_state: effective_gate_state(
                ws.emergency_brake_active,
                ws.emergency_brake_reason.as_ref(),
                live.map_or(&NodeGateState::Open, |l| &l.gate_state),
            ),
            pulse,
            unread_thoughts: unread_counts.get(node.id()).copied().unwrap_or(0),
            active_pty_id: live
                .and_then(|l| l.active_pty_id.as_ref().map(|p| p.as_str().to_owned())),
            awaiting_boss_key: delivery.awaiting_boss_key,
            queued_terminal_messages: delivery.queued_messages,
            session_id: live.and_then(|l| l.session_id.as_ref().map(|s| s.as_str().to_owned())),
            last_seen_commit: live
                .and_then(|l| l.last_seen_commit.as_ref().map(|c| c.as_str().to_owned())),
            has_handoff,
        })
    }

    /// Syncs a node's terminal mailbox non-BOSS pause gate with its effective gate state.
    pub(crate) fn sync_terminal_pause_state(&self, ws: &WorkspaceContext, node_id: &NodeId) {
        if let Some(live) = ws.nodes_runtime.get(node_id)
            && let Some(pty_id) = &live.active_pty_id
        {
            let paused =
                ws.emergency_brake_active || !matches!(live.gate_state, NodeGateState::Open);
            self.terminal_mailboxes.pause_non_boss(pty_id, paused);
        }
    }

    pub(crate) fn with_workspace<T>(
        &self,
        workspace_id: &WorkspaceId,
        f: impl FnOnce(&WorkspaceContext) -> Result<T, ApiError>,
    ) -> Result<T, ApiError> {
        let guard = self
            .workspaces
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let ws = guard.get(workspace_id).ok_or_else(|| {
            ApiError::not_found(
                ApiErrorCode::WorkspaceNotFound,
                format!("workspace '{}' is not open", workspace_id.as_str()),
            )
        })?;
        f(ws)
    }

    pub(crate) fn with_workspace_mut<T>(
        &self,
        workspace_id: &WorkspaceId,
        f: impl FnOnce(&mut WorkspaceContext) -> Result<T, ApiError>,
    ) -> Result<T, ApiError> {
        let mut guard = self
            .workspaces
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let ws = guard.get_mut(workspace_id).ok_or_else(|| {
            ApiError::not_found(
                ApiErrorCode::WorkspaceNotFound,
                format!("workspace '{}' is not open", workspace_id.as_str()),
            )
        })?;
        f(ws)
    }

    pub(crate) fn current_head_commit(
        repo_root: &RepoRoot,
    ) -> Option<mellos_core::data::text::NonEmptyText> {
        head_commit_short(repo_root)
    }
}

#[must_use]
pub fn tree_updated_event(snap: &TreeSnapshotResponse) -> ServerEvent {
    ServerEvent::TreeUpdated {
        root_node_id: snap.root_node_id.clone(),
        nodes: snap.nodes.clone(),
        unmanaged_dirs: snap.unmanaged_dirs.clone(),
        dependency_edges: snap.dependency_edges.clone(),
        topology_error: snap.topology_error.clone(),
        disk_config_pending: snap.disk_config_pending.clone(),
    }
}

fn prepare_voice_profile_with_fallback(
    voice: &mellos_core::data::project::VoiceConfig,
) -> PreparedVoiceProfile {
    PreparedVoiceProfile::prepare(voice.clone(), &SystemEnvLookup, None).unwrap_or_else(|_| {
        let fallback = mellos_core::data::project::VoiceConfig {
            enabled: true,
            announce_policy: mellos_core::data::project::VoiceAnnouncePolicy::RedAndWatched,
            tts_provider: mellos_core::data::project::TtsProvider::WinRt,
            tts_http: None,
            asr_provider: mellos_core::data::project::AsrProvider::None,
            asr_http: None,
            ptt_hotkey: mellos_core::data::text::NonEmptyText::parse("Alt+Space")
                .expect("valid default hotkey"),
        };
        PreparedVoiceProfile::prepare(fallback, &SystemEnvLookup, None)
            .expect("default voice config is always valid")
    })
}

fn preserve_live_sessions(
    next: &mut BTreeMap<NodeId, NodeLiveState>,
    prev_map: &BTreeMap<NodeId, NodeLiveState>,
) {
    for (nid, live) in next {
        if let Some(prev) = prev_map.get(nid) {
            live.active_pty_id.clone_from(&prev.active_pty_id);
            if prev.active_pty_id.is_some() {
                live.runtime_state = prev.runtime_state;
            }
            live.baseline_external_digests
                .clone_from(&prev.baseline_external_digests);
            live.last_brief_digest = prev.last_brief_digest;
            live.boss_inbox.clone_from(&prev.boss_inbox);
        }
    }
}

fn build_hydrated_node_states(
    loaded: &LoadedWorkspaceConfig,
    persisted_sessions: &[SessionRecord],
    now: TimestampMs,
) -> BTreeMap<NodeId, NodeLiveState> {
    let mut map = BTreeMap::new();
    for node in loaded.topology.nodes() {
        let mut live = NodeLiveState::dormant_for(node, now);
        if let Some(sess) = persisted_sessions
            .iter()
            .find(|s| s.key.node_id == *node.id())
        {
            live.active_agent = Some(sess.agent.clone());
            live.session_id.clone_from(&sess.session_id);
            live.last_seen_commit.clone_from(&sess.last_seen_commit);
            live.base_commit.clone_from(&sess.base_commit);
            live.handoff_summary.clone_from(&sess.handoff_summary);
            live.runtime_state = sess.runtime_state;
            // The brake belongs to the workspace record; a node keeps only its own soft-pause.
            live.gate_state = match &sess.gate_state {
                NodeGateState::EmergencyBrake { .. } => NodeGateState::Open,
                own => own.clone(),
            };
            live.crash_recovery_pending = sess.crash_recovery_pending;
            live.last_active_at = sess.updated_at;
        }
        map.insert(node.id().clone(), live);
    }
    map
}

/// The gate a node is under: the workspace brake, when engaged, overrides the node's own state.
#[must_use]
pub(crate) fn effective_gate_state(
    brake_active: bool,
    brake_reason: Option<&mellos_core::data::text::NonEmptyText>,
    own: &NodeGateState,
) -> NodeGateState {
    if brake_active {
        NodeGateState::EmergencyBrake {
            reason: brake_reason.cloned(),
        }
    } else {
        own.clone()
    }
}

pub(crate) fn sync_node_runtime_map(ws: &mut WorkspaceContext, now: TimestampMs) {
    let valid_ids: std::collections::BTreeSet<NodeId> =
        ws.config.topology.nodes().map(|n| n.id().clone()).collect();
    ws.nodes_runtime.retain(|id, _| valid_ids.contains(id));
    for node in ws.config.topology.nodes() {
        ws.nodes_runtime
            .entry(node.id().clone())
            .or_insert_with(|| NodeLiveState::dormant_for(node, now));
    }
}
