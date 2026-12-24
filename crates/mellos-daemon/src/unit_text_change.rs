//! Replacing a unit's charter or instructions on disk; the reload that follows tells the
//! running agents that work under it.

use mellos_core::data::node::NodeId;
use mellos_core::data::workspace::WorkspaceId;
use mellos_core::rules::unit_files::UnitText;
pub use mellos_core::rules::unit_text_change::{
    changed_texts, charter_change_notice, instructions_change_notice,
};

use crate::api_error::ApiError;
use crate::orchestrator::{Orchestrator, node_not_found};
use crate::runtime_files::atomic_write_bytes;
use crate::workspace_loader::node_mellos_dir;

impl Orchestrator {
    /// Replaces one of the unit's texts on disk. The reload that follows tells the running
    /// agents that work under it.
    pub fn set_unit_text(
        &self,
        workspace_id: &WorkspaceId,
        node_id: &NodeId,
        which: UnitText,
        text: &str,
    ) -> Result<(), ApiError> {
        let file = self.with_workspace(workspace_id, |ws| {
            let node = ws
                .config
                .topology
                .get(node_id)
                .ok_or_else(|| node_not_found(node_id))?;
            Ok(node_mellos_dir(&ws.repo_root, node.dir()).join(which.file_name()))
        })?;
        atomic_write_bytes(&file, text.as_bytes()).map_err(|err| {
            ApiError::internal(format!("cannot write {}: {err}", which.file_name()))
        })?;
        self.reload_workspace(workspace_id)
    }
}
