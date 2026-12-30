use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::time::{Duration, Instant};

use serde::Deserialize;

use crate::daemon_config::{
    resolve_daemon_pid, resolve_key, resolve_mellos_dir, resolve_port, ConfigError, DaemonKey,
    DaemonPort,
};
use crate::daemon_launcher::probe_loopback_health;
use crate::process_wait::wait_for_pid_exit;

pub const DEFAULT_DAEMON_STOP_TIMEOUT: Duration = Duration::from_secs(10);
const HTTP_IO_TIMEOUT: Duration = Duration::from_millis(500);
const POLL_INTERVAL: Duration = Duration::from_millis(100);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StopMode {
    StopAll,
    PreserveSessions,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StopOutcome {
    Stopped,
    AlreadyStopped,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StopError {
    MissingKey(ConfigError),
    RequestFailed(String),
    Rejected { status: u16 },
    TimedOut { timeout_ms: u64 },
}

/// Stops the running `mellosd` over its loopback HTTP endpoint and waits until it stops
/// answering (and exits, when its PID is known). Returns `AlreadyStopped` when no daemon answers
/// on the configured port.
pub fn stop_daemon(timeout: Duration) -> Result<StopOutcome, StopError> {
    stop_daemon_with_mode(StopMode::StopAll, timeout)
}

/// Stops the running `mellosd` for a restart, preserving currently running units in SQLite so the
/// restarted daemon automatically resumes their sessions, and waits until the old daemon exits.
pub fn stop_daemon_preserving_sessions(timeout: Duration) -> Result<StopOutcome, StopError> {
    stop_daemon_with_mode(StopMode::PreserveSessions, timeout)
}

fn stop_daemon_with_mode(mode: StopMode, timeout: Duration) -> Result<StopOutcome, StopError> {
    let mellos_dir = resolve_mellos_dir().ok();
    let port = resolve_port(mellos_dir.as_deref());
    let key = resolve_key(mellos_dir.as_deref());
    let daemon_pid = resolve_daemon_pid(mellos_dir.as_deref(), port);
    stop_daemon_on_with_mode(port, key, mode, daemon_pid, timeout)
}

pub fn stop_daemon_on_with_mode(
    port: DaemonPort,
    key: Result<DaemonKey, ConfigError>,
    mode: StopMode,
    daemon_pid: Option<u32>,
    timeout: Duration,
) -> Result<StopOutcome, StopError> {
    if !probe_loopback_health(port.value()) {
        return Ok(StopOutcome::AlreadyStopped);
    }

    let key = key.map_err(StopError::MissingKey)?;
    let body = match mode {
        StopMode::StopAll => "{}",
        StopMode::PreserveSessions => "{\"preserve_sessions\":true}",
    };
    let request = format!(
        "POST /api/v1/daemon/stop HTTP/1.1\r\n\
         Host: 127.0.0.1:{}\r\n\
         X-Mellos-Key: {}\r\n\
         Content-Type: application/json\r\n\
         Content-Length: {}\r\n\
         Connection: close\r\n\r\n{}",
        port.value(),
        key.as_header_value(),
        body.len(),
        body,
    );
    let response = send_loopback_http(port, &request).map_err(StopError::RequestFailed)?;
    let status = parse_http_status(&response)
        .ok_or_else(|| StopError::RequestFailed("malformed HTTP response".to_owned()))?;
    if !(200..300).contains(&status) {
        return Err(StopError::Rejected { status });
    }

    let deadline = Instant::now() + timeout;
    while Instant::now() < deadline {
        if !probe_loopback_health(port.value()) {
            if let Some(pid) = daemon_pid {
                let remaining = deadline.saturating_duration_since(Instant::now());
                if !wait_for_pid_exit(pid, remaining) {
                    return Err(StopError::TimedOut {
                        timeout_ms: u64::try_from(timeout.as_millis()).unwrap_or(u64::MAX),
                    });
                }
            }
            return Ok(StopOutcome::Stopped);
        }
        std::thread::sleep(POLL_INTERVAL);
    }

    Err(StopError::TimedOut {
        timeout_ms: u64::try_from(timeout.as_millis()).unwrap_or(u64::MAX),
    })
}

#[derive(Deserialize)]
struct RawLanguageSetting {
    language: Option<String>,
}

/// Reads the BOSS's saved language from a running daemon, if reachable.
pub fn read_daemon_language() -> Option<String> {
    let mellos_dir = resolve_mellos_dir().ok();
    let port = resolve_port(mellos_dir.as_deref());
    let key = resolve_key(mellos_dir.as_deref()).ok()?;
    read_daemon_language_on(port, &key)
}

pub(crate) fn read_daemon_language_on(port: DaemonPort, key: &DaemonKey) -> Option<String> {
    let request = format!(
        "GET /api/v1/settings/language HTTP/1.1\r\n\
         Host: 127.0.0.1:{}\r\n\
         X-Mellos-Key: {}\r\n\
         Accept: application/json\r\n\
         Connection: close\r\n\r\n",
        port.value(),
        key.as_header_value(),
    );
    let response = send_loopback_http(port, &request).ok()?;
    let status = parse_http_status(&response)?;
    if !(200..300).contains(&status) {
        return None;
    }
    let (_, body) = response.split_once("\r\n\r\n")?;
    let parsed: RawLanguageSetting = serde_json::from_str(body.trim()).ok()?;
    parsed.language
}

fn send_loopback_http(port: DaemonPort, request: &str) -> Result<String, String> {
    let addr = SocketAddr::from(([127, 0, 0, 1], port.value()));
    let mut stream =
        TcpStream::connect_timeout(&addr, HTTP_IO_TIMEOUT).map_err(|err| err.to_string())?;
    let _ = stream.set_read_timeout(Some(HTTP_IO_TIMEOUT));
    let _ = stream.set_write_timeout(Some(HTTP_IO_TIMEOUT));
    stream
        .write_all(request.as_bytes())
        .map_err(|err| err.to_string())?;
    let mut raw = Vec::new();
    let _ = stream.read_to_end(&mut raw);
    Ok(String::from_utf8_lossy(&raw).into_owned())
}

fn parse_http_status(response: &str) -> Option<u16> {
    let status_line = response.lines().next()?;
    let mut parts = status_line.split_whitespace();
    let version = parts.next()?;
    if !version.starts_with("HTTP/1.") {
        return None;
    }
    parts.next()?.parse::<u16>().ok()
}

#[cfg(test)]
mod tests {
    use std::net::TcpListener;
    use std::sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    };
    use std::thread;

    use super::*;

    fn stop_daemon_on(
        port: DaemonPort,
        key: Result<DaemonKey, ConfigError>,
        timeout: Duration,
    ) -> Result<StopOutcome, StopError> {
        stop_daemon_on_with_mode(port, key, StopMode::StopAll, None, timeout)
    }

    fn ephemeral_port() -> (TcpListener, DaemonPort) {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind ephemeral");
        let port = DaemonPort::from_u16(listener.local_addr().expect("addr").port()).expect("port");
        (listener, port)
    }

    fn read_http_request(stream: &mut TcpStream) -> String {
        let _ = stream.set_read_timeout(Some(Duration::from_millis(250)));
        let mut buf = [0u8; 2048];
        let n = stream.read(&mut buf).unwrap_or(0);
        String::from_utf8_lossy(&buf[..n]).into_owned()
    }

    #[test]
    fn closed_port_reports_already_stopped_without_requiring_a_key() {
        let (listener, port) = ephemeral_port();
        drop(listener);
        let outcome = stop_daemon_on(
            port,
            Err(ConfigError::KeyReadFailed),
            Duration::from_millis(200),
        );
        assert_eq!(outcome, Ok(StopOutcome::AlreadyStopped));
    }

    #[test]
    fn stops_running_daemon_with_key_header_and_waits_for_shutdown() {
        let (listener, port) = ephemeral_port();
        let saw_auth = Arc::new(AtomicBool::new(false));
        let saw_auth_thread = Arc::clone(&saw_auth);

        let server = thread::spawn(move || {
            for _ in 0..2 {
                let Ok((mut stream, _)) = listener.accept() else {
                    break;
                };
                let req = read_http_request(&mut stream);
                if req.starts_with("GET /api/v1/health ") {
                    let _ = stream.write_all(
                        b"HTTP/1.1 200 OK\r\nContent-Length: 15\r\nConnection: close\r\n\r\n{\"status\":\"ok\"}",
                    );
                } else if req.starts_with("POST /api/v1/daemon/stop ") {
                    if req.contains("X-Mellos-Key: test-boss-key\r\n") {
                        saw_auth_thread.store(true, Ordering::SeqCst);
                    }
                    let _ = stream.write_all(
                        b"HTTP/1.1 200 OK\r\nContent-Length: 17\r\nConnection: close\r\n\r\n{\"stopping\":true}",
                    );
                    break;
                }
            }
            // Dropping listener simulates the daemon exiting after handling stop.
        });

        let key = DaemonKey::parse("test-boss-key");
        let outcome = stop_daemon_on(port, key, Duration::from_secs(2));
        let _ = server.join();
        assert_eq!(outcome, Ok(StopOutcome::Stopped));
        assert!(saw_auth.load(Ordering::SeqCst));
    }

    #[test]
    fn running_daemon_without_key_returns_missing_key_error() {
        let (listener, port) = ephemeral_port();
        let server = thread::spawn(move || {
            if let Ok((mut stream, _)) = listener.accept() {
                let _ = read_http_request(&mut stream);
                let _ = stream.write_all(
                    b"HTTP/1.1 200 OK\r\nContent-Length: 15\r\nConnection: close\r\n\r\n{\"status\":\"ok\"}",
                );
            }
        });

        let outcome = stop_daemon_on(
            port,
            Err(ConfigError::KeyReadFailed),
            Duration::from_millis(300),
        );
        let _ = server.join();
        assert_eq!(
            outcome,
            Err(StopError::MissingKey(ConfigError::KeyReadFailed))
        );
    }

    #[test]
    fn non_2xx_stop_response_returns_rejected_status() {
        let (listener, port) = ephemeral_port();
        let server = thread::spawn(move || {
            for _ in 0..2 {
                let Ok((mut stream, _)) = listener.accept() else {
                    break;
                };
                let req = read_http_request(&mut stream);
                if req.starts_with("GET /api/v1/health ") {
                    let _ = stream.write_all(
                        b"HTTP/1.1 200 OK\r\nContent-Length: 15\r\nConnection: close\r\n\r\n{\"status\":\"ok\"}",
                    );
                } else {
                    let _ = stream.write_all(
                        b"HTTP/1.1 401 Unauthorized\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                    );
                    break;
                }
            }
        });

        let outcome = stop_daemon_on(
            port,
            DaemonKey::parse("wrong-key"),
            Duration::from_millis(300),
        );
        let _ = server.join();
        assert_eq!(outcome, Err(StopError::Rejected { status: 401 }));
    }

    #[test]
    fn unresponsive_shutdown_times_out() {
        let (listener, port) = ephemeral_port();
        let done = Arc::new(AtomicBool::new(false));
        let done_thread = Arc::clone(&done);
        let _ = listener.set_nonblocking(true);

        let server = thread::spawn(move || {
            while !done_thread.load(Ordering::SeqCst) {
                if let Ok((mut stream, _)) = listener.accept() {
                    let _ = stream.set_nonblocking(false);
                    let req = read_http_request(&mut stream);
                    if req.starts_with("GET /api/v1/health ") {
                        let _ = stream.write_all(
                            b"HTTP/1.1 200 OK\r\nContent-Length: 15\r\nConnection: close\r\n\r\n{\"status\":\"ok\"}",
                        );
                    } else {
                        let _ = stream.write_all(
                            b"HTTP/1.1 200 OK\r\nContent-Length: 17\r\nConnection: close\r\n\r\n{\"stopping\":true}",
                        );
                    }
                } else {
                    thread::sleep(Duration::from_millis(10));
                }
            }
        });

        let outcome = stop_daemon_on(
            port,
            DaemonKey::parse("valid-key"),
            Duration::from_millis(250),
        );
        done.store(true, Ordering::SeqCst);
        let _ = server.join();
        assert!(matches!(outcome, Err(StopError::TimedOut { .. })));
    }

    #[test]
    fn reads_saved_language_from_daemon() {
        let (listener, port) = ephemeral_port();
        let server = thread::spawn(move || {
            if let Ok((mut stream, _)) = listener.accept() {
                let req = read_http_request(&mut stream);
                assert!(req.starts_with("GET /api/v1/settings/language "));
                assert!(req.contains("X-Mellos-Key: lang-key\r\n"));
                let _ = stream.write_all(
                    b"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: 20\r\nConnection: close\r\n\r\n{\"language\":\"zh-CN\"}",
                );
            }
        });

        let key = DaemonKey::parse("lang-key").expect("key");
        let lang = read_daemon_language_on(port, &key);
        let _ = server.join();
        assert_eq!(lang.as_deref(), Some("zh-CN"));
    }

    #[test]
    fn preserve_sessions_stop_sends_preserve_flag_in_json_body() {
        let (listener, port) = ephemeral_port();
        let saw_preserve = Arc::new(AtomicBool::new(false));
        let saw_preserve_thread = Arc::clone(&saw_preserve);

        let server = thread::spawn(move || {
            for _ in 0..2 {
                let Ok((mut stream, _)) = listener.accept() else {
                    break;
                };
                let req = read_http_request(&mut stream);
                if req.starts_with("GET /api/v1/health ") {
                    let _ = stream.write_all(
                        b"HTTP/1.1 200 OK\r\nContent-Length: 15\r\nConnection: close\r\n\r\n{\"status\":\"ok\"}",
                    );
                } else if req.starts_with("POST /api/v1/daemon/stop ") {
                    if req.contains("{\"preserve_sessions\":true}") {
                        saw_preserve_thread.store(true, Ordering::SeqCst);
                    }
                    let _ = stream.write_all(
                        b"HTTP/1.1 200 OK\r\nContent-Length: 42\r\nConnection: close\r\n\r\n{\"stopping\":true,\"preserve_sessions\":true}",
                    );
                    break;
                }
            }
        });

        let outcome = stop_daemon_on_with_mode(
            port,
            DaemonKey::parse("test-boss-key"),
            StopMode::PreserveSessions,
            None,
            Duration::from_secs(2),
        );
        let _ = server.join();
        assert_eq!(outcome, Ok(StopOutcome::Stopped));
        assert!(saw_preserve.load(Ordering::SeqCst));
    }
}
