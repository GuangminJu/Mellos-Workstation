//! Structured final-reply tracking for `agy`, `claude`, and `codex`, plus `POST /translate`
//! and `GET /nodes/{node}/replies` orchestration with background reply translation.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::SystemTime;

use mellos_adapters::transcripts::{
    ConversationEntry, ConversationRole, StructuredReply, agy_transcript_full_path,
    claude_transcript_path, extract_agy_conversation, extract_agy_replies,
    extract_claude_conversation, extract_claude_replies, extract_codex_conversation,
    extract_codex_replies, find_codex_rollout_path, upgrade_agy_transcript_path,
};
use mellos_core::data::language::TranslationDirection;
use mellos_core::data::node::{AgentKind, NodeId};
use mellos_core::data::workspace::WorkspaceId;
use mellos_core::rules::translation::source_hash;
use mellos_core::rules::unit_files::{AGY_CONVERSATION_FILE_NAME, CODEX_THREAD_FILE_NAME};
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::api_error::{ApiError, ApiErrorCode};
use crate::events::{ServerEvent, TranslationScope, TranslationUpdateStatus};
use crate::id_gen::now_rfc3339_utc;
use crate::orchestrator::{Orchestrator, node_not_found};
use crate::translation_service::{TranslatedItem, TranslationPriority};
use crate::workspace_docs::MAX_WS_TRANSLATION_BYTES;
use crate::workspace_loader::{node_abs_dir, node_mellos_dir};

pub const DEFAULT_REPLIES_LIMIT: usize = 20;
pub const MAX_REPLIES_LIMIT: usize = 100;
const MAX_LIVE_REPLIES: usize = 200;

/// Translation lifecycle state of a reply or document returned by HTTP endpoints.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum TranslationStatus {
    None,
    Pending,
    Ready,
    Failed,
}

/// One structured assistant reply as returned by `GET /nodes/{node}/replies` and `NodeReplyUpdated`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ReplyDto {
    pub id: String,
    pub created_at: String,
    pub original_text: String,
    pub translated_text: Option<String>,
    pub translation_status: TranslationStatus,
    pub translation_error: Option<String>,
}

/// Response body of `GET /api/v1/workspaces/{id}/nodes/{node}/replies`.
#[derive(Debug, Clone, Serialize)]
pub struct NodeRepliesResponse {
    pub node_id: NodeId,
    pub supported: bool,
    pub replies: Vec<ReplyDto>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TranslateDirectionWire {
    ToEnglish,
    ToBoss,
}

#[derive(Debug, Clone, Deserialize)]
pub struct TranslateTextsRequest {
    pub direction: TranslateDirectionWire,
    pub texts: Vec<String>,
    #[serde(default)]
    pub priority: TranslationPriority,
}

#[derive(Debug, Clone, Serialize)]
pub struct TranslateTextsResponse {
    pub items: Vec<TranslatedItem>,
}

pub(crate) struct NodeReplySource {
    pub(crate) agent: AgentKind,
    pub(crate) working_dir: PathBuf,
    pub(crate) mellos_dir: PathBuf,
    pub(crate) transcript_path: Option<PathBuf>,
    pub(crate) claude_session_id: Option<String>,
    pub(crate) live_replies: Vec<StructuredReply>,
}

impl Orchestrator {
    /// Records runtime transcript path or Claude session id hints from hooks / `agy title`.
    pub(crate) fn record_agent_transcript_hint(
        &self,
        workspace_id: &WorkspaceId,
        node_id: &NodeId,
        claude_session_id: Option<&str>,
        transcript_path: Option<&str>,
    ) {
        let _ = self.with_workspace_mut(workspace_id, |ws| {
            let Some(agent) = ws.config.topology.get(node_id).map(|n| n.agent().clone()) else {
                return Ok(());
            };
            let Some(live) = ws.nodes_runtime.get_mut(node_id) else {
                return Ok(());
            };
            if let Some(sid) = claude_session_id.map(str::trim).filter(|s| !s.is_empty()) {
                live.claude_session_id = Some(sid.to_owned());
            }
            if let Some(raw_path) = transcript_path.map(str::trim).filter(|s| !s.is_empty()) {
                let path = PathBuf::from(raw_path);
                live.transcript_path = Some(if agent == AgentKind::Agy {
                    upgrade_agy_transcript_path(&path)
                } else {
                    path
                });
            }
            Ok(())
        });
    }

