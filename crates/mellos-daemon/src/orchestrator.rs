use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};

use mellos_adapters::generic::CustomAgentRegistry;
use mellos_adapters::transcripts::StructuredReply;
use mellos_core::data::identity::{Envelope, Sender};
use mellos_core::data::language::BossLanguage;
use mellos_core::data::node::{AgentKind, ManagedNode, NodeId};
use mellos_core::data::paths::RepoRoot;
use mellos_core::data::runtime::NodeRuntimeState;
use mellos_core::data::text::NonEmptyText;
use mellos_core::data::timestamp::TimestampMs;
use mellos_core::data::workspace::WorkspaceId;
use mellos_core::rules::unit_files::{MELLOS_DIR_NAME, PROJECT_TOML_FILE_NAME};
use mellos_core::rules::unit_text_change::{
    changed_texts, charter_change_notice, instructions_change_notice,
};
use mellos_pty::protocol::PtyId;
use mellos_pty::registry::PtyRegistry;
use mellos_store::db::StoreConnection;
use mellos_store::sessions::{SessionRecord, SessionRepository};
use mellos_store::workspaces::{WorkspaceRecord, WorkspaceRepository};
use serde::Serialize;
use serde_json::json;
use tokio::sync::{mpsc, watch};

use crate::api_error::{ApiError, ApiErrorCode};
use crate::config_watcher::{ConfigWatcherHandle, spawn_config_watcher};
use crate::dto::{NodeDto, NodeRuntimeDto, TreeSnapshot, WorkspaceSummaryDto};
use crate::events::{EventHub, ServerEvent};
use crate::id_gen::{now_timestamp_ms, workspace_id_for_root};
use crate::runtime_files::RuntimePaths;
use crate::security::DaemonAuth;
use crate::start_order::StartOrder;
use crate::terminal_delivery::TerminalMailboxes;
use crate::translation_service::TranslationService;
use crate::translator_worker::{AgyTranslatorLauncher, TranslatorLauncher};
use crate::unit_restart::{note_units_cut_off, units_to_start};
use crate::waiting_messages::QueuedMessage;
use crate::workspace_loader::{LoadedWorkspaceConfig, load_workspace_from_disk};

#[derive(Debug, Clone)]
pub struct StoredScreenshot {
    pub file_path: PathBuf,
}

/// What Mellos knows about one unit's agent while the daemon runs.
#[derive(Debug, Clone)]
pub struct NodeLiveState {
    pub runtime_state: NodeRuntimeState,
    pub status_summary: Option<NonEmptyText>,
    pub status_at: Option<TimestampMs>,
    pub active_pty_id: Option<PtyId>,
    /// Mellos's id of the unit's last launch; `Some` means its directory holds a conversation.
    pub session_id: Option<NonEmptyText>,
    /// The agent of that last launch: only the same agent can continue its conversation.
    pub session_agent: Option<AgentKind>,
    /// The brief as it read when the running agent was launched.
    pub brief_at_launch: Option<NonEmptyText>,
    /// Runtime transcript JSONL path reported by hooks / `agy title` (upgraded to `transcript_full.jsonl` for `agy`).
    pub transcript_path: Option<PathBuf>,
    /// Claude Code session id reported by hooks for transcript lookup fallback.
    pub claude_session_id: Option<String>,
    /// Live structured final replies recorded in memory for this unit.
    pub replies: Vec<StructuredReply>,
    /// Whether the UI has requested translated replies for this unit (anti-translation-storm gate).
    pub replies_observed: bool,
}

impl NodeLiveState {
    #[must_use]
    pub const fn never_launched() -> Self {
        Self {
            runtime_state: NodeRuntimeState::Dormant,
            status_summary: None,
            status_at: None,
            active_pty_id: None,
            session_id: None,
            session_agent: None,
            brief_at_launch: None,
            transcript_path: None,
            claude_session_id: None,
            replies: Vec::new(),
            replies_observed: false,
        }
    }

