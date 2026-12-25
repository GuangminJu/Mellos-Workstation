use std::ffi::OsStr;
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use serde::Serialize;

use crate::daemon_config::{resolve_key, resolve_mellos_dir, resolve_port};

/// Restoring several persisted repositories on startup can take several seconds before `/health` answers.
pub const DEFAULT_DAEMON_LAUNCH_TIMEOUT: Duration = Duration::from_secs(30);
const HEALTH_PROBE_TIMEOUT: Duration = Duration::from_millis(250);
const POLL_INTERVAL: Duration = Duration::from_millis(100);

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum DaemonLaunchReport {
    AlreadyRunning { port: u16 },
    Spawned { binary: String, port: u16 },
    BinaryNotFound { searched: Vec<String> },
    SpawnFailed { binary: String, detail: String },
    ExitedEarly { binary: String, exit_status: String },
    TimedOut { binary: String, timeout_ms: u64 },
}

fn daemon_binary_name() -> &'static str {
    if cfg!(windows) {
        "mellosd.exe"
    } else {
        "mellosd"
    }
}

/// Probes `http://127.0.0.1:<port>/api/v1/health` over a short loopback TCP connection.
#[must_use]
pub fn probe_loopback_health(port: u16) -> bool {
    let addr = SocketAddr::from(([127, 0, 0, 1], port));
    let Ok(mut stream) = TcpStream::connect_timeout(&addr, HEALTH_PROBE_TIMEOUT) else {
        return false;
    };
    let _ = stream.set_read_timeout(Some(HEALTH_PROBE_TIMEOUT));
    let _ = stream.set_write_timeout(Some(HEALTH_PROBE_TIMEOUT));
    let request = format!(
        "GET /api/v1/health HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n\r\n"
    );
    if stream.write_all(request.as_bytes()).is_err() {
        return false;
    }
    let mut buf = [0u8; 64];
    let Ok(n) = stream.read(&mut buf) else {
        return false;
    };
    let head = String::from_utf8_lossy(&buf[..n]);
    head.starts_with("HTTP/1.1 200") || head.starts_with("HTTP/1.0 200")
}

/// Locates `mellosd` in priority order:
/// 1. `MELLOS_DAEMON_BIN` override
/// 2. Sibling binary beside the desktop executable
/// 3. Dev workspace `target/{debug,release}/mellosd(.exe)` up to 6 parent directories
/// 4. Directories listed in `PATH`
pub fn find_daemon_binary(
    desktop_exe: Option<&Path>,
    cwd: Option<&Path>,
    env_override: Option<&str>,
    path_env: Option<&OsStr>,
) -> Result<PathBuf, Vec<PathBuf>> {
    let bin_name = daemon_binary_name();
    let mut searched = Vec::new();

    if let Some(raw) = env_override.map(str::trim).filter(|s| !s.is_empty()) {
        let candidate = PathBuf::from(raw);
        if candidate.is_file() {
            return Ok(candidate);
        }
        searched.push(candidate);
    }

    if let Some(parent) = desktop_exe.and_then(Path::parent) {
        let sibling = parent.join(bin_name);
        if sibling.is_file() {
            return Ok(sibling);
        }
        searched.push(sibling);
    }

    for anchor in [desktop_exe.and_then(Path::parent), cwd]
        .into_iter()
        .flatten()
    {
        for ancestor in anchor.ancestors().take(6) {
            for profile in ["debug", "release"] {
                let candidate = ancestor.join("target").join(profile).join(bin_name);
                if candidate.is_file() {
                    return Ok(candidate);
                }
                searched.push(candidate);
            }
        }
    }

    if let Some(raw_path) = path_env {
        for dir in std::env::split_paths(raw_path) {
            let candidate = dir.join(bin_name);
            if candidate.is_file() {
                return Ok(candidate);
            }
        }
    }

    Err(searched)
}

/// Ensures `mellosd` is running and has written a readable `daemon.key` + healthy loopback port.
/// Detached child persists independently after the desktop window closes.
pub fn ensure_daemon_running(timeout: Duration) -> DaemonLaunchReport {
    let mellos_dir = resolve_mellos_dir().ok();
    let current_port = resolve_port(mellos_dir.as_deref()).value();
    if probe_loopback_health(current_port) && resolve_key(mellos_dir.as_deref()).is_ok() {
        return DaemonLaunchReport::AlreadyRunning { port: current_port };
    }

    let current_exe = std::env::current_exe().ok();
    let cwd = std::env::current_dir().ok();
    let env_override = std::env::var("MELLOS_DAEMON_BIN").ok();
    let path_env = std::env::var_os("PATH");

    let daemon_bin = match find_daemon_binary(
        current_exe.as_deref(),
        cwd.as_deref(),
        env_override.as_deref(),
        path_env.as_deref(),
    ) {
        Ok(bin) => bin,
        Err(searched) => {
            return DaemonLaunchReport::BinaryNotFound {
                searched: searched
                    .into_iter()
                    .take(6)
                    .map(|p| p.display().to_string())
                    .collect(),
            };
        }
    };

    let child = match spawn_detached_daemon(&daemon_bin, mellos_dir.as_deref()) {
        Ok(child) => child,
        Err(detail) => {
            return DaemonLaunchReport::SpawnFailed {
                binary: daemon_bin.display().to_string(),
                detail,
            };
        }
    };

    wait_for_spawned_daemon(child, &daemon_bin, timeout, || {
        let port = resolve_port(mellos_dir.as_deref()).value();
        (probe_loopback_health(port) && resolve_key(mellos_dir.as_deref()).is_ok()).then_some(port)
    })
}