    /// Records a newly arrived structured reply for `(workspace_id, node_id)`, emits
    /// `NodeReplyUpdated`, and schedules background translation when the unit is observed or root.
    pub(crate) fn record_live_reply(
        self: &Arc<Self>,
        workspace_id: &WorkspaceId,
        node_id: &NodeId,
        mut reply: StructuredReply,
    ) {
        let cleaned = reply.text.trim().to_owned();
        if cleaned.is_empty() {
            return;
        }
        reply.text = cleaned;
        if reply.created_at.is_empty() {
            reply.created_at = now_rfc3339_utc();
        }

        let recorded = self.with_workspace_mut(workspace_id, |ws| {
            let boss_facing =
                ws.config.topology.root_id() == node_id || ws.config.topology.is_auditor(node_id);
            let Some(live) = ws.nodes_runtime.get_mut(node_id) else {
                return Ok(None);
            };
            if let Some(existing) = live.replies.iter_mut().find(|r| r.id == reply.id) {
                if existing.text == reply.text {
                    return Ok(None);
                }
                existing.text.clone_from(&reply.text);
                if existing.created_at.is_empty() {
                    existing.created_at.clone_from(&reply.created_at);
                }
            } else {
                live.replies.push(reply.clone());
                if live.replies.len() > MAX_LIVE_REPLIES {
                    let excess = live.replies.len() - MAX_LIVE_REPLIES;
                    live.replies.drain(..excess);
                }
            }
            Ok(Some(live.replies_observed || boss_facing))
        });

        let Ok(Some(should_observe)) = recorded else {
            return;
        };

        let direction = if should_observe {
            self.boss_language().and_then(TranslationDirection::to_boss)
        } else {
            None
        };
        let (dto, needs_bg) = self.build_reply_dto(&reply, direction);
        let _ = self.events.publish(
            workspace_id.clone(),
            ServerEvent::NodeReplyUpdated {
                node_id: node_id.clone(),
                reply: dto,
            },
        );
        if needs_bg && let Some(dir) = direction {
            self.spawn_reply_translation(workspace_id.clone(), node_id.clone(), reply, dir);
        }
    }

    /// Records a Claude `Stop` hook `last_assistant_message` immediately, adopting the disk
    /// message id if the JSONL file already flushed this turn.
    pub(crate) fn record_claude_assistant_message(
        self: &Arc<Self>,
        workspace_id: &WorkspaceId,
        node_id: &NodeId,
        raw_text: &str,
    ) {
        let text = raw_text.trim();
        if text.is_empty() {
            return;
        }
        let disk_match = self
            .snapshot_reply_source(workspace_id, node_id)
            .ok()
            .and_then(|src| self.load_disk_replies(&src).into_iter().next_back())
            .filter(|last| last.text == text);

        let reply = disk_match.unwrap_or_else(|| {
            let hash = source_hash(text);
            StructuredReply {
                id: format!("claude-msg-{}", &hash[..16]),
                created_at: now_rfc3339_utc(),
                text: text.to_owned(),
            }
        });
        self.record_live_reply(workspace_id, node_id, reply);
    }

