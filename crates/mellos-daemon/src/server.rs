use std::net::{Ipv4Addr, SocketAddr, SocketAddrV4};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use mellos_adapters::generic::CustomAgentRegistry;
use mellos_core::data::daemon_location::{DEFAULT_DAEMON_PORT, PORT_ENV};
use mellos_pty::registry::PtyRegistry;
use mellos_store::db::StoreConnection;
use mellos_voice::winrt_tts::WinRtTtsWorker;
use thiserror::Error;
use tokio::net::TcpListener;
use tokio::sync::{mpsc, oneshot};
use tokio::task::JoinHandle;

use crate::branch_watcher::WorkspaceWatchSignal;
use crate::events::EventHub;
use crate::http_router::build_router;
use crate::id_gen::now_timestamp_ms;
use crate::orchestrator::{Orchestrator, OrchestratorInit};
use crate::runtime_files::{
    DaemonDiscoveryFile, InstanceLock, RuntimeFileError, RuntimePaths, load_custom_agent_registry,
};
use crate::security::DaemonAuth;

#[derive(Debug, Error)]
pub enum DaemonStartError {
    #[error("runtime file initialization failed: {0}")]
    RuntimeFiles(#[from] RuntimeFileError),
    #[error("SQLite WAL persistence open failed: {0}")]
    Store(#[from] mellos_store::error::StoreError),
    #[error("MELLOS_PORT '{raw}' is not a port number between 1 and 65535")]
    InvalidPort { raw: String },
    #[error("failed binding loopback HTTP listener on 127.0.0.1: {source}")]
    BindFailed {
        #[source]
        source: std::io::Error,
    },
}

/// Explicit startup configuration for `mellosd` (shared by `main.rs` and e2e tests).
#[derive(Debug, Clone)]
pub struct DaemonOptions {
    pub data_dir: Option<PathBuf>,
    pub port: u16,
    pub fallback_ephemeral_port: bool,
    pub write_discovery_file: bool,
    pub enable_native_tts: bool,
    pub custom_agents: Option<CustomAgentRegistry>,
    pub mellos_bin: Option<PathBuf>,
}

impl DaemonOptions {
    /// Options for the installed daemon: the defaults, with the port taken from `MELLOS_PORT`
    /// when that is set.
    pub fn from_env() -> Result<Self, DaemonStartError> {
        let port = match std::env::var(PORT_ENV) {
            Ok(raw) => raw
                .trim()
                .parse::<u16>()
                .ok()
                .filter(|&port| port > 0)
                .ok_or(DaemonStartError::InvalidPort { raw })?,
            Err(_) => DEFAULT_DAEMON_PORT,
        };
        Ok(Self {
            port,
            ..Self::default()
        })
    }
}

impl Default for DaemonOptions {
    fn default() -> Self {
        Self {
            data_dir: None,
            port: DEFAULT_DAEMON_PORT,
            fallback_ephemeral_port: true,
            write_discovery_file: true,
            enable_native_tts: cfg!(windows),
            custom_agents: None,
            mellos_bin: None,
        }
    }
}

/// Running loopback `mellosd` server handle with clean deterministic shutdown.
#[derive(Debug)]
pub struct DaemonHandle {
    addr: SocketAddr,
    paths: RuntimePaths,
    _instance_lock: InstanceLock,
    owns_discovery_file: bool,
    orchestrator: Arc<Orchestrator>,
    shutdown_tx: Option<oneshot::Sender<()>>,
    server_task: Option<JoinHandle<()>>,
    watcher_task: Option<JoinHandle<()>>,
}

impl DaemonHandle {
    #[must_use]
    pub const fn addr(&self) -> SocketAddr {
        self.addr
    }

    #[must_use]
    pub fn base_url(&self) -> String {
        format!("http://127.0.0.1:{}", self.addr.port())
    }

    #[must_use]
    pub fn ws_base_url(&self) -> String {
        format!("ws://127.0.0.1:{}", self.addr.port())
    }

    #[must_use]
    pub const fn paths(&self) -> &RuntimePaths {
        &self.paths
    }

    #[must_use]
    pub const fn orchestrator(&self) -> &Arc<Orchestrator> {
        &self.orchestrator
    }

    /// Gracefully stops the HTTP/WS server, shuts down all ConPTY sessions, and removes `daemon.json`.
    pub async fn shutdown(mut self) {
        if let Some(tx) = self.shutdown_tx.take() {
            let _ = tx.send(());
        }
        if let Some(handle) = self.server_task.take() {
            let _ = handle.await;
        }
        if let Some(watcher) = self.watcher_task.take() {
            watcher.abort();
        }
        self.orchestrator.pty_registry().shutdown_all();
        if self.owns_discovery_file {
            self.paths
                .cleanup_discovery_file_if_owned(std::process::id());
        }
    }
}

/// Binds `mellosd` strictly to `127.0.0.1`, restores SQLite WAL workspaces, writes `daemon.json`,
/// and begins serving HTTP/WS requests.
pub async fn start_daemon(options: DaemonOptions) -> Result<DaemonHandle, DaemonStartError> {
    let paths = RuntimePaths::resolve(options.data_dir)?;
    let instance_lock = paths.acquire_instance_lock()?;
    let daemon_key = paths.load_or_create_daemon_key()?;
    let boss_language = paths.load_boss_language()?;
    let store = StoreConnection::open(&paths.db_path)?;

    let listener = bind_loopback_listener(options.port, options.fallback_ephemeral_port).await?;
    let addr = listener
        .local_addr()
        .map_err(|source| DaemonStartError::BindFailed { source })?;

    if options.write_discovery_file {
        let info = DaemonDiscoveryFile::new(addr.port(), std::process::id(), now_timestamp_ms());
        paths.write_discovery_file(&info)?;
    }

    let custom_agents = options
        .custom_agents
        .unwrap_or_else(load_custom_agent_registry);
    let mellos_bin = options
        .mellos_bin
        .unwrap_or_else(resolve_default_mellos_bin);
    let tts_worker = if options.enable_native_tts {
        match WinRtTtsWorker::spawn_default() {
            Ok(worker) => Some(Arc::new(worker)),
            Err(err) => {
                eprintln!("mellosd: voice announcements are off: {err}");
                None
            }
        }
    } else {
        None
    };

    let (watch_tx, mut watch_rx) = mpsc::unbounded_channel::<WorkspaceWatchSignal>();
    let orchestrator = Arc::new(Orchestrator::new(OrchestratorInit {
        paths: paths.clone(),
        auth: Arc::new(DaemonAuth::new(daemon_key)),
        store: Arc::new(Mutex::new(store)),
        pty_registry: Arc::new(PtyRegistry::new()),
        events: Arc::new(EventHub::new()),
        custom_agents,
        daemon_port: addr.port(),
        mellos_bin,
        watch_tx,
        tts_worker,
        boss_language,
    }));

    orchestrator.restore_persisted_workspaces()?;

    let orch_for_watcher = Arc::clone(&orchestrator);
    let watcher_task = tokio::spawn(async move {
        while let Some(signal) = watch_rx.recv().await {
            match signal {
                WorkspaceWatchSignal::HeadChanged { workspace_id } => {
                    orch_for_watcher.handle_branch_check(&workspace_id);
                }
                WorkspaceWatchSignal::ConfigChanged { workspace_id } => {
                    if let Err(err) = orch_for_watcher.note_disk_config_change(&workspace_id) {
                        eprintln!(
                            "mellosd: cannot compare governance files for {}: {}",
                            workspace_id.as_str(),
                            err.message
                        );
                    }
                }
            }
        }
    });

    let router = build_router(Arc::clone(&orchestrator));
    let (shutdown_tx, shutdown_rx) = oneshot::channel::<()>();

    let server_task = tokio::spawn(async move {
        let _ = axum::serve(listener, router)
            .with_graceful_shutdown(async move {
                let _ = shutdown_rx.await;
            })
            .await;
    });

    Ok(DaemonHandle {
        addr,
        paths,
        _instance_lock: instance_lock,
        owns_discovery_file: options.write_discovery_file,
        orchestrator,
        shutdown_tx: Some(shutdown_tx),
        server_task: Some(server_task),
        watcher_task: Some(watcher_task),
    })
}

async fn bind_loopback_listener(
    preferred_port: u16,
    fallback_ephemeral: bool,
) -> Result<TcpListener, DaemonStartError> {
    let primary = SocketAddr::V4(SocketAddrV4::new(Ipv4Addr::LOCALHOST, preferred_port));
    match TcpListener::bind(primary).await {
        Ok(listener) => Ok(listener),
        Err(err) if fallback_ephemeral && preferred_port != 0 => {
            let ephemeral = SocketAddr::V4(SocketAddrV4::new(Ipv4Addr::LOCALHOST, 0));
            TcpListener::bind(ephemeral)
                .await
                .map_err(|_| DaemonStartError::BindFailed { source: err })
        }
        Err(source) => Err(DaemonStartError::BindFailed { source }),
    }
}

fn resolve_default_mellos_bin() -> PathBuf {
    if let Ok(exe) = std::env::current_exe()
        && let Some(dir) = exe.parent()
    {
        let sibling = if cfg!(windows) {
            dir.join("mellos.exe")
        } else {
            dir.join("mellos")
        };
        if sibling.exists() {
            return sibling;
        }
    }
    PathBuf::from(if cfg!(windows) {
        "mellos.exe"
    } else {
        "mellos"
    })
}