fn wait_for_spawned_daemon(
    mut child: Child,
    daemon_bin: &Path,
    timeout: Duration,
    ready_port: impl Fn() -> Option<u16>,
) -> DaemonLaunchReport {
    let deadline = Instant::now() + timeout;
    while Instant::now() < deadline {
        if let Some(port) = ready_port() {
            drop(child);
            return DaemonLaunchReport::Spawned {
                binary: daemon_bin.display().to_string(),
                port,
            };
        }
        if let Ok(Some(status)) = child.try_wait() {
            if let Some(port) = ready_port() {
                return DaemonLaunchReport::AlreadyRunning { port };
            }
            return DaemonLaunchReport::ExitedEarly {
                binary: daemon_bin.display().to_string(),
                exit_status: status.to_string(),
            };
        }
        std::thread::sleep(POLL_INTERVAL);
    }

    drop(child);
    DaemonLaunchReport::TimedOut {
        binary: daemon_bin.display().to_string(),
        timeout_ms: u64::try_from(timeout.as_millis()).unwrap_or(u64::MAX),
    }
}

#[allow(clippy::zombie_processes)]
fn spawn_detached_daemon(daemon_bin: &Path, mellos_dir: Option<&Path>) -> Result<Child, String> {
    let mut cmd = Command::new(daemon_bin);
    cmd.stdin(Stdio::null());
    match mellos_dir {
        Some(dir) => {
            std::fs::create_dir_all(dir).map_err(|err| err.to_string())?;
            let log = std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(dir.join("mellosd.log"))
                .map_err(|err| err.to_string())?;
            let log_for_stdout = log.try_clone().map_err(|err| err.to_string())?;
            cmd.env("MELLOS_RUNTIME_DIR", dir)
                .stdout(log_for_stdout)
                .stderr(log);
        }
        None => {
            cmd.stdout(Stdio::null()).stderr(Stdio::null());
        }
    }

    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        const DETACHED_PROCESS: u32 = 0x0000_0008;
        cmd.creation_flags(CREATE_NO_WINDOW | DETACHED_PROCESS);
    }

    cmd.spawn().map_err(|err| err.to_string())
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::net::TcpListener;
    use std::thread;

    use super::*;

    fn scratch_dir(label: &str) -> PathBuf {
        let unique = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("clock")
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("mellos_launcher_{label}_{unique}"));
        fs::create_dir_all(&dir).expect("scratch dir");
        dir
    }

    #[test]
    fn find_daemon_binary_checks_env_sibling_and_workspace_target() {
        let root = scratch_dir("find");
        let bin_name = daemon_binary_name();

        // 1. Workspace target/debug fallback.
        let dev_bin = root.join("target").join("debug").join(bin_name);
        fs::create_dir_all(dev_bin.parent().expect("parent")).expect("target dir");
        fs::write(&dev_bin, b"bin").expect("dev bin");
        let nested_cwd = root.join("apps").join("desktop");
        fs::create_dir_all(&nested_cwd).expect("cwd");
        assert_eq!(
            find_daemon_binary(None, Some(&nested_cwd), None, None),
            Ok(dev_bin.clone())
        );

        // 2. Sibling beside desktop exe takes priority over workspace fallback.
        let bundle_dir = root.join("bundle");
        fs::create_dir_all(&bundle_dir).expect("bundle");
        let sibling_bin = bundle_dir.join(bin_name);
        fs::write(&sibling_bin, b"sibling").expect("sibling bin");
        let fake_desktop = bundle_dir.join("mellos-desktop.exe");
        assert_eq!(
            find_daemon_binary(Some(&fake_desktop), Some(&nested_cwd), None, None),
            Ok(sibling_bin)
        );

        // 3. Explicit env override wins over everything.
        let explicit = root.join("custom-mellosd.exe");
        fs::write(&explicit, b"explicit").expect("explicit bin");
        assert_eq!(
            find_daemon_binary(
                Some(&fake_desktop),
                Some(&nested_cwd),
                Some(&explicit.display().to_string()),
                None,
            ),
            Ok(explicit)
        );

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn probe_loopback_health_detects_200_ok_and_closed_ports() {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind ephemeral");
        let port = listener.local_addr().expect("addr").port();
        let handle = thread::spawn(move || {
            if let Ok((mut stream, _)) = listener.accept() {
                let mut req = [0u8; 256];
                let _ = stream.read(&mut req);
                let _ = stream.write_all(
                    b"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: 15\r\n\r\n{\"status\":\"ok\"}",
                );
            }
        });

        assert!(probe_loopback_health(port));
        let _ = handle.join();
        assert!(!probe_loopback_health(port));
    }

    #[test]
    fn wait_for_spawned_daemon_reports_early_exit_without_waiting_for_timeout() {
        let mut cmd = if cfg!(windows) {
            let mut c = Command::new("cmd");
            c.args(["/c", "exit", "1"]);
            c
        } else {
            let mut c = Command::new("sh");
            c.args(["-c", "exit 1"]);
            c
        };
        let child = cmd
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("spawn short-lived process");

        let started = Instant::now();
        let report = wait_for_spawned_daemon(
            child,
            Path::new("mellosd.exe"),
            Duration::from_secs(30),
            || None,
        );
        assert!(started.elapsed() < Duration::from_secs(5));
        assert!(matches!(report, DaemonLaunchReport::ExitedEarly { .. }));
    }
}