    /// Refreshes `agy` final replies from `transcript_full.jsonl` when `agy_hook stop` fires.
    pub(crate) fn refresh_agy_replies_after_stop(
        self: &Arc<Self>,
        workspace_id: &WorkspaceId,
        node_id: &NodeId,
    ) {
        let Ok(source) = self.snapshot_reply_source(workspace_id, node_id) else {
            return;
        };
        if source.agent != AgentKind::Agy {
            return;
        }
        let disk_replies = self.load_disk_replies(&source);
        if disk_replies.is_empty() {
            return;
        }

        if source.live_replies.is_empty() {
            // Seed earlier history quietly and emit NodeReplyUpdated only for the latest turn.
            let split_at = disk_replies.len().saturating_sub(1);
            if split_at > 0 {
                let _ = self.with_workspace_mut(workspace_id, |ws| {
                    if let Some(live) = ws.nodes_runtime.get_mut(node_id) {
                        live.replies = disk_replies[..split_at].to_vec();
                    }
                    Ok(())
                });
            }
            if let Some(latest) = disk_replies.into_iter().last() {
                self.record_live_reply(workspace_id, node_id, latest);
            }
            return;
        }

        let known_ids: std::collections::BTreeSet<&str> =
            source.live_replies.iter().map(|r| r.id.as_str()).collect();
        for reply in disk_replies {
            if !known_ids.contains(reply.id.as_str()) {
                self.record_live_reply(workspace_id, node_id, reply);
            }
        }
    }

    /// Serves `GET /api/v1/workspaces/{id}/nodes/{node}/replies?limit={n}&translate={bool}`.
    pub fn get_node_replies(
        self: &Arc<Self>,
        workspace_id: &WorkspaceId,
        node_id: &NodeId,
        limit: usize,
        translate: bool,
    ) -> Result<NodeRepliesResponse, ApiError> {
        let clamped_limit = limit.min(MAX_REPLIES_LIMIT);
        let source = self.with_workspace_mut(workspace_id, |ws| {
            let node = ws
                .config
                .topology
                .get(node_id)
                .ok_or_else(|| node_not_found(node_id))?;
            let agent = node.agent().clone();
            if let Some(live) = ws.nodes_runtime.get_mut(node_id)
                && translate
            {
                live.replies_observed = true;
            }
            let live = ws.nodes_runtime.get(node_id);
            Ok(NodeReplySource {
                agent,
                working_dir: node_abs_dir(&ws.repo_root, node.dir()),
                mellos_dir: node_mellos_dir(&ws.repo_root, node.dir()),
                transcript_path: live.and_then(|l| l.transcript_path.clone()),
                claude_session_id: live.and_then(|l| l.claude_session_id.clone()),
                live_replies: live.map_or_else(Vec::new, |l| l.replies.clone()),
            })
        })?;

        if matches!(source.agent, AgentKind::Custom(_)) {
            return Ok(NodeRepliesResponse {
                node_id: node_id.clone(),
                supported: false,
                replies: Vec::new(),
            });
        }

        let disk_replies = self.load_disk_replies(&source);
        let merged = merge_replies(disk_replies, source.live_replies);
        let start = merged.len().saturating_sub(clamped_limit);
        let tail = &merged[start..];

        let direction = if translate {
            self.boss_language().and_then(TranslationDirection::to_boss)
        } else {
            None
        };

        let mut dtos = Vec::with_capacity(tail.len());
        for reply in tail {
            let (dto, needs_bg) = self.build_reply_dto(reply, direction);
            if needs_bg && let Some(dir) = direction {
                self.spawn_reply_translation(
                    workspace_id.clone(),
                    node_id.clone(),
                    reply.clone(),
                    dir,
                );
            }
            dtos.push(dto);
        }

        Ok(NodeRepliesResponse {
            node_id: node_id.clone(),
            supported: true,
            replies: dtos,
        })
    }

