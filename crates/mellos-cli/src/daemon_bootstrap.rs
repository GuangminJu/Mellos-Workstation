use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use serde::Serialize;
use thiserror::Error;

use crate::credentials::DaemonRuntimePaths;
use crate::daemon_client::{BossDaemonClient, DaemonClientError, DaemonDiscovery, HealthResponse};

/// Restoring several persisted repositories on startup (scanning `.mellos` trees and WAL recovery)
/// can take several seconds before the HTTP listener begins accepting requests.
pub const DEFAULT_BOOTSTRAP_TIMEOUT: Duration = Duration::from_secs(30);
const POLL_INTERVAL: Duration = Duration::from_millis(100);

#[derive(Debug, Error)]
pub enum BootstrapError {
    #[error("mellosd daemon binary was not found beside '{cli_exe}' or on PATH")]
    DaemonBinaryNotFound { cli_exe: PathBuf },
    #[error("failed to spawn mellosd from '{binary}': {detail}")]
    SpawnFailed { binary: PathBuf, detail: String },
    #[error(
        "mellosd started from '{binary}' but did not become healthy within {timeout_ms}ms; see '{log}'"
    )]
    StartTimedOut {
        binary: PathBuf,
        timeout_ms: u128,
        log: PathBuf,
    },
    #[error(
        "mellosd started from '{binary}' exited early ({status}) before becoming healthy; see '{log}'"
    )]
    ExitedEarly {
        binary: PathBuf,
        status: String,
        log: PathBuf,
    },
    #[error("mellosd accepted the stop request but was still answering after {timeout_ms}ms")]
    StopTimedOut { timeout_ms: u128 },
    #[error("cannot open daemon log '{path}': {detail}")]
    LogUnavailable { path: PathBuf, detail: String },
    #[error("daemon client error: {0}")]
    Client(#[from] DaemonClientError),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum DaemonStatusReport {
    Running {
        discovery: DaemonDiscovery,
        health: HealthResponse,
    },
    Unreachable {
        discovery: DaemonDiscovery,
        reason: String,
    },
    NotStarted {
        daemon_json_path: PathBuf,
    },
}

/// Locates `mellosd.exe` (or `mellosd` on non-Windows) next to the running `mellos` binary,
/// falling back to searching `PATH`.
pub fn find_sibling_daemon_binary(cli_exe: &Path) -> Option<PathBuf> {
    let bin_name = if cfg!(windows) {
        "mellosd.exe"
    } else {
        "mellosd"
    };
    if let Some(parent) = cli_exe.parent() {
        let sibling = parent.join(bin_name);
        if sibling.is_file() {
            return Some(sibling);
        }
    }
    if let Some(path_var) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&path_var) {
            let candidate = dir.join(bin_name);
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    None
}

/// Probes current daemon discovery + `/api/v1/health` without auto-spawning.
pub async fn probe_daemon_status(paths: &DaemonRuntimePaths) -> DaemonStatusReport {
    let json_path = paths.daemon_json_path();
    let Ok(discovery) = DaemonDiscovery::load_from_file(&json_path) else {
        return DaemonStatusReport::NotStarted {
            daemon_json_path: json_path,
        };
    };

    match BossDaemonClient::from_runtime_paths(paths) {
        Ok(client) => match client.health().await {
            Ok(health) => DaemonStatusReport::Running { discovery, health },
            Err(err) => DaemonStatusReport::Unreachable {
                discovery,
                reason: err.to_string(),
            },
        },
        Err(err) => DaemonStatusReport::Unreachable {
            discovery,
            reason: err.to_string(),
        },
    }
}

/// Connects to an already running `mellosd` or auto-spawns a detached sibling `mellosd` binary
/// and polls `/api/v1/health` up to `timeout`.
pub async fn ensure_daemon_running(
    paths: &DaemonRuntimePaths,
    cli_exe: &Path,
    timeout: Duration,
) -> Result<BossDaemonClient, BootstrapError> {
    if let Ok(client) = BossDaemonClient::from_runtime_paths(paths)
        && client.health().await.is_ok()
    {
        return Ok(client);
    }

    let daemon_bin = find_sibling_daemon_binary(cli_exe).ok_or_else(|| {
        BootstrapError::DaemonBinaryNotFound {
            cli_exe: cli_exe.to_path_buf(),
        }
    })?;

    let mut child = spawn_detached_daemon(&daemon_bin, paths)?;

    let deadline = Instant::now() + timeout;
    while Instant::now() < deadline {
        if let Ok(client) = BossDaemonClient::from_runtime_paths(paths)
            && client.health().await.is_ok()
        {
            // Intentionally detach background daemon process so it persists after CLI exits.
            drop(child);
            return Ok(client);
        }
        if let Ok(Some(status)) = child.try_wait() {
            if let Ok(client) = BossDaemonClient::from_runtime_paths(paths)
                && client.health().await.is_ok()
            {
                return Ok(client);
            }
            return Err(BootstrapError::ExitedEarly {
                binary: daemon_bin,
                status: status.to_string(),
                log: daemon_log_path(paths),
            });
        }
        tokio::time::sleep(POLL_INTERVAL).await;
    }

    drop(child);
    Err(BootstrapError::StartTimedOut {
        binary: daemon_bin,
        timeout_ms: timeout.as_millis(),
        log: daemon_log_path(paths),
    })
}

/// Stops a running `mellosd` and waits until it no longer answers, so its agents are gone
/// and the workspace directories are released. `false` when none was running.
pub async fn stop_daemon(
    paths: &DaemonRuntimePaths,
    timeout: Duration,
) -> Result<bool, BootstrapError> {
    let Ok(client) = BossDaemonClient::from_runtime_paths(paths) else {
        return Ok(false);
    };
    if client.health().await.is_err() {
        return Ok(false);
    }
    client.stop_daemon().await?;

    let deadline = Instant::now() + timeout;
    while Instant::now() < deadline {
        if client.health().await.is_err() {
            return Ok(true);
        }
        tokio::time::sleep(POLL_INTERVAL).await;
    }
    Err(BootstrapError::StopTimedOut {
        timeout_ms: timeout.as_millis(),
    })
}

fn daemon_log_path(paths: &DaemonRuntimePaths) -> PathBuf {
    paths.root_dir().join("mellosd.log")
}

#[allow(clippy::zombie_processes)]
fn spawn_detached_daemon(
    daemon_bin: &Path,
    paths: &DaemonRuntimePaths,
) -> Result<Child, BootstrapError> {
    let log_path = daemon_log_path(paths);
    let log_unavailable = |err: std::io::Error| BootstrapError::LogUnavailable {
        path: log_path.clone(),
        detail: err.to_string(),
    };
    std::fs::create_dir_all(paths.root_dir()).map_err(log_unavailable)?;
    let log = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&log_path)
        .map_err(log_unavailable)?;
    let log_for_stdout = log.try_clone().map_err(log_unavailable)?;

    let mut cmd = Command::new(daemon_bin);
    cmd.env("MELLOS_RUNTIME_DIR", paths.root_dir())
        .stdin(Stdio::null())
        .stdout(log_for_stdout)
        .stderr(log);

    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        const DETACHED_PROCESS: u32 = 0x0000_0008;
        cmd.creation_flags(CREATE_NO_WINDOW | DETACHED_PROCESS);
    }

    cmd.spawn().map_err(|err| BootstrapError::SpawnFailed {
        binary: daemon_bin.to_path_buf(),
        detail: err.to_string(),
    })
}
