//! Which starts of agents may run at the same time.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use mellos_core::data::node::NodeId;
use mellos_core::data::workspace::WorkspaceId;
use tokio::sync::OwnedMutexGuard;

type Turn = Arc<tokio::sync::Mutex<()>>;

#[derive(Debug, Default)]
pub(crate) struct StartOrder {
    units: Mutex<BTreeMap<(WorkspaceId, NodeId), Turn>>,
    alone: Turn,
}

impl StartOrder {
    /// Held while the unit's agent is started, so that two requests for the same dormant unit
    /// start one agent.
    pub(crate) async fn of_unit(
        &self,
        workspace_id: &WorkspaceId,
        node_id: &NodeId,
    ) -> OwnedMutexGuard<()> {
        let turn = Arc::clone(
            self.units
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .entry((workspace_id.clone(), node_id.clone()))
                .or_default(),
        );
        turn.lock_owned().await
    }

    /// Held by a program that must not start beside another of its kind, from just before it
    /// runs until it is over its start.
    pub(crate) async fn alone(&self) -> OwnedMutexGuard<()> {
        Arc::clone(&self.alone).lock_owned().await
    }
}