    /// The unit as it is when Mellos has just started: no agent runs, whatever the record says.
    fn from_stored(record: SessionRecord) -> Self {
        Self {
            runtime_state: if record.runtime_state.is_running() {
                NodeRuntimeState::Dormant
            } else {
                record.runtime_state
            },
            status_summary: record.status_summary,
            status_at: record.status_at,
            active_pty_id: None,
            session_id: record.session_id,
            session_agent: Some(record.agent),
            brief_at_launch: None,
            transcript_path: None,
            claude_session_id: None,
            replies: Vec::new(),
            replies_observed: false,
        }
    }
}

#[derive(Debug)]
pub struct WorkspaceContext {
    pub id: WorkspaceId,
    pub repo_root: RepoRoot,
    pub config: LoadedWorkspaceConfig,
    /// Why the files on disk did not load the last time they changed; `config` is then the last
    /// configuration that did.
    pub topology_error: Option<String>,
    pub emergency_brake_active: bool,
    pub emergency_brake_reason: Option<NonEmptyText>,
    pub nodes_runtime: BTreeMap<NodeId, NodeLiveState>,
    /// The units that are to run and have not been started yet, in the order to start them.
    pub to_start: VecDeque<NodeId>,
    pub attachments: BTreeMap<String, StoredScreenshot>,
    /// `None` when the repository could not be watched; its config then changes only on reopen.
    pub watcher: Option<ConfigWatcherHandle>,
}

#[derive(Debug, Clone, Serialize)]
pub struct OpenWorkspaceResponse {
    pub workspace: WorkspaceSummaryDto,
}

#[derive(Debug)]
pub struct Orchestrator {
    pub(crate) paths: RuntimePaths,
    pub(crate) auth: Arc<DaemonAuth>,
    pub(crate) store: Arc<Mutex<StoreConnection>>,
    pub(crate) pty_registry: Arc<PtyRegistry>,
    /// Auxiliary child processes owned by the daemon (Codex app servers and private index
    /// builders), kept separate from `pty_registry` so `/ws/pty` never exposes them while
    /// shutdown reclaims every one.
    pub(crate) auxiliary_ptys: Arc<PtyRegistry>,
    pub(crate) terminal_mailboxes: Arc<TerminalMailboxes>,
    pub(crate) events: Arc<EventHub>,
    pub(crate) custom_agents: CustomAgentRegistry,
    pub(crate) daemon_port: u16,
    pub(crate) mellos_bin: PathBuf,
    pub(crate) config_changed: mpsc::UnboundedSender<WorkspaceId>,
    pub(crate) workspaces: Mutex<BTreeMap<WorkspaceId, WorkspaceContext>>,
    pub(crate) boss_language: Mutex<Option<BossLanguage>>,
    /// Held from compiling briefs to having written them, so that an older one never replaces a
    /// newer one.
    pub(crate) writing_briefs: Mutex<()>,
    stop_requested: tokio::sync::Notify,
    preserve_sessions_on_stop: AtomicBool,
    /// Held while a project is opened, so that it is opened once.
    opening: Mutex<()>,
    /// Set, with the store locked, once Mellos has been asked to stop.
    pub(crate) stopping: AtomicBool,
    shutdown_signal: watch::Sender<bool>,
    pub(crate) start_order: StartOrder,
    /// Held while the conversation list of the unlisted Codex units is made.
    pub(crate) building_codex_index: tokio::sync::Mutex<()>,
    pub(crate) translator: Arc<TranslationService>,
    pub(crate) user_home: Option<PathBuf>,
    document_jobs: Mutex<BTreeMap<(WorkspaceId, String), u64>>,
    next_doc_job_seq: AtomicU64,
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
    pub config_changed: mpsc::UnboundedSender<WorkspaceId>,
    pub boss_language: Option<BossLanguage>,
    pub translator_launcher: Option<Arc<dyn TranslatorLauncher>>,
    pub user_home: Option<PathBuf>,
}

