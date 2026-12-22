//! `mellos map`: one call to the map server of Mellos Mapping.
//!
//! The server speaks MCP over its standard input and output. An agent that keeps it as an MCP
//! server of its own holds one process of about 130 MB for as long as it runs; here it runs for
//! the one call, about 0.2 seconds, and any agent that has a shell can make it.

use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};

use clap::ValueEnum;
use mellos_adapters::adapter::UNIT_DIR_ENV;
use mellos_adapters::building_practice::BuildingPractice;
use serde_json::{Value, json};
use thiserror::Error;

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
    #[error("the map server ended without an answer")]
    NoAnswer,
    #[error("the map server's answer is not understood: {0}")]
    Answer(String),
    #[error("{0}")]
    Refused(String),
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
        .ok_or_else(|| MapError::Answer(result.to_string()))?;
    if result["isError"] == true {
        return Err(MapError::Refused(text.to_owned()));
    }
    Ok(text
        .lines()
        .filter(|line| !line.starts_with("pane: "))
        .collect::<Vec<_>>()
        .join("\n"))
}

struct MapServer(Child);

impl MapServer {
    fn start(program: &Path, unit_dir: &Path) -> Result<Self, MapError> {
        let child = Command::new("node")
            .arg(program)
            .current_dir(unit_dir)
            .env("MELLOS_MAPPING_CWD", unit_dir)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()?;
        Ok(Self(child))
    }

    /// Says `messages`, the last of them a request, and returns what the server answers to it.
    fn ask(mut self, messages: &[Value]) -> Result<Value, MapError> {
        let id = &messages.last().ok_or(MapError::NoAnswer)?["id"];
        let mut stdin = self.0.stdin.take().ok_or(MapError::NoAnswer)?;
        for message in messages {
            writeln!(stdin, "{message}")?;
        }
        let stdout = self.0.stdout.take().ok_or(MapError::NoAnswer)?;
        let mut answer = Err(MapError::NoAnswer);
        for line in BufReader::new(stdout).lines() {
            let mut message: Value =
                serde_json::from_str(&line?).map_err(|err| MapError::Answer(err.to_string()))?;
            if message["id"] == *id {
                answer = match message["error"]["message"].as_str() {
                    Some(refusal) => Err(MapError::Refused(refusal.to_owned())),
                    None => Ok(message["result"].take()),
                };
                break;
            }
        }
        // The server ends when its input does.
        drop(stdin);
        self.0.wait()?;
        answer
    }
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

fn server_for_this_unit(cli_exe: &Path) -> Result<MapServer, MapError> {
    let unit_dir = std::env::var_os(UNIT_DIR_ENV)
        .map(PathBuf::from)
        .ok_or(MapError::NotInAUnit)?;
    let practice = BuildingPractice::beside(cli_exe)?.ok_or(MapError::NotInstalled)?;
    MapServer::start(practice.map_server(), &unit_dir)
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
        .ok_or_else(|| MapError::Answer(format!("it has no tool {}", tool.server_name())))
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
}
