use mellos_core::data::node::{CodexAppListing, NodeId};
use mellos_core::data::workspace::WorkspaceId;

use crate::api_error::ApiError;
use crate::orchestrator::{Orchestrator, node_not_found};
use crate::workspace_loader::write_node_toml;

impl Orchestrator {
    /// Takes effect when the unit's agent next starts. A conversation the Codex app already
    /// lists stays listed: Mellos does not edit the user's own list.
    pub fn set_unit_codex_app_listing(
        &self,
        workspace_id: &WorkspaceId,
        node_id: &NodeId,
        listing: CodexAppListing,
    ) -> Result<(), ApiError> {
        let (repo_root, node) = self.with_workspace(workspace_id, |ws| {
            let current = ws
                .config
                .topology
                .get(node_id)
                .ok_or_else(|| node_not_found(node_id))?;
            Ok((
                ws.repo_root.clone(),
                current.clone().with_codex_app_listing(listing),
            ))
        })?;
        write_node_toml(&repo_root, &node)
            .map_err(|err| ApiError::internal(format!("cannot write the unit's file: {err}")))?;
        self.reload_workspace(workspace_id)
    }
}
