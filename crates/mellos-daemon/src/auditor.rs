//! Oversight and one-way corrective actions exclusive to the workspace's independent auditor
//! unit (`.mellos/auditor/`).

use std::sync::Arc;

use mellos_adapters::transcripts::ConversationEntry;
use mellos_core::data::message::Message;
use mellos_core::data::node::{AgentKind, ModelName, NodeId, UnitRole};
use mellos_core::data::paths::RelDirPath;
use mellos_core::data::runtime::NodeRuntimeState;
use mellos_core::data::text::NonEmptyText;
use mellos_core::data::workspace::WorkspaceId;
use serde::Serialize;
use serde_json::json;

use crate::api_error::{ApiError, ApiErrorCode};
use crate::messaging::{new_message_content, refused_message_error};
use crate::orchestrator::{Orchestrator, node_not_found};
use crate::unit_replies::merge_conversation;

pub const DEFAULT_CONVERSATION_LIMIT: usize = 40;
pub const MAX_CONVERSATION_LIMIT: usize = 200;
pub const DEFAULT_AUDIT_MESSAGES_LIMIT: u32 = 50;
pub const MAX_AUDIT_MESSAGES_LIMIT: u32 = 200;

/// Full structured oversight view of a unit's conversation history, charter, and instructions.
#[derive(Debug, Clone, Serialize)]
pub struct UnitConversationView {
    pub unit: NodeId,
    pub display_name: NonEmptyText,
    pub rel_dir: RelDirPath,
    pub role: UnitRole,
    pub agent: AgentKind,
    pub model: Option<ModelName>,
    pub runtime_state: NodeRuntimeState,
    pub status_summary: Option<NonEmptyText>,
    pub charter_md: Option<String>,
    pub instructions_md: Option<String>,
    pub transcript_supported: bool,
    pub total_entries: usize,
    pub entries: Vec<ConversationEntry>,
}

impl Orchestrator {
    /// Sends a one-way corrective message from the auditor unit to any other unit in the
    /// workspace. Running units receive it immediately; dormant units queue it in their inbox
    /// without waking unless `wake_if_dormant` is true.
    pub fn tell_unit_as_auditor(
        self: &Arc<Self>,
        workspace_id: &WorkspaceId,
        from: &NodeId,
        to: &NodeId,
        body: NonEmptyText,
        wake_if_dormant: bool,
    ) -> Result<Message, ApiError> {
        let content = new_message_content(body);
        let message = self.with_workspace(workspace_id, |ws| {
            Message::from_auditor(&ws.config.topology, from, to, content)
                .map_err(|err| refused_message_error(&err))
        })?;
        self.send_message_with_wake(workspace_id, message, wake_if_dormant)
    }

    /// Reads the structured conversation history (user inputs and final assistant replies),
    /// charter, instructions, and live status of any unit in the workspace. Restricted to the
    /// auditor unit.
    pub fn read_unit_conversation(
        &self,
        workspace_id: &WorkspaceId,
        caller: &NodeId,
        target: &NodeId,
        limit: usize,
    ) -> Result<UnitConversationView, ApiError> {
        let clamped_limit = limit.clamp(1, MAX_CONVERSATION_LIMIT);
        let metadata = self.with_workspace(workspace_id, |ws| {
            require_auditor(&ws.config.topology, caller)?;
            let node = ws
                .config
                .topology
                .get(target)
                .ok_or_else(|| node_not_found(target))?;
            let runtime = self.node_runtime_dto(ws, node);
            Ok((
                node.display_name().clone(),
                node.dir().clone(),
                node.role(),
                node.agent().clone(),
                node.model().cloned(),
                runtime.runtime_state,
                runtime.status_summary,
                ws.config.charters.get(target).cloned(),
                ws.config.instructions.get(target).cloned(),
            ))
        })?;

        let source = self.snapshot_reply_source(workspace_id, target)?;
        let transcript_supported = !matches!(source.agent, AgentKind::Custom(_));
        let merged = if transcript_supported {
            let disk = self.load_disk_conversation(&source);
            merge_conversation(disk, source.live_replies)
        } else {
            Vec::new()
        };
        let total_entries = merged.len();
        let start = total_entries.saturating_sub(clamped_limit);
        let entries = merged[start..].to_vec();

        Ok(UnitConversationView {
            unit: target.clone(),
            display_name: metadata.0,
            rel_dir: metadata.1,
            role: metadata.2,
            agent: metadata.3,
            model: metadata.4,
            runtime_state: metadata.5,
            status_summary: metadata.6,
            charter_md: metadata.7,
            instructions_md: metadata.8,
            transcript_supported,
            total_entries,
            entries,
        })
    }

    /// Reads recent inter-unit messages across the whole workspace (or filtered to one unit).
    /// Restricted to the auditor unit.
    pub fn read_workspace_messages_as_auditor(
        &self,
        workspace_id: &WorkspaceId,
        caller: &NodeId,
        unit_filter: Option<&NodeId>,
        limit: u32,
    ) -> Result<Vec<Message>, ApiError> {
        self.with_workspace(workspace_id, |ws| {
            require_auditor(&ws.config.topology, caller)?;
            if let Some(target) = unit_filter
                && ws.config.topology.get(target).is_none()
            {
                return Err(node_not_found(target));
            }
            Ok(())
        })?;
        let clamped_limit = limit.clamp(1, MAX_AUDIT_MESSAGES_LIMIT);
        self.list_messages(workspace_id, unit_filter, clamped_limit)
    }
}

fn require_auditor(
    topology: &mellos_core::data::tree::TreeTopology,
    caller: &NodeId,
) -> Result<(), ApiError> {
    if topology.is_auditor(caller) {
        Ok(())
    } else {
        Err(ApiError::unprocessable(
            ApiErrorCode::InvalidRequest,
            format!("unit '{caller}' is not the auditor unit"),
            json!({ "caller": caller.as_str() }),
        ))
    }
}
