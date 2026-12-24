//! `mellos map`: one call to the map server of Mellos Mapping.
//!
//! The server speaks MCP over its standard input and output. An agent that keeps it as an MCP
//! server of its own holds one process of about 130 MB for as long as it runs; here it runs for
//! the one call, about 0.2 seconds, and any agent that has a shell can make it.

use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::thread;
use std::time::Duration;

use clap::ValueEnum;
use mellos_core::data::daemon_location::UNIT_DIR_ENV;
use mellos_core::data::practice_layout::PracticeLayout;
use serde_json::{Value, json};
use thiserror::Error;

pub const DEFAULT_MAP_TIMEOUT: Duration = Duration::from_secs(15);

/// The server's tools that read or change a map. Its others open a pane on the person's screen
/// and choose when an agent draws maps, which the session brief says.
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum MapTool {
    /// Show pages, nodes and edges as data, with the revision to change them by.
    Read,
    /// Show a page as a drawing in text.
    View,
    /// Add a design: layers, nodes and the edges between them.
    Declare,
    /// Record progress on nodes, or revise them.
    Update,
    /// Several changes to one page, all or none.
    Batch,
    /// Remove nodes, edges, groups, layers or whole pages.
    Remove,
}

impl MapTool {
    const fn server_name(self) -> &'static str {
        match self {
            Self::Read => "mmap_read",
            Self::View => "mmap_view",
            Self::Declare => "mmap_declare",
            Self::Update => "mmap_update",
            Self::Batch => "mmap_batch",
            Self::Remove => "mmap_remove",
        }
    }
}

#[derive(Debug, Error)]
pub enum MapError {
    #[error("{UNIT_DIR_ENV} is not set: a map belongs to a unit, so this runs in a unit's session")]
    NotInAUnit,
    #[error("the map server is not installed beside this program; run scripts/install.ps1")]
    NotInstalled,
    #[error("cannot read the input: {0}")]
    Input(std::io::Error),
    #[error("the input is not JSON: {0}")]
    InputNotJson(serde_json::Error),
    #[error("cannot run the map server with `node`: {0}")]
    Server(#[from] std::io::Error),
    #[error("the map server ended without an answer{}", format_stderr(.stderr))]
    NoAnswer { stderr: String },
    #[error(
        "the map server did not answer within {timeout_ms}ms{}",
        format_stderr(.stderr)
    )]
    TimedOut { timeout_ms: u128, stderr: String },
    #[error("the map server's answer is not understood: {detail}{}", format_stderr(.stderr))]
    Answer { detail: String, stderr: String },
    #[error("{0}")]
    Refused(String),
}

fn format_stderr(stderr: &str) -> String {
    let trimmed = stderr.trim();
    if trimmed.is_empty() {
        String::new()
    } else {
        format!(" (stderr: {trimmed})")
    }
}

/// `-` is the standard input. PowerShell can put a byte order mark in front of what it pipes.
fn read_input(input: Option<&Path>) -> Result<Value, MapError> {
    let Some(path) = input else {
        return Ok(json!({}));
    };
    let mut text = String::new();
    if path == Path::new("-") {
        std::io::stdin()
            .read_to_string(&mut text)
            .map_err(MapError::Input)?;
    } else {
        text = std::fs::read_to_string(path).map_err(MapError::Input)?;
    }
    serde_json::from_str(text.trim_start_matches('\u{feff}')).map_err(MapError::InputNotJson)
}

/// The text of a tool's answer, without its line on who watches the map in a terminal pane:
/// that line asks the agent to open one.
fn answer_text(result: &Value) -> Result<String, MapError> {
    let text = result["content"][0]["text"]
        .as_str()
        .ok_or_else(|| MapError::Answer {
            detail: result.to_string(),
            stderr: String::new(),
        })?;
    if result["isError"] == true {
        return Err(MapError::Refused(text.to_owned()));
    }
    Ok(text
        .lines()
        .filter(|line| !line.starts_with("pane: "))
        .collect::<Vec<_>>()
        .join("\n"))
}

enum ReadOutcome {
    Answered(Value),
    Refused(String),
    NoAnswer,
    BadAnswer(String),
    Io(std::io::Error),
}

struct MapServer {
    child: Child,
}

impl Drop for MapServer {
    fn drop(&mut self) {
        if matches!(self.child.try_wait(), Ok(None)) {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }
}

impl MapServer {
    fn start(program: &Path, unit_dir: &Path) -> Result<Self, MapError> {
        let child = Command::new("node")
            .arg(program)
            .current_dir(unit_dir)
            .env("MELLOS_MAPPING_CWD", unit_dir)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()?;
        Ok(Self { child })
    }

    fn finish_and_collect_stderr(
        mut self,
        stdout_handle: thread::JoinHandle<()>,
        stderr_handle: thread::JoinHandle<String>,
        force_kill: bool,
    ) -> String {
        if force_kill {
            let _ = self.child.kill();
        }
        let _ = self.child.wait();
        let _ = stdout_handle.join();
        stderr_handle.join().unwrap_or_default()
    }

