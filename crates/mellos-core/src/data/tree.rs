use std::collections::{BTreeMap, BTreeSet};

use serde::Serialize;
use thiserror::Error;

use crate::data::node::{DirectoryMode, GitMode, ManagedNode, NodeId};
use crate::data::paths::{RelDirPath, RelGlob};

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum TreeError {
    #[error("topology is missing a root managed node at repository root")]
    MissingRoot,
    #[error("root node '{root_id}' must use mode 'manager'")]
    RootMustBeManager { root_id: NodeId },
    #[error("duplicate node id '{id}'")]
    DuplicateNodeId { id: NodeId },
    #[error("duplicate managed directory path '{dir}'")]
    DuplicateDirectoryPath { dir: RelDirPath },
    #[error(
        "managed node '{child_id}' at '{child_dir}' cannot exist under non-manager '{parent_id}' ({parent_mode}) at '{parent_dir}'"
    )]
    ChildUnderNonManager {
        child_id: NodeId,
        child_dir: RelDirPath,
        parent_id: NodeId,
        parent_dir: RelDirPath,
        parent_mode: &'static str,
    },
    #[error("node '{node_id}' declares dependency on unknown node '{dep_id}'")]
    UnknownDependency { node_id: NodeId, dep_id: NodeId },
    #[error("node '{node_id}' cannot depend on itself")]
    SelfDependency { node_id: NodeId },
    #[error("formal node '{node_id}' cannot depend on sandbox node '{sandbox_id}'")]
    FormalNodeDependsOnSandbox {
        node_id: NodeId,
        sandbox_id: NodeId,
    },
    #[error("contract node '{contract_id}' declares unknown reader '{reader_id}'")]
    UnknownContractReader {
        contract_id: NodeId,
        reader_id: NodeId,
    },
    #[error(
        "manager '{manager_id}' own_writable_glob '{glob}' invades managed child '{child_id}' at '{child_dir}'"
    )]
    ManagerGlobInvadesChild {
        manager_id: NodeId,
        child_id: NodeId,
        child_dir: RelDirPath,
        glob: RelGlob,
    },
}