    /// Serves `POST /api/v1/workspaces/{id}/translate`.
    pub async fn translate_texts(
        self: &Arc<Self>,
        workspace_id: &WorkspaceId,
        req: &TranslateTextsRequest,
    ) -> Result<TranslateTextsResponse, ApiError> {
        self.with_workspace(workspace_id, |_| Ok(()))?;
        let boss_lang = self.boss_language();
        let direction = match req.direction {
            TranslateDirectionWire::ToEnglish => {
                boss_lang.and_then(TranslationDirection::to_english_from)
            }
            TranslateDirectionWire::ToBoss => boss_lang.and_then(TranslationDirection::to_boss),
        };

        let Some(direction) = direction else {
            let items = req
                .texts
                .iter()
                .map(|text| TranslatedItem {
                    source_hash: source_hash(text),
                    translated_text: text.clone(),
                    cached: true,
                })
                .collect();
            return Ok(TranslateTextsResponse { items });
        };

        let mut items = Vec::with_capacity(req.texts.len());
        for text in &req.texts {
            let translated = self
                .translator
                .translate_text(text, direction, req.priority, false)
                .await
                .map_err(|err| {
                    ApiError::unprocessable(ApiErrorCode::AgentUnavailable, err, json!({}))
                })?;
            items.push(translated);
        }
        Ok(TranslateTextsResponse { items })
    }

    pub(crate) fn snapshot_reply_source(
        &self,
        workspace_id: &WorkspaceId,
        node_id: &NodeId,
    ) -> Result<NodeReplySource, ApiError> {
        self.with_workspace(workspace_id, |ws| {
            let node = ws
                .config
                .topology
                .get(node_id)
                .ok_or_else(|| node_not_found(node_id))?;
            let live = ws.nodes_runtime.get(node_id);
            Ok(NodeReplySource {
                agent: node.agent().clone(),
                working_dir: node_abs_dir(&ws.repo_root, node.dir()),
                mellos_dir: node_mellos_dir(&ws.repo_root, node.dir()),
                transcript_path: live.and_then(|l| l.transcript_path.clone()),
                claude_session_id: live.and_then(|l| l.claude_session_id.clone()),
                live_replies: live.map_or_else(Vec::new, |l| l.replies.clone()),
            })
        })
    }

    fn build_reply_dto(
        &self,
        reply: &StructuredReply,
        direction: Option<TranslationDirection>,
    ) -> (ReplyDto, bool) {
        let Some(dir) = direction else {
            return (
                ReplyDto {
                    id: reply.id.clone(),
                    created_at: reply.created_at.clone(),
                    original_text: reply.text.clone(),
                    translated_text: None,
                    translation_status: TranslationStatus::None,
                    translation_error: None,
                },
                false,
            );
        };
        if let Some(hit) = self.translator.lookup_cached(&reply.text, dir) {
            (
                ReplyDto {
                    id: reply.id.clone(),
                    created_at: reply.created_at.clone(),
                    original_text: reply.text.clone(),
                    translated_text: Some(hit),
                    translation_status: TranslationStatus::Ready,
                    translation_error: None,
                },
                false,
            )
        } else {
            (
                ReplyDto {
                    id: reply.id.clone(),
                    created_at: reply.created_at.clone(),
                    original_text: reply.text.clone(),
                    translated_text: None,
                    translation_status: TranslationStatus::Pending,
                    translation_error: None,
                },
                true,
            )
        }
    }

    fn spawn_reply_translation(
        self: &Arc<Self>,
        workspace_id: WorkspaceId,
        node_id: NodeId,
        reply: StructuredReply,
        direction: TranslationDirection,
    ) {
        let orch = Arc::clone(self);
        tokio::spawn(async move {
            let hash = source_hash(&reply.text);
            let outcome = orch
                .translator
                .translate_text(
                    &reply.text,
                    direction,
                    TranslationPriority::Background,
                    false,
                )
                .await;
            let event = match outcome {
                Ok(item) => {
                    let inline_text = (item.translated_text.len() <= MAX_WS_TRANSLATION_BYTES)
                        .then_some(item.translated_text);
                    ServerEvent::TranslationUpdated {
                        scope: TranslationScope::Reply,
                        node_id: Some(node_id),
                        target_id: reply.id,
                        source_hash: item.source_hash,
                        status: TranslationUpdateStatus::Ready,
                        translated_text: inline_text,
                        blocks_ready: None,
                        blocks_total: None,
                        error: None,
                    }
                }
                Err(err) => ServerEvent::TranslationUpdated {
                    scope: TranslationScope::Reply,
                    node_id: Some(node_id),
                    target_id: reply.id,
                    source_hash: hash,
                    status: TranslationUpdateStatus::Failed,
                    translated_text: None,
                    blocks_ready: None,
                    blocks_total: None,
                    error: Some(err),
                },
            };
            let _ = orch.events.publish(workspace_id, event);
        });
    }

