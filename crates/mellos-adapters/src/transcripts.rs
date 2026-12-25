//! Structured session transcript path helpers and pure JSONL final-reply extractors for
//! `agy`, `claude`, and `codex`.
//!
//! All extractors operate purely on JSONL text slices and ignore malformed or truncated trailing
//! lines so callers can safely read live session files incrementally.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use serde::Serialize;
use serde_json::Value;

use crate::claude::claude_project_folder;

/// One clean, final assistant reply extracted from an agent's structured session log.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct StructuredReply {
    /// Stable identifier suitable for deduplication across incremental reads.
    pub id: String,
    /// RFC 3339 timestamp when present in the source log, or empty string otherwise.
    pub created_at: String,
    /// Clean final assistant text with thinking, tool calls, and system injections excluded.
    pub text: String,
}

/// Locates `agy`'s untruncated transcript file for `conversation_id`:
/// `<home>/.gemini/antigravity-cli/brain/<conversation_id>/.system_generated/logs/transcript_full.jsonl`.
#[must_use]
pub fn agy_transcript_full_path(home: &Path, conversation_id: &str) -> PathBuf {
    home.join(".gemini")
        .join("antigravity-cli")
        .join("brain")
        .join(conversation_id)
        .join(".system_generated")
        .join("logs")
        .join("transcript_full.jsonl")
}

/// Upgrades a compact `transcript.jsonl` path hint (such as from `agy` `title` or hook payloads)
/// to its untruncated sibling `transcript_full.jsonl`; returns other paths unchanged.
#[must_use]
pub fn upgrade_agy_transcript_path(path: &Path) -> PathBuf {
    if path
        .file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| name.eq_ignore_ascii_case("transcript.jsonl"))
    {
        path.with_file_name("transcript_full.jsonl")
    } else {
        path.to_path_buf()
    }
}

/// Extracts clean final assistant replies from `agy` JSONL (`transcript_full.jsonl`).
///
/// Selects `type == "PLANNER_RESPONSE"` entries with `status == "DONE"`, non-empty `content`,
/// and no `tool_calls` (stripping `thinking`, `tool_calls`, `GENERIC`, `USER_INPUT`, and
/// `SYSTEM_MESSAGE` entries).
#[must_use]
pub fn extract_agy_replies(jsonl: &str) -> Vec<StructuredReply> {
    let mut replies = Vec::new();
    for (line_idx, raw_line) in jsonl.lines().enumerate() {
        let trimmed = raw_line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let Ok(entry) = serde_json::from_str::<Value>(trimmed) else {
            continue;
        };
        if entry["type"].as_str() != Some("PLANNER_RESPONSE")
            || entry["status"].as_str() != Some("DONE")
        {
            continue;
        }
        let has_tool_calls = entry
            .get("tool_calls")
            .and_then(Value::as_array)
            .is_some_and(|calls| !calls.is_empty());
        if has_tool_calls {
            continue;
        }
        let Some(text) = entry["content"]
            .as_str()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        else {
            continue;
        };
        let id = entry["step_index"]
            .as_u64()
            .map(|step| format!("agy-step-{step}"))
            .or_else(|| {
                entry["response_id"]
                    .as_str()
                    .filter(|s| !s.is_empty())
                    .map(str::to_owned)
            })
            .unwrap_or_else(|| format!("agy-line-{line_idx}"));
        let created_at = entry["created_at"].as_str().unwrap_or_default().to_owned();
        replies.push(StructuredReply {
            id,
            created_at,
            text: text.to_owned(),
        });
    }
    replies
}

/// Locates Claude Code's session JSONL file for `(working_dir, session_id)`:
/// `<home>/.claude/projects/<claude_project_folder(working_dir)>/<session_id>.jsonl`.
#[must_use]
pub fn claude_transcript_path(home: &Path, working_dir: &Path, session_id: &str) -> PathBuf {
    home.join(".claude")
        .join("projects")
        .join(claude_project_folder(working_dir))
        .join(format!("{session_id}.jsonl"))
}

struct ClaudeMessageGroup {
    id: String,
    created_at: String,
    stop_reason: Option<String>,
    text_blocks: Vec<String>,
}