impl Orchestrator {
    #[must_use]
    pub fn new(init: OrchestratorInit) -> Self {
        let (shutdown_signal, shutdown_rx) = watch::channel(false);
        let launcher = init
            .translator_launcher
            .unwrap_or_else(|| Arc::new(AgyTranslatorLauncher));
        let translator = Arc::new(TranslationService::new(
            init.paths.data_dir.clone(),
            Arc::clone(&init.store),
            launcher,
            shutdown_rx,
        ));
        Self {
            paths: init.paths,
            auth: init.auth,
            store: init.store,
            pty_registry: init.pty_registry,
            auxiliary_ptys: Arc::new(PtyRegistry::new()),
            terminal_mailboxes: Arc::default(),
            events: init.events,
            custom_agents: init.custom_agents,
            daemon_port: init.daemon_port,
            mellos_bin: init.mellos_bin,
            config_changed: init.config_changed,
            workspaces: Mutex::new(BTreeMap::new()),
            boss_language: Mutex::new(init.boss_language),
            writing_briefs: Mutex::new(()),
            stop_requested: tokio::sync::Notify::new(),
            preserve_sessions_on_stop: AtomicBool::new(false),
            opening: Mutex::new(()),
            stopping: AtomicBool::new(false),
            shutdown_signal,
            start_order: StartOrder::default(),
            building_codex_index: tokio::sync::Mutex::new(()),
            translator,
            user_home: init.user_home,
            document_jobs: Mutex::new(BTreeMap::new()),
            next_doc_job_seq: AtomicU64::new(1),
        }
    }

    /// Asks the process hosting this daemon to shut it down and mark running units dormant.
    pub fn request_stop(&self) {
        self.stop_requested.notify_one();
    }

    /// Asks the process hosting this daemon to shut it down for a restart, keeping currently running
    /// units recorded as running so the restarted daemon automatically resumes them.
    pub fn request_restart_stop(&self) {
        self.preserve_sessions_on_stop.store(true, Ordering::SeqCst);
        self.stop_requested.notify_one();
    }

