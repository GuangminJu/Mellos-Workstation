use std::collections::BTreeMap;

use serde::Serialize;
use thiserror::Error;

use crate::data::node::{ManagedNode, NodeId};
use crate::data::paths::RelDirPath;

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum TreeError {
    #[error("topology is missing a root managed node at repository root")]
    MissingRoot,
    #[error("duplicate node id '{id}'")]
    DuplicateNodeId { id: NodeId },
    #[error("duplicate managed directory path '{dir}'")]
    DuplicateDirectoryPath { dir: RelDirPath },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct TreeTopology {
    root_id: NodeId,
    auditor_id: Option<NodeId>,
    nodes_by_id: BTreeMap<NodeId, ManagedNode>,
    id_by_dir: BTreeMap<RelDirPath, NodeId>,
    parent_by_id: BTreeMap<NodeId, NodeId>,
    children_by_id: BTreeMap<NodeId, Vec<NodeId>>,
}

impl TreeTopology {
    pub fn build(nodes: Vec<ManagedNode>) -> Result<Self, TreeError> {
        let (nodes_by_id, id_by_dir) = index_nodes(nodes)?;
        let root_id = id_by_dir
            .get(&RelDirPath::root())
            .cloned()
            .ok_or(TreeError::MissingRoot)?;
        let auditor_id = nodes_by_id
            .values()
            .find(|node| node.is_auditor())
            .map(|node| node.id().clone());

        let (parent_by_id, children_by_id) = build_hierarchy(&root_id, &nodes_by_id, &id_by_dir);

        Ok(Self {
            root_id,
            auditor_id,
            nodes_by_id,
            id_by_dir,
            parent_by_id,
            children_by_id,
        })
    }

    #[must_use]
    pub fn root_id(&self) -> &NodeId {
        &self.root_id
    }

    #[must_use]
    pub fn root(&self) -> &ManagedNode {
        &self.nodes_by_id[&self.root_id]
    }

    #[must_use]
    pub fn auditor_id(&self) -> Option<&NodeId> {
        self.auditor_id.as_ref()
    }

    #[must_use]
    pub fn auditor(&self) -> Option<&ManagedNode> {
        self.auditor_id
            .as_ref()
            .and_then(|id| self.nodes_by_id.get(id))
    }

    #[must_use]
    pub fn is_auditor(&self, id: &NodeId) -> bool {
        self.nodes_by_id
            .get(id)
            .is_some_and(ManagedNode::is_auditor)
    }

    #[must_use]
    pub fn get(&self, id: &NodeId) -> Option<&ManagedNode> {
        self.nodes_by_id.get(id)
    }

    #[must_use]
    pub fn get_by_dir(&self, dir: &RelDirPath) -> Option<&ManagedNode> {
        let id = self.id_by_dir.get(dir)?;
        self.nodes_by_id.get(id)
    }

    pub fn nodes(&self) -> impl Iterator<Item = &ManagedNode> {
        self.nodes_by_id.values()
    }

    #[must_use]
    pub fn parent_of(&self, id: &NodeId) -> Option<&NodeId> {
        self.parent_by_id.get(id)
    }

    #[must_use]
    pub fn children_of(&self, id: &NodeId) -> &[NodeId] {
        self.children_by_id.get(id).map_or(&[], Vec::as_slice)
    }

    /// The other units under the same superior, in tree order.
    #[must_use]
    pub fn peers_of(&self, id: &NodeId) -> Vec<NodeId> {
        self.parent_of(id).map_or_else(Vec::new, |superior| {
            self.children_of(superior)
                .iter()
                .filter(|peer| *peer != id)
                .cloned()
                .collect()
        })
    }

    /// Returns managed ancestors from direct parent up to root.
    #[must_use]
    pub fn ancestors_of(&self, id: &NodeId) -> Vec<NodeId> {
        let mut out = Vec::new();
        let mut cursor = self.parent_of(id);
        while let Some(parent) = cursor {
            out.push(parent.clone());
            cursor = self.parent_of(parent);
        }
        out
    }
}

type IndexedNodes = (BTreeMap<NodeId, ManagedNode>, BTreeMap<RelDirPath, NodeId>);
type HierarchyMaps = (BTreeMap<NodeId, NodeId>, BTreeMap<NodeId, Vec<NodeId>>);

fn index_nodes(nodes: Vec<ManagedNode>) -> Result<IndexedNodes, TreeError> {
    let mut nodes_by_id = BTreeMap::new();
    let mut id_by_dir = BTreeMap::new();
    for node in nodes {
        if nodes_by_id.contains_key(node.id()) {
            return Err(TreeError::DuplicateNodeId {
                id: node.id().clone(),
            });
        }
        if id_by_dir.contains_key(node.dir()) {
            return Err(TreeError::DuplicateDirectoryPath {
                dir: node.dir().clone(),
            });
        }
        id_by_dir.insert(node.dir().clone(), node.id().clone());
        nodes_by_id.insert(node.id().clone(), node);
    }
    Ok((nodes_by_id, id_by_dir))
}

fn build_hierarchy(
    root_id: &NodeId,
    nodes_by_id: &BTreeMap<NodeId, ManagedNode>,
    id_by_dir: &BTreeMap<RelDirPath, NodeId>,
) -> HierarchyMaps {
    let mut parent_by_id = BTreeMap::new();
    let mut children_by_id: BTreeMap<NodeId, Vec<NodeId>> = nodes_by_id
        .keys()
        .cloned()
        .map(|id| (id, Vec::new()))
        .collect();

    for node in nodes_by_id.values() {
        if node.id() == root_id || node.is_auditor() {
            continue;
        }
        let parent_id = find_nearest_managed_ancestor(id_by_dir, node.dir())
            .expect("every non-root directory has repository root as ancestor");
        parent_by_id.insert(node.id().clone(), parent_id.clone());
        children_by_id
            .entry(parent_id)
            .or_default()
            .push(node.id().clone());
    }

    for children in children_by_id.values_mut() {
        children.sort();
    }
    (parent_by_id, children_by_id)
}

fn find_nearest_managed_ancestor(
    id_by_dir: &BTreeMap<RelDirPath, NodeId>,
    dir: &RelDirPath,
) -> Option<NodeId> {
    let mut cursor = dir.parent();
    while let Some(candidate) = cursor {
        if let Some(id) = id_by_dir.get(&candidate) {
            return Some(id.clone());
        }
        cursor = candidate.parent();
    }
    None
}
