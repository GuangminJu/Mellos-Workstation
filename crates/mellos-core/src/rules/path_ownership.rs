use serde::Serialize;

use crate::data::node::NodeId;
use crate::data::paths::RelDirPath;
use crate::data::tree::TreeTopology;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct DirOwnerResolution {
    pub owner_id: NodeId,
    pub owner_dir: RelDirPath,
    pub clicked_dir: RelDirPath,
}

/// A directory belongs to the nearest unit at or above it.
#[must_use]
pub fn resolve_dir_owner(tree: &TreeTopology, rel_dir: &RelDirPath) -> DirOwnerResolution {
    let owner = std::iter::once(rel_dir.clone())
        .chain(rel_dir.ancestors_to_root())
        .find_map(|dir| tree.get_by_dir(&dir))
        .unwrap_or_else(|| tree.root());
    DirOwnerResolution {
        owner_id: owner.id().clone(),
        owner_dir: owner.dir().clone(),
        clicked_dir: rel_dir.clone(),
    }
}