/// Extracts clean final assistant replies from a Claude Code session JSONL file.
///
/// Claude writes multiple consecutive JSONL lines for the same `message.id` (splitting
/// `thinking`, `text`, and `tool_use` blocks). Entries are filtered to `type == "assistant"`
/// and `isSidechain != true`, aggregated by `message.id` in order of first appearance, and
/// emitted only when the aggregated `stop_reason` is `"end_turn"` with non-empty `"text"`
/// blocks (`thinking` and `tool_use` blocks are discarded).
#[must_use]
pub fn extract_claude_replies(jsonl: &str) -> Vec<StructuredReply> {
    let mut groups: Vec<ClaudeMessageGroup> = Vec::new();
    let mut index_by_id: BTreeMap<String, usize> = BTreeMap::new();

    for (line_idx, raw_line) in jsonl.lines().enumerate() {
        let trimmed = raw_line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let Ok(entry) = serde_json::from_str::<Value>(trimmed) else {
            continue;
        };
        if entry["type"].as_str() != Some("assistant")
            || entry["isSidechain"].as_bool() == Some(true)
        {
            continue;
        }
        let msg = &entry["message"];
        if !msg.is_object() {
            continue;
        }
        let group_id = msg["id"]
            .as_str()
            .filter(|s| !s.is_empty())
            .or_else(|| entry["uuid"].as_str().filter(|s| !s.is_empty()))
            .map_or_else(|| format!("claude-line-{line_idx}"), str::to_owned);

        let group_idx = if let Some(&idx) = index_by_id.get(&group_id) {
            idx
        } else {
            let idx = groups.len();
            index_by_id.insert(group_id.clone(), idx);
            groups.push(ClaudeMessageGroup {
                id: group_id,
                created_at: String::new(),
                stop_reason: None,
                text_blocks: Vec::new(),
            });
            idx
        };

        let group = &mut groups[group_idx];
        if let Some(ts) = entry["timestamp"]
            .as_str()
            .or_else(|| entry["created_at"].as_str())
            .filter(|s| !s.is_empty())
        {
            ts.clone_into(&mut group.created_at);
        }
        if let Some(reason) = msg["stop_reason"].as_str().filter(|s| !s.is_empty()) {
            group.stop_reason = Some(reason.to_owned());
        }
        match &msg["content"] {
            Value::String(text) => {
                let text = text.trim();
                if !text.is_empty() {
                    group.text_blocks.push(text.to_owned());
                }
            }
            Value::Array(blocks) => {
                for block in blocks {
                    if block["type"].as_str() == Some("text")
                        && let Some(text) = block["text"]
                            .as_str()
                            .map(str::trim)
                            .filter(|s| !s.is_empty())
                    {
                        group.text_blocks.push(text.to_owned());
                    }
                }
            }
            _ => {}
        }
    }

    groups
        .into_iter()
        .filter(|group| group.stop_reason.as_deref() == Some("end_turn"))
        .filter_map(|group| {
            let text = group.text_blocks.join("\n");
            let text = text.trim();
            (!text.is_empty()).then(|| StructuredReply {
                id: group.id,
                created_at: group.created_at,
                text: text.to_owned(),
            })
        })
        .collect()
}

/// Finds the newest Codex rollout file (`rollout-*-<thread_id>.jsonl`) under
/// `<home>/.codex/sessions/` for cold-start history fallback.
#[must_use]
pub fn find_codex_rollout_path(home: &Path, thread_id: &str) -> Option<PathBuf> {
    let thread_id = thread_id.trim();
    if thread_id.is_empty() {
        return None;
    }
    let sessions_root = home.join(".codex").join("sessions");
    let suffix = format!("-{thread_id}.jsonl");
    let mut candidates: Vec<(SystemTime, PathBuf)> = Vec::new();
    collect_codex_rollouts(&sessions_root, &suffix, &mut candidates);
    candidates.sort_by(|(time_a, path_a), (time_b, path_b)| {
        time_a.cmp(time_b).then_with(|| path_a.cmp(path_b))
    });
    candidates.pop().map(|(_, path)| path)
}

