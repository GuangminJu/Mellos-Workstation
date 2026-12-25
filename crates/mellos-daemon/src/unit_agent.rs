use std::sync::Arc;

use mellos_core::data::node::{AgentKind, NodeId};
use mellos_core::data::workspace::WorkspaceId;

use crate::api_error::{ApiError, ApiErrorCode};
use crate::orchestrator::{Orchestrator, node_not_found};
use crate::session_lifecycle::WakeNodeRequest;
use crate::workspace_loader::write_node_toml;

impl Orchestrator {
    /// Changes which agent runs a direct subordinate of `caller`, as [`Self::set_unit_agent`].
    pub async fn set_subordinate_agent(
        self: &Arc<Self>,
        workspace_id: &WorkspaceId,
        caller: &NodeId,
        unit: &NodeId,
        agent: AgentKind,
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
        self.set_unit_agent(workspace_id, unit, agent).await
    }

    /// Changes which agent runs the unit. A unit whose agent is running is restarted with the
    /// new agent in a fresh conversation, which ends the old agent's session.
    pub async fn set_unit_agent(
        self: &Arc<Self>,
        workspace_id: &WorkspaceId,
        node_id: &NodeId,
        agent: AgentKind,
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
            let restart = running && current.agent() != &agent;
            let updated = if current.agent() == &agent {
                current.clone().with_agent(agent)
            } else {
                // A model name belonging to the previous agent cannot carry over to a different CLI.
                current.clone().with_agent(agent).with_model(None)
            };
            Ok((ws.repo_root.clone(), updated, restart))
        })?;
        write_node_toml(&repo_root, &node)
            .map_err(|err| ApiError::internal(format!("cannot write the unit's file: {err}")))?;
        self.reload_workspace(workspace_id)?;
        if restart {
            self.wake_node(
                workspace_id,
                node_id,
                &WakeNodeRequest {
                    force_fresh_session: true,
                    ..WakeNodeRequest::default()
                },
            )
            .await?;
        }
        Ok(())
    }
}