    pub(crate) fn should_preserve_sessions_on_stop(&self) -> bool {
        self.preserve_sessions_on_stop.load(Ordering::SeqCst)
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
    pub fn auxiliary_ptys(&self) -> &Arc<PtyRegistry> {
        &self.auxiliary_ptys
    }

    pub(crate) fn subscribe_shutdown(&self) -> watch::Receiver<bool> {
        self.shutdown_signal.subscribe()
    }

    pub(crate) fn notify_shutdown(&self) {
        let _ = self.shutdown_signal.send(true);
    }

    /// Shuts down every terminal session, auxiliary child process, and translator worker owned by
    /// the daemon.
    pub fn shutdown_all_processes(&self) {
        let _ = self.pty_registry.shutdown_all();
        let _ = self.auxiliary_ptys.shutdown_all();
        self.translator.shutdown_all();
    }

    pub(crate) fn user_home_dir(&self) -> Option<PathBuf> {
        if let Some(home) = &self.user_home {
            return Some(home.clone());
        }
        std::env::var_os("USERPROFILE")
            .or_else(|| std::env::var_os("HOME"))
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
    }

    pub(crate) fn register_document_job(
        &self,
        workspace_id: &WorkspaceId,
        target_key: &str,
    ) -> u64 {
        let seq = self.next_doc_job_seq.fetch_add(1, Ordering::Relaxed);
        self.document_jobs
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .insert((workspace_id.clone(), target_key.to_owned()), seq);
        seq
    }

    pub(crate) fn is_current_document_job(
        &self,
        workspace_id: &WorkspaceId,
        target_key: &str,
        seq: u64,
    ) -> bool {
        !self.is_stopping()
            && self
                .document_jobs
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .get(&(workspace_id.clone(), target_key.to_owned()))
                == Some(&seq)
    }

    pub(crate) fn node_runtime_dto(
        &self,
        ws: &WorkspaceContext,
        node: &ManagedNode,
    ) -> NodeRuntimeDto {
        let live = ws.nodes_runtime.get(node.id());
        let live_delivery = live
            .and_then(|live| live.active_pty_id.as_ref())
            .and_then(|pty_id| self.terminal_mailboxes.live_status(pty_id));
        let delivery = live_delivery.unwrap_or_default();
        let queued_terminal_messages = match live_delivery {
            Some(status) => status.queued_messages,
            None => self.stored_inbox_count(&ws.id, node.id()),
        };
        NodeRuntimeDto {
            agent: node.agent().clone(),
            model: node.model().cloned(),
            runtime_state: live.map_or(NodeRuntimeState::Dormant, |live| {
                // A started unit counts as working until its program says what it is doing.
                match (live.runtime_state, delivery.activity) {
                    (NodeRuntimeState::Working, Some(activity)) => activity.runtime_state(),
                    (lifecycle, _) => lifecycle,
                }
            }),
            status_summary: live.and_then(|live| live.status_summary.clone()),
            status_at: live.and_then(|live| live.status_at),
            active_pty_id: live.and_then(|live| live.active_pty_id.clone()),
            awaiting_boss_key: delivery.awaiting_boss_key,
            queued_terminal_messages,
            session_id: live.and_then(|live| live.session_id.clone()),
        }
    }

    pub(crate) fn node_runtime_changed_event(
        &self,
        ws: &WorkspaceContext,
        node_id: &NodeId,
    ) -> Option<ServerEvent> {
        let node = ws.config.topology.get(node_id)?;
        Some(ServerEvent::NodeRuntimeChanged {
            node_id: node_id.clone(),
            runtime: self.node_runtime_dto(ws, node),
        })
    }

    /// Stores and publishes that the unit's program does something else now, or that its
    /// mailbox changed.
    pub(crate) fn program_status_changed(&self, workspace_id: &WorkspaceId, node_id: &NodeId) {
        let stored = self.with_workspace(workspace_id, |ws| {
            let started = ws
                .nodes_runtime
                .get(node_id)
                .is_some_and(|live| live.active_pty_id.is_some());
            // The start itself stores the unit's state when the terminal becomes the unit's.
            if started {
                self.persist_node_session(ws, node_id, now_timestamp_ms())?;
            }
            Ok(())
        });
        if let Err(err) = stored {
            eprintln!(
                "mellosd: the state of '{node_id}' is not stored: {}",
                err.message
            );
        }
        self.publish_node_runtime_changed(workspace_id, node_id);
    }

    pub(crate) fn publish_node_runtime_changed(
        &self,
        workspace_id: &WorkspaceId,
        node_id: &NodeId,
    ) {
        let event = self
            .with_workspace(workspace_id, |ws| {
                Ok(self.node_runtime_changed_event(ws, node_id))
            })
            .ok()
            .flatten();
        if let Some(event) = event {
            let _ = self.events.publish(workspace_id.clone(), event);
        }
    }

    /// Opens again every workspace the store remembers, when the daemon starts.
    pub fn restore_persisted_workspaces(
        self: &Arc<Self>,
    ) -> Result<(), mellos_store::error::StoreError> {
        let records = WorkspaceRepository::new(self.lock_store().conn()).list()?;

        for rec in records {
            let root = rec.repo_root.as_str();
            if !PathBuf::from(root)
                .join(MELLOS_DIR_NAME)
                .join(PROJECT_TOML_FILE_NAME)
                .exists()
            {
                eprintln!("mellosd: workspace '{root}' not restored: .mellos/project.toml is gone");
                continue;
            }
            if let Err(err) = self.open_workspace(root) {
                eprintln!("mellosd: workspace '{root}' not restored: {}", err.message);
            }
        }
        Ok(())
    }

    pub fn list_workspaces(&self) -> Vec<WorkspaceSummaryDto> {
        let guard = self
            .workspaces
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        guard.values().map(build_workspace_summary).collect()
    }

    /// Opens the project and starts again the units that Mellos left running when it last ended.
    pub fn open_workspace(
        self: &Arc<Self>,
        raw_repo_root: &str,
    ) -> Result<OpenWorkspaceResponse, ApiError> {
        let repo_root = RepoRoot::parse(raw_repo_root)
            .map_err(|err| ApiError::invalid_request(format!("invalid repo_root: {err}")))?;
        let root_path = PathBuf::from(repo_root.as_str());
        if !root_path.is_dir() {
            return Err(ApiError::invalid_request(format!(
                "repo_root '{repo_root}' does not exist or is not a directory"
            )));
        }

        let workspace_id = workspace_id_for_root(&repo_root);
        let _opening = self
            .opening
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Ok(summary) =
            self.with_workspace(&workspace_id, |ws| Ok(build_workspace_summary(ws)))
        {
            return Ok(OpenWorkspaceResponse { workspace: summary });
        }

        let loaded = load_workspace_from_disk(&repo_root).map_err(|err| {
            ApiError::unprocessable(
                ApiErrorCode::TopologyValidationFailed,
                err.to_string(),
                json!({ "repo_root": repo_root.as_str() }),
            )
        })?;

        let now = now_timestamp_ms();
        let (record, sessions) =
            self.store_opened_workspace(&workspace_id, &repo_root, &loaded, now)?;
        let to_start = units_to_start(&loaded.topology, &sessions);
        let mut nodes_runtime: BTreeMap<NodeId, NodeLiveState> = sessions
            .into_iter()
            .map(|session| (session.node_id.clone(), NodeLiveState::from_stored(session)))
            .collect();
        sync_node_runtime_map(&loaded, &mut nodes_runtime);

        let watcher = match spawn_config_watcher(
            workspace_id.clone(),
            &repo_root,
            self.config_changed.clone(),
        ) {
            Ok(handle) => Some(handle),
            Err(err) => {
                eprintln!(
                    "mellosd: changes to the .mellos files of '{repo_root}' go unnoticed: {err}"
                );
                None
            }
        };

        let ctx = WorkspaceContext {
            id: workspace_id.clone(),
            repo_root,
            config: loaded,
            topology_error: None,
            emergency_brake_active: record.emergency_brake_active,
            emergency_brake_reason: record.emergency_brake_reason,
            nodes_runtime,
            to_start,
            attachments: BTreeMap::new(),
            watcher,
        };
        let summary = build_workspace_summary(&ctx);
        self.workspaces
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .insert(workspace_id.clone(), ctx);
        self.start_units_that_should_run(&workspace_id);
        Ok(OpenWorkspaceResponse { workspace: summary })
    }

    /// Records the workspace and returns what the store keeps of it from earlier runs, with the
    /// units' states as they were when Mellos last ended.
    fn store_opened_workspace(
        &self,
        workspace_id: &WorkspaceId,
        repo_root: &RepoRoot,
        loaded: &LoadedWorkspaceConfig,
        now: TimestampMs,
    ) -> Result<(WorkspaceRecord, Vec<SessionRecord>), ApiError> {
        Ok(self.lock_store().atomically(|store| {
            let workspaces = WorkspaceRepository::new(store.conn());
            let record = match workspaces.get(workspace_id)? {
                Some(existing) => WorkspaceRecord {
                    name: loaded.project.name.clone(),
                    updated_at: now,
                    ..existing
                },
                None => WorkspaceRecord {
                    id: workspace_id.clone(),
                    name: loaded.project.name.clone(),
                    repo_root: repo_root.clone(),
                    emergency_brake_active: false,
                    emergency_brake_reason: None,
                    created_at: now,
                    updated_at: now,
                },
            };
            workspaces.upsert(&record)?;

            let sessions = SessionRepository::new(store.conn()).list_for_workspace(workspace_id)?;
            note_units_cut_off(store, &sessions, now)?;
            Ok((record, sessions))
        })?)
    }

    /// Takes the `.mellos` files as they are on disk now, brings the briefs of the running
    /// agents up to date, and tells each running agent of a change to a charter it works under
    /// or to its own instructions. When the files do not load, the running configuration stays
    /// and the tree snapshot carries the reason.
    pub fn reload_workspace(&self, workspace_id: &WorkspaceId) -> Result<(), ApiError> {
        let repo_root = self.with_workspace(workspace_id, |ws| Ok(ws.repo_root.clone()))?;
        let on_disk = load_workspace_from_disk(&repo_root);

        let (orphaned_terminals, charter_notices, snapshot) =
            self.with_workspace_mut(workspace_id, |ws| {
                let (orphaned, notices) = match on_disk {
                    Ok(config) => {
                        let changed = ChangedTexts {
                            charters: changed_texts(&ws.config.charters, &config.charters),
                            instructions: changed_texts(
                                &ws.config.instructions,
                                &config.instructions,
                            ),
                        };
                        ws.config = config;
                        ws.topology_error = None;
                        let orphaned = sync_node_runtime_map(&ws.config, &mut ws.nodes_runtime);
                        let now = now_timestamp_ms();
                        for (removed, _) in &orphaned {
                            SessionRepository::new(self.lock_store().conn()).mark_dormant(
                                workspace_id,
                                removed,
                                now,
                            )?;
                        }
                        (orphaned, text_change_notices(ws, &changed))
                    }
                    Err(err) => {
                        ws.topology_error = Some(err.to_string());
                        (Vec::new(), Vec::new())
                    }
                };
                Ok((orphaned, notices, self.build_tree_snapshot(ws)))
            })?;

        for (node_id, pty_id) in orphaned_terminals {
            self.auth.agent_tokens().revoke_node(workspace_id, &node_id);
            self.terminal_mailboxes.close(&pty_id);
            let _ = self.pty_registry.shutdown_session(&pty_id);
        }
        self.bring_briefs_up_to_date(workspace_id)?;
        for (pty_id, notice) in charter_notices {
            self.terminal_mailboxes.post(&pty_id, notice);
        }
        let _ = self.events.publish(
            workspace_id.clone(),
            ServerEvent::TreeUpdated {
                nodes: snapshot.nodes,
                unmanaged_dirs: snapshot.unmanaged_dirs,
                topology_error: snapshot.topology_error,
            },
        );
        Ok(())
    }

    pub fn get_tree_snapshot(&self, workspace_id: &WorkspaceId) -> Result<TreeSnapshot, ApiError> {
        self.with_workspace(workspace_id, |ws| Ok(self.build_tree_snapshot(ws)))
    }

    pub(crate) fn build_tree_snapshot(&self, ws: &WorkspaceContext) -> TreeSnapshot {
        let tree = &ws.config.topology;
        TreeSnapshot {
            workspace: build_workspace_summary(ws),
            nodes: tree
                .nodes()
                .map(|node| NodeDto::new(tree, node, self.node_runtime_dto(ws, node)))
                .collect(),
            unmanaged_dirs: ws.config.unmanaged_dirs.clone(),
            topology_error: ws.topology_error.clone(),
        }
    }

    pub(crate) fn persist_node_session(
        &self,
        ws: &WorkspaceContext,
        node_id: &NodeId,
        now: TimestampMs,
    ) -> Result<(), ApiError> {
        match ws.config.topology.get(node_id) {
            Some(node) => {
                let shown = self.node_runtime_dto(ws, node).runtime_state;
                self.persist_node_session_as(ws, node_id, shown, now)
            }
            None => Ok(()),
        }
    }

    /// Stores the unit's session with a state other than the one it shows: one whose start has
    /// begun is to run.
    pub(crate) fn persist_node_session_as(
        &self,
        ws: &WorkspaceContext,
        node_id: &NodeId,
        runtime_state: NodeRuntimeState,
        now: TimestampMs,
    ) -> Result<(), ApiError> {
        let (Some(live), Some(node)) = (
            ws.nodes_runtime.get(node_id),
            ws.config.topology.get(node_id),
        ) else {
            return Ok(());
        };
        let record = SessionRecord {
            workspace_id: ws.id.clone(),
            node_id: node_id.clone(),
            agent: live
                .session_agent
                .clone()
                .unwrap_or_else(|| node.agent().clone()),
            session_id: live.session_id.clone(),
            runtime_state,
            status_summary: live.status_summary.clone(),
            status_at: live.status_at,
            updated_at: now,
        };
        let store = self.lock_store();
        if !self.stopping.load(Ordering::SeqCst) {
            SessionRepository::new(store.conn()).upsert(&record)?;
        }
        Ok(())
    }

    /// Whoever holds the workspaces may take the store; whoever holds the store may not take the
    /// workspaces.
    pub(crate) fn lock_store(&self) -> MutexGuard<'_, StoreConnection> {
        self.store
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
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
                format!("workspace '{workspace_id}' is not open"),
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
                format!("workspace '{workspace_id}' is not open"),
            )
        })?;
        f(ws)
    }
}