fn collect_codex_rollouts(dir: &Path, suffix: &str, out: &mut Vec<(SystemTime, PathBuf)>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let Ok(file_type) = entry.file_type() else {
            continue;
        };
        if file_type.is_dir() {
            collect_codex_rollouts(&path, suffix, out);
        } else if file_type.is_file()
            && let Some(name) = path.file_name().and_then(|n| n.to_str())
            && name.starts_with("rollout-")
            && name.ends_with(suffix)
        {
            let modified = entry
                .metadata()
                .and_then(|meta| meta.modified())
                .unwrap_or(SystemTime::UNIX_EPOCH);
            out.push((modified, path));
        }
    }
}

/// Extracts clean final assistant replies from a Codex rollout JSONL file.
///
/// Captures `response_item` assistant messages with `phase == "final_answer"` and `event_msg`
/// `task_complete.last_agent_message`, deduplicating when both appear for the same turn and
/// ignoring intermediate `commentary`, `reasoning`, and tool items.
#[must_use]
pub fn extract_codex_replies(jsonl: &str) -> Vec<StructuredReply> {
    let mut replies: Vec<StructuredReply> = Vec::new();
    let mut turn_ordinal: usize = 0;
    let mut current_turn_id: Option<String> = None;
    let mut current_turn_reply_idx: Option<usize> = None;

    for raw_line in jsonl.lines() {
        let trimmed = raw_line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let Ok(entry) = serde_json::from_str::<Value>(trimmed) else {
            continue;
        };
        let timestamp = entry["timestamp"].as_str().unwrap_or_default().to_owned();
        let payload = &entry["payload"];

        match entry["type"].as_str() {
            Some("event_msg") => match payload["type"].as_str() {
                Some("task_started") => {
                    turn_ordinal += 1;
                    current_turn_id = payload["turn_id"]
                        .as_str()
                        .filter(|s| !s.is_empty())
                        .map(str::to_owned);
                    current_turn_reply_idx = None;
                }
                Some("task_complete") => {
                    if let Some(turn_id) = payload["turn_id"].as_str().filter(|s| !s.is_empty()) {
                        current_turn_id = Some(turn_id.to_owned());
                    }
                    if let Some(text) = payload["last_agent_message"]
                        .as_str()
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                    {
                        if let Some(idx) = current_turn_reply_idx {
                            if replies[idx].text != text {
                                text.clone_into(&mut replies[idx].text);
                            }
                            if replies[idx].created_at.is_empty() && !timestamp.is_empty() {
                                replies[idx].created_at = timestamp;
                            }
                        } else {
                            let id = codex_turn_reply_id(current_turn_id.as_deref(), turn_ordinal);
                            replies.push(StructuredReply {
                                id,
                                created_at: timestamp,
                                text: text.to_owned(),
                            });
                        }
                    }
                    current_turn_reply_idx = None;
                }
                _ => {}
            },
            Some("response_item") => {
                if payload["type"].as_str() != Some("message")
                    || payload["role"].as_str() != Some("assistant")
                    || payload["phase"].as_str() != Some("final_answer")
                {
                    continue;
                }
                let text = extract_codex_output_text(&payload["content"]);
                if text.is_empty() {
                    continue;
                }
                if let Some(idx) = current_turn_reply_idx {
                    if replies[idx].text != text {
                        replies[idx].text = text;
                    }
                    if !timestamp.is_empty() {
                        replies[idx].created_at = timestamp;
                    }
                } else {
                    let id = payload["id"]
                        .as_str()
                        .filter(|s| !s.is_empty())
                        .map_or_else(
                            || codex_turn_reply_id(current_turn_id.as_deref(), turn_ordinal),
                            str::to_owned,
                        );
                    replies.push(StructuredReply {
                        id,
                        created_at: timestamp,
                        text,
                    });
                    current_turn_reply_idx = Some(replies.len() - 1);
                }
            }
            _ => {}
        }
    }

    replies
}

fn codex_turn_reply_id(turn_id: Option<&str>, turn_ordinal: usize) -> String {
    match turn_id {
        Some(id) => format!("codex-turn-{id}"),
        None => format!("codex-turn-{turn_ordinal}"),
    }
}

fn extract_codex_output_text(content: &Value) -> String {
    let Some(parts) = content.as_array() else {
        return String::new();
    };
    let blocks: Vec<&str> = parts
        .iter()
        .filter(|part| matches!(part["type"].as_str(), Some("output_text" | "text")))
        .filter_map(|part| part["text"].as_str().map(str::trim))
        .filter(|s| !s.is_empty())
        .collect();
    blocks.join("\n")
}
