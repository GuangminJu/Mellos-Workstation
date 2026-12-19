use mellos_core::data::node::{AgentKind, ManagedNode, NodeId};
use mellos_store::workspaces::WorkspaceId;

use crate::api_error::ApiError;
use crate::orchestrator::{Orchestrator, node_not_found};
use crate::workspace_loader::write_node_toml;

impl Orchestrator {
    /// Changes which agent runs the unit. A terminal that is already open keeps the agent it
    /// was started with; the next start of the unit runs the new one.
    pub fn set_unit_agent(
        &self,
        workspace_id: &WorkspaceId,
        node_id: &NodeId,
        agent: AgentKind,
    ) -> Result<(), ApiError> {
        let (repo_root, node) = self.with_workspace(workspace_id, |ws| {
            let current = ws
                .config
                .topology
                .get(node_id)
                .ok_or_else(|| node_not_found(node_id))?;
            Ok((
                ws.repo_root.clone(),
                ManagedNode::new(
                    current.id().clone(),
                    current.display_name().clone(),
                    current.dir().clone(),
                    agent,
                ),
            ))
        })?;
        write_node_toml(&repo_root, &node)
            .map_err(|err| ApiError::internal(format!("cannot write the unit's file: {err}")))?;
        self.reload_workspace(workspace_id)
    }
}
