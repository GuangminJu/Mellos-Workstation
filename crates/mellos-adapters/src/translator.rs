//! Launch specifications, minimal agent template, and `stream-json` NDJSON protocol codec for
//! the persistent local `agy` translator worker pool.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use mellos_core::data::node::AgentKind;
use mellos_core::rules::translation::TRANSLATOR_MODEL_ID;
use serde_json::{Value, json};
use thiserror::Error;

use crate::adapter::LaunchSpec;

/// Custom agent name registered inside `translator_dir/.agents/agents/mellos-translator.md`.
pub const TRANSLATOR_AGENT_NAME: &str = "mellos-translator";

/// Relative path under `translator_dir` where `agy` discovers the minimal translator agent.
pub const TRANSLATOR_AGENT_REL_PATH: &str = ".agents/agents/mellos-translator.md";

/// Minimal stateless translator agent definition (`excludeDefaultComponents: true`, `tools: []`)
/// so each worker loads ~1.4k tokens instead of the full ~16k-token coding prompt and cannot
/// invoke any tools.
pub const TRANSLATOR_AGENT_MARKDOWN: &str = "\
---
name: mellos-translator
description: Minimal stateless technical translator for Mellos Workstation with no tools.
excludeDefaultComponents: true
tools: []
mainAgent: true
subagent: false
---
You are a precise technical translator for a software engineering workstation.
Translate only the requested text accurately while preserving Markdown structure, code,
identifiers, file paths, URLs, and placeholder tokens verbatim.
Output only the translated text with no commentary, quotes, or surrounding tags.
";

const DISABLE_AUTO_UPDATE: &str = "AGY_CLI_DISABLE_AUTO_UPDATE";

/// Structured error from parsing a line emitted by `agy --output-format stream-json`.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum StreamJsonError {
    #[error("translator worker emitted invalid JSON: {snippet}")]
    InvalidJson { snippet: String },
    #[error("translator worker event '{event}' is missing required field '{field}'")]
    MissingField {
        event: &'static str,
        field: &'static str,
    },
}

/// Cumulative token usage counters reported by `agy` in a `stream-json` `result` event.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct StreamJsonUsage {
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub thinking_tokens: u64,
    pub cache_read_tokens: u64,
    pub total_tokens: u64,
}

/// Outcome of one translation turn reported by a `stream-json` `result` event.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StreamJsonResult {
    pub conversation_id: Option<String>,
    /// Terminal status string (e.g. `"SUCCESS"`, `"ERROR"`, `"CANCELED"`, `"INTERRUPTED"`).
    pub status: String,
    /// Translated output text for this turn.
    pub response: String,
    /// Error detail when `status != "SUCCESS"`.
    pub error: Option<String>,
    /// Cumulative session usage reported by `agy`; check `usage.input_tokens` for rotation.
    pub usage: StreamJsonUsage,
    pub num_turns: u64,
}

impl StreamJsonResult {
    #[must_use]
    pub fn is_success(&self) -> bool {
        self.status == "SUCCESS"
    }
}

/// One parsed NDJSON event line from `agy --output-format stream-json`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StreamJsonEvent {
    Init {
        conversation_id: String,
    },
    TextDelta {
        conversation_id: Option<String>,
        delta: String,
    },
    Result(StreamJsonResult),
    Other,
}

/// Builds the launch specification for a persistent `agy` `stream-json` translator worker
/// running in `translator_dir` with `TRANSLATOR_MODEL_ID` (`gemini-helium-low`).
///
/// Intentionally omits `--dangerously-skip-permissions` and carries zero `MELLOS_*` credentials.
#[must_use]
pub fn translator_worker_launch(translator_dir: &Path) -> LaunchSpec {
    translator_worker_launch_with(PathBuf::from("agy"), translator_dir, TRANSLATOR_MODEL_ID)
}

/// Builds a translator worker launch specification with explicit binary path and model ID.
#[must_use]
pub fn translator_worker_launch_with(
    program: PathBuf,
    translator_dir: &Path,
    model_id: &str,
) -> LaunchSpec {
    LaunchSpec {
        agent: AgentKind::Agy,
        program,
        args: vec![
            "--no-server".to_owned(),
            "--model".to_owned(),
            model_id.to_owned(),
            "--agent".to_owned(),
            TRANSLATOR_AGENT_NAME.to_owned(),
            "--input-format".to_owned(),
            "stream-json".to_owned(),
            "--output-format".to_owned(),
            "stream-json".to_owned(),
            "--disable-slash-commands".to_owned(),
        ],
        working_dir: translator_dir.to_path_buf(),
        env: BTreeMap::from([(DISABLE_AUTO_UPDATE.to_owned(), "1".to_owned())]),
        secret_env: Vec::new(),
    }
}