    fn load_disk_replies(&self, source: &NodeReplySource) -> Vec<StructuredReply> {
        let home = self.user_home_dir();
        match source.agent {
            AgentKind::Agy => read_agy_raw_transcript(source, home.as_deref())
                .map(|raw| extract_agy_replies(&raw))
                .unwrap_or_default(),
            AgentKind::Claude => read_claude_raw_transcript(source, home.as_deref())
                .map(|raw| extract_claude_replies(&raw))
                .unwrap_or_default(),
            AgentKind::Codex => read_codex_raw_transcript(source, home.as_deref())
                .map(|raw| extract_codex_replies(&raw))
                .unwrap_or_default(),
            AgentKind::Custom(_) => Vec::new(),
        }
    }

    pub(crate) fn load_disk_conversation(
        &self,
        source: &NodeReplySource,
    ) -> Vec<ConversationEntry> {
        let home = self.user_home_dir();
        match source.agent {
            AgentKind::Agy => read_agy_raw_transcript(source, home.as_deref())
                .map(|raw| extract_agy_conversation(&raw))
                .unwrap_or_default(),
            AgentKind::Claude => read_claude_raw_transcript(source, home.as_deref())
                .map(|raw| extract_claude_conversation(&raw))
                .unwrap_or_default(),
            AgentKind::Codex => read_codex_raw_transcript(source, home.as_deref())
                .map(|raw| extract_codex_conversation(&raw))
                .unwrap_or_default(),
            AgentKind::Custom(_) => Vec::new(),
        }
    }
}

fn read_agy_raw_transcript(source: &NodeReplySource, home: Option<&Path>) -> Option<String> {
    let mut candidates = Vec::new();
    if let Some(hint) = &source.transcript_path {
        let upgraded = upgrade_agy_transcript_path(hint);
        candidates.push(upgraded.clone());
        if upgraded != *hint {
            candidates.push(hint.clone());
        } else if let Some(compact) = sibling_if_full(&upgraded) {
            candidates.push(compact);
        }
    }
    if let Some(home) = home
        && let Ok(conv_id) = fs::read_to_string(source.mellos_dir.join(AGY_CONVERSATION_FILE_NAME))
    {
        let conv_id = conv_id.trim();
        if !conv_id.is_empty() {
            let full = agy_transcript_full_path(home, conv_id);
            candidates.push(full.clone());
            if let Some(compact) = sibling_if_full(&full) {
                candidates.push(compact);
            }
        }
    }
    candidates
        .into_iter()
        .find_map(|path| fs::read_to_string(path).ok())
}

fn sibling_if_full(path: &Path) -> Option<PathBuf> {
    path.file_name()
        .and_then(|n| n.to_str())
        .filter(|n| n.eq_ignore_ascii_case("transcript_full.jsonl"))
        .map(|_| path.with_file_name("transcript.jsonl"))
}

fn read_claude_raw_transcript(source: &NodeReplySource, home: Option<&Path>) -> Option<String> {
    if let Some(path) = &source.transcript_path
        && let Ok(raw) = fs::read_to_string(path)
    {
        return Some(raw);
    }
    let home = home?;
    if let Some(sid) = &source.claude_session_id {
        let path = claude_transcript_path(home, &source.working_dir, sid);
        if let Ok(raw) = fs::read_to_string(&path) {
            return Some(raw);
        }
    }
    let probe = claude_transcript_path(home, &source.working_dir, "probe");
    let project_dir = probe.parent()?;
    let newest = newest_jsonl_in_dir(project_dir)?;
    fs::read_to_string(newest).ok()
}

fn read_codex_raw_transcript(source: &NodeReplySource, home: Option<&Path>) -> Option<String> {
    let home = home?;
    let thread_id = fs::read_to_string(source.mellos_dir.join(CODEX_THREAD_FILE_NAME)).ok()?;
    let rollout = find_codex_rollout_path(home, thread_id.trim())?;
    fs::read_to_string(rollout).ok()
}

fn newest_jsonl_in_dir(dir: &Path) -> Option<PathBuf> {
    let mut best: Option<(SystemTime, PathBuf)> = None;
    for entry in fs::read_dir(dir).ok()?.flatten() {
        let path = entry.path();
        let is_jsonl = path
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case("jsonl"));
        if !is_jsonl || !entry.file_type().is_ok_and(|ft| ft.is_file()) {
            continue;
        }
        let modified = entry
            .metadata()
            .and_then(|m| m.modified())
            .unwrap_or(SystemTime::UNIX_EPOCH);
        if best
            .as_ref()
            .is_none_or(|(t, p)| (modified, &path) > (*t, p))
        {
            best = Some((modified, path));
        }
    }
    best.map(|(_, path)| path)
}

