use std::sync::Arc;

use mellos_core::data::node::{ModelName, NodeId};
use mellos_core::data::workspace::WorkspaceId;

use crate::api_error::{ApiError, ApiErrorCode};
use crate::orchestrator::{Orchestrator, node_not_found};
use crate::workspace_loader::write_node_toml;

impl Orchestrator {
    /// Changes which model runs a direct subordinate of `caller`, as [`Self::set_unit_model`].
    pub async fn set_subordinate_model(
        self: &Arc<Self>,
        workspace_id: &WorkspaceId,
        caller: &NodeId,
        unit: &NodeId,
        model: Option<ModelName>,
    ) -> Result<(), ApiError> {
        self.with_workspace(workspace_id, |ws| {
            if ws.config.topology.children_of(caller).contains(unit) {
                Ok(())
            } else {
                Err(ApiError::unprocessable(
                    ApiErrorCode::InvalidRequest,
                    format!("'{unit}' is not a direct subordinate of '{caller}'"),
                    serde_json::json!({}),
                ))
            }
        })?;
        self.set_unit_model(workspace_id, unit, model).await
    }

    /// Changes which model runs the unit (`None` clears the override back to the agent CLI's
    /// default). A running unit is restarted continuing its same conversation with the new model
    /// so no global CLI settings are touched.
    pub async fn set_unit_model(
        self: &Arc<Self>,
        workspace_id: &WorkspaceId,
        node_id: &NodeId,
        model: Option<ModelName>,
    ) -> Result<(), ApiError> {
        let (repo_root, node, restart) = self.with_workspace(workspace_id, |ws| {
            let current = ws
                .config
                .topology
                .get(node_id)
                .ok_or_else(|| node_not_found(node_id))?;
            let running = ws
                .nodes_runtime
                .get(node_id)
                .and_then(|live| live.active_pty_id.as_ref())
                .and_then(|pty_id| self.pty_registry.get(pty_id))
                .is_some_and(|session| session.is_alive());
            let restart = running && current.model() != model.as_ref();
            Ok((
                ws.repo_root.clone(),
                current.clone().with_model(model),
                restart,
            ))
        })?;
        write_node_toml(&repo_root, &node)
            .map_err(|err| ApiError::internal(format!("cannot write the unit's file: {err}")))?;
        self.reload_workspace(workspace_id)?;
        if restart {
            self.restart_unit_continuing(workspace_id, node_id).await?;
        }
        Ok(())
    }
}