    /// Says `messages`, the last of them a request, and returns what the server answers to it.
    fn ask(self, messages: &[Value]) -> Result<Value, MapError> {
        self.ask_with_timeout(messages, DEFAULT_MAP_TIMEOUT)
    }

    fn ask_with_timeout(
        mut self,
        messages: &[Value],
        timeout: Duration,
    ) -> Result<Value, MapError> {
        let expected_id = messages.last().ok_or_else(|| MapError::NoAnswer {
            stderr: String::new(),
        })?["id"]
            .clone();
        let mut stdin = self.child.stdin.take().ok_or_else(|| MapError::NoAnswer {
            stderr: String::new(),
        })?;
        let stdout = self.child.stdout.take().ok_or_else(|| MapError::NoAnswer {
            stderr: String::new(),
        })?;
        let stderr = self.child.stderr.take().ok_or_else(|| MapError::NoAnswer {
            stderr: String::new(),
        })?;

        let stderr_handle = thread::spawn(move || {
            let mut buf = String::new();
            let mut reader = stderr;
            let _ = reader.read_to_string(&mut buf);
            buf
        });

        let (tx, rx) = mpsc::sync_channel::<ReadOutcome>(1);
        let stdout_handle = thread::spawn(move || {
            let outcome = read_until_response(stdout, &expected_id);
            let _ = tx.send(outcome);
        });

        for message in messages {
            if let Err(err) = writeln!(stdin, "{message}") {
                drop(stdin);
                let stderr_text =
                    self.finish_and_collect_stderr(stdout_handle, stderr_handle, true);
                if !stderr_text.trim().is_empty() {
                    return Err(MapError::NoAnswer {
                        stderr: stderr_text,
                    });
                }
                return Err(MapError::Server(err));
            }
        }
        let _ = stdin.flush();

        let received = rx.recv_timeout(timeout);
        // The server ends when its input does.
        drop(stdin);

        match received {
            Ok(ReadOutcome::Answered(value)) => {
                let _ = self.finish_and_collect_stderr(stdout_handle, stderr_handle, false);
                Ok(value)
            }
            Ok(ReadOutcome::Refused(reason)) => {
                let _ = self.finish_and_collect_stderr(stdout_handle, stderr_handle, false);
                Err(MapError::Refused(reason))
            }
            Ok(ReadOutcome::NoAnswer) | Err(RecvTimeoutError::Disconnected) => {
                let stderr_text =
                    self.finish_and_collect_stderr(stdout_handle, stderr_handle, true);
                Err(MapError::NoAnswer {
                    stderr: stderr_text,
                })
            }
            Ok(ReadOutcome::BadAnswer(detail)) => {
                let stderr_text =
                    self.finish_and_collect_stderr(stdout_handle, stderr_handle, true);
                Err(MapError::Answer {
                    detail,
                    stderr: stderr_text,
                })
            }
            Ok(ReadOutcome::Io(err)) => {
                let _ = self.finish_and_collect_stderr(stdout_handle, stderr_handle, true);
                Err(MapError::Server(err))
            }
            Err(RecvTimeoutError::Timeout) => {
                let stderr_text =
                    self.finish_and_collect_stderr(stdout_handle, stderr_handle, true);
                Err(MapError::TimedOut {
                    timeout_ms: timeout.as_millis(),
                    stderr: stderr_text,
                })
            }
        }
    }
}

fn read_until_response<R: Read>(stdout: R, expected_id: &Value) -> ReadOutcome {
    for line in BufReader::new(stdout).lines() {
        let line = match line {
            Ok(line) => line,
            Err(err) => return ReadOutcome::Io(err),
        };
        let mut message: Value = match serde_json::from_str(&line) {
            Ok(parsed) => parsed,
            Err(err) => return ReadOutcome::BadAnswer(err.to_string()),
        };
        if message["id"] == *expected_id {
            return match message["error"]["message"].as_str() {
                Some(refusal) => ReadOutcome::Refused(refusal.to_owned()),
                None => ReadOutcome::Answered(message["result"].take()),
            };
        }
    }
    ReadOutcome::NoAnswer
}

fn conversation(request: &str, params: &Value) -> [Value; 3] {
    [
        json!({ "jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {
            "protocolVersion": "2025-06-18",
            "capabilities": {},
            "clientInfo": { "name": "mellos", "version": env!("CARGO_PKG_VERSION") },
        } }),
        json!({ "jsonrpc": "2.0", "method": "notifications/initialized" }),
        json!({ "jsonrpc": "2.0", "id": 2, "method": request, "params": params }),
    ]
}

fn map_server_path_beside(cli_exe: &Path) -> Result<PathBuf, MapError> {
    let server = PracticeLayout::beside(cli_exe).map_server_path();
    if server.is_file() {
        Ok(server)
    } else {
        Err(MapError::NotInstalled)
    }
}