/// Merges disk conversation entries with in-memory live assistant replies not yet flushed to disk.
pub(crate) fn merge_conversation(
    mut disk: Vec<ConversationEntry>,
    live: Vec<StructuredReply>,
) -> Vec<ConversationEntry> {
    for item in live {
        let already_present = disk
            .iter()
            .any(|existing| existing.role == ConversationRole::Assistant && existing.id == item.id);
        if already_present {
            continue;
        }
        if item.id.starts_with("claude-msg-")
            && disk.iter().any(|existing| {
                existing.role == ConversationRole::Assistant && existing.text == item.text
            })
        {
            continue;
        }
        if disk
            .iter()
            .rev()
            .find(|entry| entry.role == ConversationRole::Assistant)
            .is_some_and(|last| last.text == item.text)
        {
            continue;
        }
        disk.push(ConversationEntry {
            id: item.id,
            role: ConversationRole::Assistant,
            created_at: item.created_at,
            text: item.text,
        });
    }
    disk
}

/// Merges disk-extracted history with in-memory live replies, deduplicating by `id` and
/// collapsing synthetic Claude hook IDs (`claude-msg-*`) or trailing duplicate Codex turns
/// when disk already flushed the same final reply.
fn merge_replies(
    mut disk: Vec<StructuredReply>,
    live: Vec<StructuredReply>,
) -> Vec<StructuredReply> {
    for item in live {
        if disk.iter().any(|existing| existing.id == item.id) {
            continue;
        }
        if item.id.starts_with("claude-msg-")
            && disk.iter().any(|existing| existing.text == item.text)
        {
            continue;
        }
        if disk.last().is_some_and(|last| last.text == item.text) {
            continue;
        }
        disk.push(item);
    }
    disk
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn merge_replies_deduplicates_matching_ids_and_flushed_claude_hook_messages() {
        let disk = vec![
            StructuredReply {
                id: "msg_01".to_owned(),
                created_at: "2026-01-01T00:00:00Z".to_owned(),
                text: "First answer".to_owned(),
            },
            StructuredReply {
                id: "msg_02".to_owned(),
                created_at: "2026-01-01T00:01:00Z".to_owned(),
                text: "Second answer".to_owned(),
            },
        ];
        let live = vec![
            StructuredReply {
                id: "claude-msg-1234567890abcdef".to_owned(),
                created_at: "2026-01-01T00:01:00Z".to_owned(),
                text: "Second answer".to_owned(),
            },
            StructuredReply {
                id: "claude-msg-fedcba0987654321".to_owned(),
                created_at: "2026-01-01T00:02:00Z".to_owned(),
                text: "Third live answer".to_owned(),
            },
        ];

        let merged = merge_replies(disk, live);
        assert_eq!(merged.len(), 3);
        assert_eq!(merged[0].id, "msg_01");
        assert_eq!(merged[1].id, "msg_02");
        assert_eq!(merged[2].text, "Third live answer");
    }
}