/// Immutable, valid-by-construction recursive directory org tree.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct TreeTopology {
    root_id: NodeId,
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

        if !nodes_by_id[&root_id].mode().is_manager() {
            return Err(TreeError::RootMustBeManager { root_id });
        }

        let (parent_by_id, children_by_id) = build_hierarchy(&root_id, &nodes_by_id, &id_by_dir)?;
        validate_node_cross_invariants(&nodes_by_id, &children_by_id)?;

        Ok(Self {
            root_id,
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
    pub fn node_count(&self) -> usize {
        self.nodes_by_id.len()
    }

    #[must_use]
    pub fn parent_of(&self, id: &NodeId) -> Option<&NodeId> {
        self.parent_by_id.get(id)
    }

    #[must_use]
    pub fn children_of(&self, id: &NodeId) -> &[NodeId] {
        self.children_by_id.get(id).map_or(&[], Vec::as_slice)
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

    /// Returns true if `ancestor` is a strict ancestor of `descendant`.
    #[must_use]
    pub fn is_ancestor_of(&self, ancestor: &NodeId, descendant: &NodeId) -> bool {
        let mut cursor = self.parent_of(descendant);
        while let Some(parent) = cursor {
            if parent == ancestor {
                return true;
            }
            cursor = self.parent_of(parent);
        }
        false
    }

    /// Returns the lowest common ancestor of `a` and `b` (may be one of them or root).
    #[must_use]
    pub fn common_ancestor(&self, a: &NodeId, b: &NodeId) -> Option<NodeId> {
        if !self.nodes_by_id.contains_key(a) || !self.nodes_by_id.contains_key(b) {
            return None;
        }
        let mut chain_a = BTreeSet::new();
        chain_a.insert(a.clone());
        for anc in self.ancestors_of(a) {
            chain_a.insert(anc);
        }
        if chain_a.contains(b) {
            return Some(b.clone());
        }
        self.ancestors_of(b)
            .into_iter()
            .find(|anc| chain_a.contains(anc))
    }

    #[must_use]
    pub fn depth_of(&self, id: &NodeId) -> Option<usize> {
        if !self.nodes_by_id.contains_key(id) {
            return None;
        }
        Some(self.ancestors_of(id).len())
    }

    /// Resolves effective git mode by walking up `GitMode::Inherit` until reaching `project_default`.
    #[must_use]
    pub fn effective_git_mode(&self, id: &NodeId, project_default: GitMode) -> Option<GitMode> {
        let mut cursor = Some(id);
        while let Some(curr) = cursor {
            let node = self.nodes_by_id.get(curr)?;
            match node.git_mode() {
                GitMode::Inherit => cursor = self.parent_of(curr),
                explicit => return Some(explicit),
            }
        }
        Some(project_default)
    }

    /// Returns all strict managed descendants under `dir`.
    #[must_use]
    pub fn managed_descendants_under(&self, dir: &RelDirPath) -> Vec<NodeId> {
        let mut out = Vec::new();
        for node in self.nodes_by_id.values() {
            if dir.is_ancestor_of(node.dir()) {
                out.push(node.id().clone());
            }
        }
        out.sort();
        out
    }

    /// Returns nodes whose `allowed_deps` or `allowed_readers` reference `target`.
    #[must_use]
    pub fn dependents_of(&self, target: &NodeId) -> Vec<NodeId> {
        let mut out = Vec::new();
        for node in self.nodes_by_id.values() {
            let references_target = match node.mode() {
                DirectoryMode::Leaf { allowed_deps, .. } => allowed_deps.contains(target),
                DirectoryMode::Contract {
                    allowed_readers, ..
                } => allowed_readers.contains(target),
                DirectoryMode::Manager { .. }
                | DirectoryMode::Frozen
                | DirectoryMode::Sandbox { .. } => false,
            };
            if references_target {
                out.push(node.id().clone());
            }
        }
        out.sort();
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
) -> Result<HierarchyMaps, TreeError> {
    let mut parent_by_id = BTreeMap::new();
    let mut children_by_id: BTreeMap<NodeId, Vec<NodeId>> = nodes_by_id
        .keys()
        .cloned()
        .map(|id| (id, Vec::new()))
        .collect();

    for node in nodes_by_id.values() {
        if node.id() == root_id {
            continue;
        }
        let parent_id = find_nearest_managed_ancestor(id_by_dir, node.dir())
            .expect("every non-root directory has repository root as ancestor");
        let parent = &nodes_by_id[&parent_id];
        if !parent.mode().is_manager() {
            return Err(TreeError::ChildUnderNonManager {
                child_id: node.id().clone(),
                child_dir: node.dir().clone(),
                parent_id: parent.id().clone(),
                parent_dir: parent.dir().clone(),
                parent_mode: parent.mode().kind_name(),
            });
        }
        parent_by_id.insert(node.id().clone(), parent_id.clone());
        children_by_id
            .entry(parent_id)
            .or_default()
            .push(node.id().clone());
    }

    for children in children_by_id.values_mut() {
        children.sort();
    }
    Ok((parent_by_id, children_by_id))
}

fn validate_node_cross_invariants(
    nodes_by_id: &BTreeMap<NodeId, ManagedNode>,
    children_by_id: &BTreeMap<NodeId, Vec<NodeId>>,
) -> Result<(), TreeError> {
    for node in nodes_by_id.values() {
        match node.mode() {
            DirectoryMode::Leaf { allowed_deps, .. } => {
                for dep_id in allowed_deps {
                    if dep_id == node.id() {
                        return Err(TreeError::SelfDependency {
                            node_id: node.id().clone(),
                        });
                    }
                    let Some(dep_node) = nodes_by_id.get(dep_id) else {
                        return Err(TreeError::UnknownDependency {
                            node_id: node.id().clone(),
                            dep_id: dep_id.clone(),
                        });
                    };
                    if dep_node.mode().is_sandbox() {
                        return Err(TreeError::FormalNodeDependsOnSandbox {
                            node_id: node.id().clone(),
                            sandbox_id: dep_id.clone(),
                        });
                    }
                }
            }
            DirectoryMode::Contract {
                allowed_readers, ..
            } => {
                for reader_id in allowed_readers {
                    if !nodes_by_id.contains_key(reader_id) {
                        return Err(TreeError::UnknownContractReader {
                            contract_id: node.id().clone(),
                            reader_id: reader_id.clone(),
                        });
                    }
                }
            }
            DirectoryMode::Manager { own_writable_globs } => {
                for child_id in &children_by_id[node.id()] {
                    let child = &nodes_by_id[child_id];
                    for glob in own_writable_globs {
                        if glob.could_match_inside_dir(node.dir(), child.dir()) {
                            return Err(TreeError::ManagerGlobInvadesChild {
                                manager_id: node.id().clone(),
                                child_id: child.id().clone(),
                                child_dir: child.dir().clone(),
                                glob: glob.clone(),
                            });
                        }
                    }
                }
            }
            DirectoryMode::Frozen | DirectoryMode::Sandbox { .. } => {}
        }
    }
    Ok(())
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

/// Transactional Verify -> Prepare -> Commit holder for live topology hot-reloads.
///
/// Only accepts a fully verified `TreeTopology` at commit time, guaranteeing no-fail swap.
#[derive(Debug)]
pub struct TopologyHolder {
    current: TreeTopology,
}

impl TopologyHolder {
    #[must_use]
    pub const fn new(initial: TreeTopology) -> Self {
        Self { current: initial }
    }

    #[must_use]
    pub const fn current(&self) -> &TreeTopology {
        &self.current
    }

    /// Infallible transactional commit swapping in a pre-verified `TreeTopology`.
    pub fn commit(&mut self, prepared: TreeTopology) -> TreeTopology {
        std::mem::replace(&mut self.current, prepared)
    }
}