fn server_for_this_unit(cli_exe: &Path) -> Result<MapServer, MapError> {
    let unit_dir = std::env::var_os(UNIT_DIR_ENV)
        .map(PathBuf::from)
        .ok_or(MapError::NotInAUnit)?;
    let server = map_server_path_beside(cli_exe)?;
    MapServer::start(&server, &unit_dir)
}

pub fn call_map_tool(
    cli_exe: &Path,
    tool: MapTool,
    input: Option<&Path>,
) -> Result<String, MapError> {
    let params = json!({ "name": tool.server_name(), "arguments": read_input(input)? });
    answer_text(&server_for_this_unit(cli_exe)?.ask(&conversation("tools/call", &params))?)
}

/// What `tool` does and the JSON schema of its input.
pub fn describe_map_tool(cli_exe: &Path, tool: MapTool) -> Result<Value, MapError> {
    let listed = server_for_this_unit(cli_exe)?.ask(&conversation("tools/list", &json!({})))?;
    listed["tools"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|listed| listed["name"] == tool.server_name())
        .map(|listed| {
            json!({ "description": listed["description"], "input_schema": listed["inputSchema"] })
        })
        .ok_or_else(|| MapError::Answer {
            detail: format!("it has no tool {}", tool.server_name()),
            stderr: String::new(),
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_answer_is_its_text_without_the_line_about_the_pane() {
        let answer = json!({ "content": [{ "type": "text",
            "text": "map now: 1 node(s)\nrevision: ab\npane: CLOSED - open it" }] });
        assert_eq!(
            answer_text(&answer).expect("text"),
            "map now: 1 node(s)\nrevision: ab"
        );
    }

    #[test]
    fn a_refused_change_is_an_error_with_the_servers_reason() {
        let answer =
            json!({ "isError": true, "content": [{ "type": "text", "text": "CONFLICT" }] });
        assert_eq!(
            answer_text(&answer).expect_err("refused").to_string(),
            "CONFLICT"
        );
    }

    #[test]
    fn read_input_handles_missing_path_and_strips_utf8_bom() {
        assert_eq!(read_input(None).expect("empty object"), json!({}));

        let dir = tempfile::tempdir().expect("tempdir");
        let file = dir.path().join("input.json");
        std::fs::write(&file, "\u{feff}{\"page\":\"core\"}").expect("write");
        assert_eq!(
            read_input(Some(&file)).expect("parsed"),
            json!({ "page": "core" })
        );
    }

    #[test]
    fn map_server_path_requires_an_installed_file() {
        let dir = tempfile::tempdir().expect("tempdir");
        let cli_exe = dir.path().join("mellos.exe");
        assert!(matches!(
            map_server_path_beside(&cli_exe),
            Err(MapError::NotInstalled)
        ));

        let expected = PracticeLayout::beside(&cli_exe).map_server_path();
        std::fs::create_dir_all(expected.parent().expect("parent")).expect("mkdir");
        std::fs::write(&expected, "// server").expect("write");
        assert_eq!(map_server_path_beside(&cli_exe).expect("found"), expected);
    }

    #[cfg(windows)]
    fn spawn_cmd(script: &str, env: Option<(&str, &str)>) -> MapServer {
        let mut cmd = Command::new("cmd");
        cmd.args(["/C", script])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        if let Some((key, val)) = env {
            cmd.env(key, val);
        }
        let child = cmd.spawn().expect("spawn cmd");
        MapServer { child }
    }

    #[cfg(windows)]
    #[test]
    fn server_returns_matching_response_captures_stderr_and_times_out() {
        let server = spawn_cmd(
            "echo %MELLOS_TEST_REPLY%",
            Some((
                "MELLOS_TEST_REPLY",
                r#"{"jsonrpc":"2.0","id":2,"result":{"ok":true}}"#,
            )),
        );
        let reply = server
            .ask_with_timeout(
                &conversation("tools/list", &json!({})),
                Duration::from_secs(5),
            )
            .expect("reply");
        assert_eq!(reply, json!({ "ok": true }));

        let crashing = spawn_cmd("echo fatal boom 1>&2 & exit /b 1", None);
        let err = crashing
            .ask_with_timeout(
                &conversation("tools/list", &json!({})),
                Duration::from_secs(5),
            )
            .expect_err("no answer");
        assert!(matches!(err, MapError::NoAnswer { .. }));
        assert!(
            err.to_string().contains("fatal boom"),
            "expected stderr in error, got: {err}"
        );

        let hanging = MapServer {
            child: Command::new("findstr")
                .arg("^__mellos_never_matches__$")
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()
                .expect("spawn findstr"),
        };
        let err = hanging
            .ask_with_timeout(
                &conversation("tools/list", &json!({})),
                Duration::from_millis(120),
            )
            .expect_err("timeout");
        assert!(matches!(err, MapError::TimedOut { .. }));
    }
}