pub(crate) fn node_not_found(node_id: &NodeId) -> ApiError {
    ApiError::not_found(
        ApiErrorCode::NodeNotFound,
        format!("unit '{node_id}' not found"),
    )
}

fn build_workspace_summary(ws: &WorkspaceContext) -> WorkspaceSummaryDto {
    WorkspaceSummaryDto {
        id: ws.id.clone(),
        name: ws.config.project.name.clone(),
        repo_root: ws.repo_root.as_str().to_owned(),
        emergency_brake_active: ws.emergency_brake_active,
        emergency_brake_reason: ws.emergency_brake_reason.clone(),
    }
}

/// Makes `runtime` hold exactly the units of `config`, and returns the terminals of units that
/// are no longer in it.
fn sync_node_runtime_map(
    config: &LoadedWorkspaceConfig,
    runtime: &mut BTreeMap<NodeId, NodeLiveState>,
) -> Vec<(NodeId, PtyId)> {
    let mut orphaned = Vec::new();
    runtime.retain(|node_id, live| {
        let kept = config.topology.get(node_id).is_some();
        if !kept && let Some(pty_id) = live.active_pty_id.take() {
            orphaned.push((node_id.clone(), pty_id));
        }
        kept
    });
    for node in config.topology.nodes() {
        runtime
            .entry(node.id().clone())
            .or_insert_with(NodeLiveState::never_launched);
    }
    orphaned
}

struct ChangedTexts {
    charters: BTreeSet<NodeId>,
    instructions: BTreeSet<NodeId>,
}

/// What each running agent is told about the texts in `changed`, by its terminal.
fn text_change_notices(
    ws: &WorkspaceContext,
    changed: &ChangedTexts,
) -> Vec<(PtyId, QueuedMessage)> {
    let created_at = now_timestamp_ms();
    let mut notices = Vec::new();
    for (unit, live) in &ws.nodes_runtime {
        let Some(pty_id) = live.active_pty_id.clone() else {
            continue;
        };
        {
            let about_charters = charter_change_notice(
                &ws.config.topology,
                &ws.config.charters,
                unit,
                &changed.charters,
            );
            let about_instructions =
                instructions_change_notice(&ws.config.instructions, unit, &changed.instructions);
            for body in about_charters.into_iter().chain(about_instructions) {
                let notice = QueuedMessage::for_this_run(&Envelope {
                    sender: Sender::Mellos,
                    body,
                    image_attachments: Vec::new(),
                    created_at,
                });
                notices.push((pty_id.clone(), notice));
            }
        }
    }
    notices
}