/// Builds the launch specification to asynchronously remove a retired translator conversation
/// (`agy conversations clean <conversation_id> --yes`).
///
/// Returns `None` if `conversation_id` is empty, starts with `-`, or contains characters outside
/// ASCII alphanumerics and `-`.
#[must_use]
pub fn cleanup_conversation_launch(
    translator_dir: &Path,
    conversation_id: &str,
) -> Option<LaunchSpec> {
    cleanup_conversation_launch_with(PathBuf::from("agy"), translator_dir, conversation_id)
}

/// Builds a retired-conversation cleanup specification with an explicit `agy` binary path.
#[must_use]
pub fn cleanup_conversation_launch_with(
    program: PathBuf,
    translator_dir: &Path,
    conversation_id: &str,
) -> Option<LaunchSpec> {
    let id = conversation_id.trim();
    if id.is_empty()
        || id.starts_with('-')
        || !id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
    {
        return None;
    }
    Some(LaunchSpec {
        agent: AgentKind::Agy,
        program,
        args: vec![
            "conversations".to_owned(),
            "clean".to_owned(),
            id.to_owned(),
            "--yes".to_owned(),
        ],
        working_dir: translator_dir.to_path_buf(),
        env: BTreeMap::from([(DISABLE_AUTO_UPDATE.to_owned(), "1".to_owned())]),
        secret_env: Vec::new(),
    })
}

/// Encodes one prompt as a single NDJSON line (terminated by `\n`) for
/// `agy --input-format stream-json`.
#[must_use]
pub fn encode_stream_json_prompt(prompt: &str) -> String {
    let mut line = json!({
        "event": "user",
        "message": { "content": prompt },
    })
    .to_string();
    line.push('\n');
    line
}

/// Parses one NDJSON line emitted by `agy --output-format stream-json`.
pub fn parse_stream_json_line(line: &str) -> Result<StreamJsonEvent, StreamJsonError> {
    let trimmed = line.trim();
    let invalid = || StreamJsonError::InvalidJson {
        snippet: trimmed.chars().take(200).collect(),
    };
    let value: Value = serde_json::from_str(trimmed).map_err(|_| invalid())?;
    if !value.is_object() {
        return Err(invalid());
    }

    match value["event"].as_str() {
        Some("init") => {
            let conversation_id = value["conversation_id"]
                .as_str()
                .filter(|s| !s.is_empty())
                .ok_or(StreamJsonError::MissingField {
                    event: "init",
                    field: "conversation_id",
                })?
                .to_owned();
            Ok(StreamJsonEvent::Init { conversation_id })
        }
        Some("step_update") => {
            let update = &value["step_update"];
            if update["step_type"].as_str() == Some("agent_response")
                && let Some(delta) = update["text_delta"].as_str().filter(|s| !s.is_empty())
            {
                let conversation_id = update["conversation_id"]
                    .as_str()
                    .filter(|s| !s.is_empty())
                    .map(str::to_owned);
                return Ok(StreamJsonEvent::TextDelta {
                    conversation_id,
                    delta: delta.to_owned(),
                });
            }
            Ok(StreamJsonEvent::Other)
        }
        Some("result") => {
            let result = &value["result"];
            if !result.is_object() {
                return Err(StreamJsonError::MissingField {
                    event: "result",
                    field: "result",
                });
            }
            let status = result["status"]
                .as_str()
                .filter(|s| !s.is_empty())
                .ok_or(StreamJsonError::MissingField {
                    event: "result",
                    field: "status",
                })?
                .to_owned();
            let conversation_id = result["conversation_id"]
                .as_str()
                .or_else(|| value["conversation_id"].as_str())
                .filter(|s| !s.is_empty())
                .map(str::to_owned);
            let response = result["response"].as_str().unwrap_or_default().to_owned();
            let error = result["error"]
                .as_str()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned);
            let usage_obj = &result["usage"];
            let usage = StreamJsonUsage {
                input_tokens: usage_obj["input_tokens"].as_u64().unwrap_or(0),
                output_tokens: usage_obj["output_tokens"].as_u64().unwrap_or(0),
                thinking_tokens: usage_obj["thinking_tokens"].as_u64().unwrap_or(0),
                cache_read_tokens: usage_obj["cache_read_tokens"].as_u64().unwrap_or(0),
                total_tokens: usage_obj["total_tokens"].as_u64().unwrap_or(0),
            };
            let num_turns = result["num_turns"].as_u64().unwrap_or(0);
            Ok(StreamJsonEvent::Result(StreamJsonResult {
                conversation_id,
                status,
                response,
                error,
                usage,
                num_turns,
            }))
        }
        _ => Ok(StreamJsonEvent::Other),
    }
}
