use mellos_core::data::boss_profile::BossFamiliarity;
use mellos_core::data::node::{AgentKind, ManagedNode, NodeId};
use mellos_core::data::paths::RelDirPath;
use mellos_core::data::project::WakePolicy;
use mellos_core::data::runtime::NodeRuntimeState;
use mellos_core::data::text::NonEmptyText;
use mellos_core::data::timestamp::TimestampMs;
use mellos_core::data::tree::TreeTopology;
use mellos_pty::protocol::PtyId;
use mellos_store::workspaces::WorkspaceId;
use percent_encoding::percent_decode_str;
use serde::Serialize;

use crate::api_error::ApiError;

/// Decodes a `:node` URL path segment; `~root` names the root unit whatever its id is.
pub fn decode_node_param(raw: &str, tree: &TreeTopology) -> Result<NodeId, ApiError> {
    let decoded = percent_decode_str(raw)
        .decode_utf8()
        .map_err(|_| ApiError::invalid_request(format!("invalid UTF-8 in node param '{raw}'")))?;
    let trimmed = decoded.trim();
    if trimmed == "~root" {
        return Ok(tree.root_id().clone());
    }
    NodeId::parse(trimmed)
        .map_err(|err| ApiError::invalid_request(format!("invalid node_id '{trimmed}': {err}")))
}

#[derive(Debug, Clone, Serialize)]
pub struct WorkspaceSummaryDto {
    pub id: WorkspaceId,
    pub name: NonEmptyText,
    pub repo_root: String,
    pub boss_familiarity: Option<BossFamiliarity>,
    pub emergency_brake_active: bool,
    pub emergency_brake_reason: Option<NonEmptyText>,
    pub max_active_agents: u16,
    pub active_agent_count: usize,
    pub wake_policy: WakePolicy,
}

/// The part of a unit that changes while the workspace runs.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct NodeRuntimeDto {
    pub agent: AgentKind,
    pub runtime_state: NodeRuntimeState,
    pub status_summary: Option<NonEmptyText>,
    pub status_at: Option<TimestampMs>,
    pub active_pty_id: Option<PtyId>,
    pub awaiting_boss_key: bool,
    pub queued_terminal_messages: usize,
    pub session_id: Option<NonEmptyText>,
}

#[derive(Debug, Clone, Serialize)]
pub struct NodeDto {
    pub id: NodeId,
    pub parent_id: Option<NodeId>,
    pub children: Vec<NodeId>,
    pub rel_dir: RelDirPath,
    pub display_name: NonEmptyText,
    #[serde(flatten)]
    pub runtime: NodeRuntimeDto,
}

impl NodeDto {
    #[must_use]
    pub fn new(tree: &TreeTopology, node: &ManagedNode, runtime: NodeRuntimeDto) -> Self {
        Self {
            id: node.id().clone(),
            parent_id: tree.parent_of(node.id()).cloned(),
            children: tree.children_of(node.id()).to_vec(),
            rel_dir: node.dir().clone(),
            display_name: node.display_name().clone(),
            runtime,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct UnmanagedDirDto {
    pub rel_dir: RelDirPath,
    pub owner_node_id: NodeId,
}

#[derive(Debug, Clone, Serialize)]
pub struct TreeSnapshot {
    pub workspace: WorkspaceSummaryDto,
    pub nodes: Vec<NodeDto>,
    pub unmanaged_dirs: Vec<UnmanagedDirDto>,
    pub topology_error: Option<String>,
}
