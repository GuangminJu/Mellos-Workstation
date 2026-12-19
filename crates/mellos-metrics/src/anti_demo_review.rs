use std::path::Path;
use std::process::Command;

use mellos_adapters::adapter::{AdapterError, HeadlessReviewRequest, LaunchSpec, resolve_adapter};
use mellos_adapters::generic::CustomAgentRegistry;
use mellos_adapters::session_launcher::materialize_runtime_files;
use mellos_core::data::node::AgentKind;
use mellos_core::data::paths::RelFilePath;
use mellos_core::data::text::NonEmptyText;
use mellos_store::metrics_repo::{AntiDemoCategory, AntiDemoFindingRecord, AntiDemoSeverity};
use serde::Deserialize;
use thiserror::Error;

/// Strict JSON Schema passed to headless read-only reviewers enforcing the exact 5-variant
/// `AntiDemoCategory` enum from `wire-protocol.md`.
pub const ANTI_DEMO_JSON_SCHEMA: &str = r#"{
  "type": "object",
  "additionalProperties": false,
  "required": ["findings"],
  "properties": {
    "findings": {
      "type": "array",
      "items": {
        "type": "object",
        "additionalProperties": false,
        "required": ["severity", "category", "rel_path", "summary"],
        "properties": {
          "severity": { "type": "string", "enum": ["info", "warning", "error"] },
          "category": {
            "type": "string",
            "enum": [
              "hardcode_branch",
              "demo_placeholder",
              "generality_erosion",
              "invariant_leak",
              "other"
            ]
          },
          "rel_path": { "type": "string" },
          "line": { "type": ["integer", "null"], "minimum": 1 },
          "summary": { "type": "string", "minLength": 1 }
        }
      }
    }
  }
}"#;

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum AntiDemoReviewError {
    #[error("adapter resolution failed: {0}")]
    Adapter(#[from] AdapterError),
    #[error("no read-only reviewer adapter is available")]
    NoReviewerAvailable,
    #[error("failed to parse anti-demo review JSON output: {detail}")]
    InvalidJson { detail: String },
    #[error("invalid finding severity '{raw}'")]
    InvalidSeverity { raw: String },
    #[error("invalid finding category '{raw}'")]
    InvalidCategory { raw: String },
    #[error("invalid finding rel_path '{raw}': {reason}")]
    InvalidRelPath { raw: String, reason: String },
    #[error("invalid finding summary: {reason}")]
    InvalidSummary { reason: String },
    #[error("reviewer process failed to spawn: {detail}")]
    SpawnFailed { detail: String },
    #[error("reviewer exited with non-zero code {code}: {stderr}")]
    ProcessFailed { code: i32, stderr: String },
}

/// Pure cross-vendor reviewer selector: prefers an explicitly configured reviewer (if different from
/// `author_agent`), otherwise picks the first available adapter from a distinct vendor, falling back
/// to the configured reviewer only if no distinct vendor is available.
#[must_use]
pub fn select_cross_vendor_reviewer(
    author_agent: &AgentKind,
    configured_reviewer: Option<&AgentKind>,
    available_agents: &[AgentKind],
) -> Option<AgentKind> {
    if let Some(pref) = configured_reviewer
        && pref != author_agent
        && available_agents.contains(pref)
    {
        return Some(pref.clone());
    }

    if let Some(distinct) = available_agents.iter().find(|cand| *cand != author_agent) {
        return Some(distinct.clone());
    }

    if let Some(pref) = configured_reviewer
        && available_agents.contains(pref)
    {
        return Some(pref.clone());
    }

    available_agents.first().cloned()
}

/// Compiles the read-only anti-demo review prompt focusing exclusively on the 4 semantic rot classes
/// that deterministic linters miss (hardcodes/magic numbers, demo placeholders, generality erosion, invariant leaks).
#[must_use]
pub fn build_anti_demo_prompt(
    standards_md: &str,
    charter_md: &str,
    diff_text: &str,
) -> NonEmptyText {
    let prompt = format!(
        "You are a STRICTLY READ-ONLY cross-vendor architecture reviewer for Mellos Workstation.\n\
         DO NOT edit any file or run mutating commands. Output ONLY valid JSON matching the schema.\n\
         Inspect the diff against STANDARDS.md and CHARTER.md for ONLY these 4 failure modes:\n\
         1. hardcode_branch: fake data, hardcoded IDs/magic numbers, or hardcoded bypass branches.\n\
         2. demo_placeholder: stubbed/dummy fallback logic written merely to pass a demo.\n\
         3. generality_erosion: repeated special-case patches eroding clean general abstraction.\n\
         4. invariant_leak: broken module invariants or leaking internal abstractions.\n\
         \n\
         === STANDARDS.md ===\n\
         {standards_md}\n\
         \n\
         === CHARTER.md ===\n\
         {charter_md}\n\
         \n\
         === DIFF TO REVIEW ===\n\
         {diff_text}\n"
    );
    NonEmptyText::parse(&prompt).expect("anti-demo review prompt is always non-empty")
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawReviewEnvelope {
    findings: Vec<RawFindingItem>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawFindingItem {
    severity: String,
    category: String,
    rel_path: String,
    line: Option<u32>,
    summary: String,
}

/// Boundary parser decoding raw headless reviewer output into strongly typed `AntiDemoFindingRecord`s
/// with exact 5-variant `AntiDemoCategory` validation.
///
/// Supports all three real CLI output formats:
/// 1. Direct JSON object `{"findings":[...]}` (including markdown-fenced JSON).
/// 2. `claude --print --output-format json` / `agy --print --output-format json` envelopes
///    carrying `"structured_output": {"findings":[...]}` or JSON embedded in `"result"`.
/// 3. `codex exec --json` multi-line JSONL event streams (`item.completed` / `agent_message` text or JSON).
pub fn parse_anti_demo_findings_json(
    raw_output: &str,
    reviewer_agent: &AgentKind,
) -> Result<Vec<AntiDemoFindingRecord>, AntiDemoReviewError> {
    let payload_value = extract_review_payload_value(raw_output)?;

    let parsed: RawReviewEnvelope =
        serde_json::from_value(payload_value).map_err(|err| AntiDemoReviewError::InvalidJson {
            detail: err.to_string(),
        })?;

    let mut out = Vec::with_capacity(parsed.findings.len());
    for item in parsed.findings {
        let severity = AntiDemoSeverity::parse(&item.severity).ok_or_else(|| {
            AntiDemoReviewError::InvalidSeverity {
                raw: item.severity.clone(),
            }
        })?;
        let category = AntiDemoCategory::parse(&item.category).ok_or_else(|| {
            AntiDemoReviewError::InvalidCategory {
                raw: item.category.clone(),
            }
        })?;
        let rel_path = RelFilePath::parse(&item.rel_path).map_err(|err| {
            AntiDemoReviewError::InvalidRelPath {
                raw: item.rel_path.clone(),
                reason: err.to_string(),
            }
        })?;
        let summary = NonEmptyText::parse(&item.summary).map_err(|err| {
            AntiDemoReviewError::InvalidSummary {
                reason: err.to_string(),
            }
        })?;

        out.push(AntiDemoFindingRecord {
            severity,
            category,
            rel_path,
            line: item.line,
            summary,
            reviewer_agent: reviewer_agent.clone(),
        });
    }

    Ok(out)
}

fn unwrap_cli_envelope(value: &serde_json::Value) -> Option<serde_json::Value> {
    let obj = value.as_object()?;
    if obj.contains_key("findings") {
        return Some(value.clone());
    }
    if let Some(structured) = obj.get("structured_output")
        && structured.is_object()
    {
        return Some(structured.clone());
    }
    if let Some(result_val) = obj.get("result") {
        if result_val.is_object() {
            return Some(result_val.clone());
        }
        if let Some(text) = result_val.as_str()
            && let Some(inner) = parse_embedded_json_object(text)
        {
            return Some(inner);
        }
    }
    // Codex JSONL `item.completed` shape: `{"type":"item.completed","item":{"type":"agent_message","text":"{\"findings\":[...]}"}}`
    if let Some(item_obj) = obj.get("item").and_then(serde_json::Value::as_object) {
        if let Some(text) = item_obj.get("text").and_then(serde_json::Value::as_str)
            && let Some(inner) = parse_embedded_json_object(text)
        {
            return Some(inner);
        }
        if let Some(content) = item_obj
            .get("content")
            .and_then(serde_json::Value::as_array)
        {
            for part in content.iter().rev() {
                if let Some(text) = part.get("text").and_then(serde_json::Value::as_str)
                    && let Some(inner) = parse_embedded_json_object(text)
                {
                    return Some(inner);
                }
            }
        }
    }
    // Direct `text` field on a message event
    if let Some(text) = obj.get("text").and_then(serde_json::Value::as_str)
        && let Some(inner) = parse_embedded_json_object(text)
    {
        return Some(inner);
    }
    None
}

fn parse_embedded_json_object(raw: &str) -> Option<serde_json::Value> {
    let trimmed = raw.trim();
    if let Ok(val) = serde_json::from_str::<serde_json::Value>(trimmed)
        && val.is_object()
    {
        return Some(val);
    }
    let start = trimmed.find('{')?;
    let end = trimmed.rfind('}')?;
    if start <= end {
        let candidate = &trimmed[start..=end];
        if let Ok(val) = serde_json::from_str::<serde_json::Value>(candidate)
            && val.is_object()
        {
            return Some(val);
        }
    }
    None
}

fn extract_review_payload_value(raw: &str) -> Result<serde_json::Value, AntiDemoReviewError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(AntiDemoReviewError::InvalidJson {
            detail: "reviewer stdout was empty".to_owned(),
        });
    }

    // 1. Try whole-document JSON (covers direct `{"findings":...}` and single-object Claude/Agy envelopes).
    if let Ok(doc) = serde_json::from_str::<serde_json::Value>(trimmed) {
        if let Some(unwrapped) = unwrap_cli_envelope(&doc) {
            return Ok(unwrapped);
        }
        return Ok(doc);
    }

    // 2. Try line-by-line JSONL (covers `codex exec --json` and `stream-json` event streams; prefer the last matching payload).
    let mut last_candidate: Option<serde_json::Value> = None;
    for line in trimmed.lines() {
        let l = line.trim();
        if !l.starts_with('{') {
            continue;
        }
        if let Ok(event) = serde_json::from_str::<serde_json::Value>(l)
            && let Some(unwrapped) = unwrap_cli_envelope(&event)
        {
            last_candidate = Some(unwrapped);
        }
    }
    if let Some(found) = last_candidate {
        return Ok(found);
    }

    // 3. Fallback: embedded JSON object inside markdown fences / prose.
    if let Some(embedded) = parse_embedded_json_object(trimmed) {
        return Ok(unwrap_cli_envelope(&embedded).unwrap_or(embedded));
    }

    Err(AntiDemoReviewError::InvalidJson {
        detail: "no valid findings JSON object found in reviewer output".to_owned(),
    })
}

/// Plans the strictly read-only headless `LaunchSpec` for a chosen cross-vendor reviewer adapter.
pub fn plan_headless_anti_demo_review(
    reviewer_agent: &AgentKind,
    custom_registry: &CustomAgentRegistry,
    working_dir: &Path,
    runtime_dir: &Path,
    standards_md: &str,
    charter_md: &str,
    diff_text: &str,
) -> Result<LaunchSpec, AntiDemoReviewError> {
    let adapter = resolve_adapter(reviewer_agent, custom_registry)?;
    let req = HeadlessReviewRequest {
        working_dir: working_dir.to_path_buf(),
        runtime_dir: runtime_dir.to_path_buf(),
        prompt: build_anti_demo_prompt(standards_md, charter_md, diff_text),
        json_schema: NonEmptyText::parse(ANTI_DEMO_JSON_SCHEMA)
            .expect("schema constant is non-empty"),
        model_override: None,
    };
    Ok(adapter.build_headless_review(&req)?)
}

/// Executes a pre-planned read-only headless review spec, materializing ephemeral schema files
/// and decoding stdout through `parse_anti_demo_findings_json`.
pub fn execute_headless_anti_demo_review(
    runtime_dir: &Path,
    spec: &LaunchSpec,
) -> Result<Vec<AntiDemoFindingRecord>, AntiDemoReviewError> {
    let _ = materialize_runtime_files(runtime_dir, spec)?;

    let mut cmd = Command::new(&spec.program);
    cmd.args(&spec.args).current_dir(&spec.working_dir);
    for (k, v) in &spec.env {
        cmd.env(k, v);
    }

    let output = cmd
        .output()
        .map_err(|err| AntiDemoReviewError::SpawnFailed {
            detail: err.to_string(),
        })?;

    if !output.status.success() {
        return Err(AntiDemoReviewError::ProcessFailed {
            code: output.status.code().unwrap_or(-1),
            stderr: String::from_utf8_lossy(&output.stderr).trim().to_owned(),
        });
    }

    let stdout = String::from_utf8_lossy(&output.stdout);
    parse_anti_demo_findings_json(&stdout, &spec.agent)
}
