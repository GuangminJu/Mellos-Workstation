use serde::Serialize;

use crate::data::identity::SenderIdentity;
use crate::data::node::{
    AgentKind, DirectoryMode, GitMode, ManagedNode, ManagedNodeParams, NodeId,
};
use crate::data::paths::{DirSegment, RelDirPath, RelGlob};
use crate::data::text::NonEmptyText;
use crate::data::tree::TreeTopology;
use crate::rules::path_ownership::resolve_dir_owner;

#[derive(Debug, Clone)]
pub struct CreateDirSpec {
    pub parent_id: NodeId,
    pub dir_name: DirSegment,
    pub node_id: NodeId,
    pub display_name: NonEmptyText,
    pub mode: DirectoryMode,
    pub agent: Option<AgentKind>,
    pub fallback_agents: Vec<AgentKind>,
    pub git_mode: GitMode,
    pub watch_voice: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "denial", rename_all = "snake_case")]
pub enum CreateDirDenial {
    UnauthorizedActor,
    ParentNotFound {
        parent_id: NodeId,
    },
    ParentNotManager {
        parent_id: NodeId,
        actual_mode: &'static str,
    },
    ActorDoesNotManageParent {
        actor_id: NodeId,
        parent_id: NodeId,
    },
    InvalidNode {
        detail: String,
    },
    InvalidTopology {
        detail: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CreateDirPlan {
    Allowed {
        new_node: Box<ManagedNode>,
        next_topology: Box<TreeTopology>,
    },
    Denied(CreateDirDenial),
}

/// Plans creating a new managed child directory under a `Manager` node.
/// Validates authority, node invariants, and atomic next `TreeTopology` before any filesystem write.
#[must_use]
pub fn plan_create_dir(
    tree: &TreeTopology,
    actor: &SenderIdentity,
    spec: CreateDirSpec,
) -> CreateDirPlan {
    let Some(parent) = tree.get(&spec.parent_id) else {
        return CreateDirPlan::Denied(CreateDirDenial::ParentNotFound {
            parent_id: spec.parent_id,
        });
    };

    if !parent.mode().is_manager() {
        return CreateDirPlan::Denied(CreateDirDenial::ParentNotManager {
            parent_id: parent.id().clone(),
            actual_mode: parent.mode().kind_name(),
        });
    }

    match actor {
        SenderIdentity::Boss { .. } => {}
        SenderIdentity::Manager { node_id } => {
            if node_id != parent.id() {
                return CreateDirPlan::Denied(CreateDirDenial::ActorDoesNotManageParent {
                    actor_id: node_id.clone(),
                    parent_id: parent.id().clone(),
                });
            }
        }
        SenderIdentity::Peer { .. } | SenderIdentity::System { .. } => {
            return CreateDirPlan::Denied(CreateDirDenial::UnauthorizedActor);
        }
    }

    let child_dir = parent.dir().join_segment(&spec.dir_name);
    let new_node = match ManagedNode::new(ManagedNodeParams {
        id: spec.node_id,
        display_name: spec.display_name,
        dir: child_dir,
        mode: spec.mode,
        agent: spec.agent,
        fallback_agents: spec.fallback_agents,
        git_mode: spec.git_mode,
        watch_voice: spec.watch_voice,
        agent_sandbox: parent.agent_sandbox(),
    }) {
        Ok(node) => node,
        Err(err) => {
            return CreateDirPlan::Denied(CreateDirDenial::InvalidNode {
                detail: err.to_string(),
            });
        }
    };

    let mut nodes: Vec<ManagedNode> = tree.nodes().cloned().collect();
    nodes.push(new_node.clone());

    match TreeTopology::build(nodes) {
        Ok(next_topology) => CreateDirPlan::Allowed {
            new_node: Box::new(new_node),
            next_topology: Box::new(next_topology),
        },
        Err(err) => CreateDirPlan::Denied(CreateDirDenial::InvalidTopology {
            detail: err.to_string(),
        }),
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "reason", rename_all = "snake_case")]
pub enum DeleteApprovalReason {
    NonEmptyDirectory,
    ManagedNode { node_id: NodeId },
    ContainsManagedDescendants { descendant_ids: Vec<NodeId> },
    ContractDirectory { node_id: NodeId },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "denial", rename_all = "snake_case")]
pub enum DeleteDirDenial {
    CannotDeleteRoot,
    CannotDeleteFrozen { frozen_node: NodeId },
    UnauthorizedActor,
    OutsideActorSubtree { owner_id: NodeId },
    ActiveDependentsExist { dependent_ids: Vec<NodeId> },
    InvalidTopology { detail: String },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DeleteDirPlan {
    /// Empty unmanaged directory inside the caller's authorized scope.
    AllowedImmediate {
        target: RelDirPath,
    },
    /// Non-empty or managed directory: ALWAYS requires explicit BOSS confirmation.
    RequiresBossApproval {
        target: RelDirPath,
        reason: DeleteApprovalReason,
    },
    /// Executed directly by BOSS (with updated `TreeTopology` if managed nodes were removed).
    AllowedByBoss {
        target: RelDirPath,
        next_topology: Option<TreeTopology>,
    },
    Denied(DeleteDirDenial),
}

fn plan_boss_delete(
    tree: &TreeTopology,
    target_dir: &RelDirPath,
    managed_at_target: Option<&ManagedNode>,
    mut removed_ids: Vec<NodeId>,
) -> DeleteDirPlan {
    if let Some(node) = managed_at_target {
        removed_ids.push(node.id().clone());
    }

    if removed_ids.is_empty() {
        return DeleteDirPlan::AllowedByBoss {
            target: target_dir.clone(),
            next_topology: None,
        };
    }

    let mut external_dependents = Vec::new();
    for removed in &removed_ids {
        for dep in tree.dependents_of(removed) {
            if !removed_ids.contains(&dep) && !external_dependents.contains(&dep) {
                external_dependents.push(dep);
            }
        }
    }
    if !external_dependents.is_empty() {
        external_dependents.sort();
        return DeleteDirPlan::Denied(DeleteDirDenial::ActiveDependentsExist {
            dependent_ids: external_dependents,
        });
    }

    let remaining: Vec<ManagedNode> = tree
        .nodes()
        .filter(|node| !removed_ids.contains(node.id()))
        .cloned()
        .collect();

    match TreeTopology::build(remaining) {
        Ok(next_topology) => DeleteDirPlan::AllowedByBoss {
            target: target_dir.clone(),
            next_topology: Some(next_topology),
        },
        Err(err) => DeleteDirPlan::Denied(DeleteDirDenial::InvalidTopology {
            detail: err.to_string(),
        }),
    }
}

/// Plans directory deletion.
/// Rule: empty unmanaged directories may be deleted directly by their owning Manager/Leaf;
/// non-empty or managed directories ALWAYS require BOSS confirmation.
#[must_use]
pub fn plan_delete_dir(
    tree: &TreeTopology,
    actor: &SenderIdentity,
    target_dir: &RelDirPath,
    is_empty: bool,
) -> DeleteDirPlan {
    if target_dir.is_root() {
        return DeleteDirPlan::Denied(DeleteDirDenial::CannotDeleteRoot);
    }

    let owner_res = resolve_dir_owner(tree, target_dir);
    let owner_node = tree
        .get(&owner_res.owner_id)
        .expect("resolved owner always exists");

    let managed_at_target = tree.get_by_dir(target_dir);
    let managed_descendants = tree.managed_descendants_under(target_dir);

    if owner_node.mode().is_frozen() {
        return DeleteDirPlan::Denied(DeleteDirDenial::CannotDeleteFrozen {
            frozen_node: owner_node.id().clone(),
        });
    }

    for desc_id in &managed_descendants {
        if let Some(desc) = tree.get(desc_id)
            && desc.mode().is_frozen()
        {
            return DeleteDirPlan::Denied(DeleteDirDenial::CannotDeleteFrozen {
                frozen_node: desc.id().clone(),
            });
        }
    }

    if actor.is_boss() {
        return plan_boss_delete(tree, target_dir, managed_at_target, managed_descendants);
    }

    let actor_node_id = match actor {
        SenderIdentity::Manager { node_id } | SenderIdentity::Peer { node_id } => node_id,
        SenderIdentity::System { .. } => {
            return DeleteDirPlan::Denied(DeleteDirDenial::UnauthorizedActor);
        }
        SenderIdentity::Boss { .. } => unreachable!("BOSS handled above"),
    };

    let Some(actor_node) = tree.get(actor_node_id) else {
        return DeleteDirPlan::Denied(DeleteDirDenial::UnauthorizedActor);
    };

    if actor_node.mode().is_frozen() {
        return DeleteDirPlan::Denied(DeleteDirDenial::UnauthorizedActor);
    }

    let in_scope = if let Some(target_node) = managed_at_target {
        actor_node.mode().is_manager() && tree.is_ancestor_of(actor_node.id(), target_node.id())
    } else {
        // Managers must never mutate inside managed child subtrees; only the owning node acts
        // directly on unmanaged directories inside its own subtree.
        owner_node.id() == actor_node.id()
    };

    if !in_scope {
        return DeleteDirPlan::Denied(DeleteDirDenial::OutsideActorSubtree {
            owner_id: owner_node.id().clone(),
        });
    }

    if let Some(target_node) = managed_at_target {
        let reason = match target_node.mode() {
            DirectoryMode::Contract { .. } => DeleteApprovalReason::ContractDirectory {
                node_id: target_node.id().clone(),
            },
            _ => DeleteApprovalReason::ManagedNode {
                node_id: target_node.id().clone(),
            },
        };
        return DeleteDirPlan::RequiresBossApproval {
            target: target_dir.clone(),
            reason,
        };
    }

    if !managed_descendants.is_empty() {
        return DeleteDirPlan::RequiresBossApproval {
            target: target_dir.clone(),
            reason: DeleteApprovalReason::ContainsManagedDescendants {
                descendant_ids: managed_descendants,
            },
        };
    }

    if !is_empty {
        return DeleteDirPlan::RequiresBossApproval {
            target: target_dir.clone(),
            reason: DeleteApprovalReason::NonEmptyDirectory,
        };
    }

    DeleteDirPlan::AllowedImmediate {
        target: target_dir.clone(),
    }
}

#[derive(Debug, Clone)]
pub struct PromoteChildSpec {
    pub dir_name: DirSegment,
    pub node_id: NodeId,
    pub display_name: NonEmptyText,
    pub mode: DirectoryMode,
    pub agent: Option<AgentKind>,
    pub fallback_agents: Vec<AgentKind>,
    pub git_mode: GitMode,
    pub watch_voice: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "denial", rename_all = "snake_case")]
pub enum PromoteLeafDenial {
    TargetNotFound {
        target_id: NodeId,
    },
    TargetNotLeaf {
        target_id: NodeId,
        actual_mode: &'static str,
    },
    UnauthorizedActor,
    EmptyChildSpecs,
    InvalidChildNode {
        detail: String,
    },
    InvalidTopology {
        detail: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PromoteLeafPlan {
    Allowed { next_topology: TreeTopology },
    Denied(PromoteLeafDenial),
}

/// Atomically promotes a `Leaf` node to `Manager` and registers its initial managed children.
#[must_use]
pub fn plan_promote_leaf(
    tree: &TreeTopology,
    actor: &SenderIdentity,
    target_leaf: &NodeId,
    manager_own_globs: Vec<RelGlob>,
    child_specs: Vec<PromoteChildSpec>,
) -> PromoteLeafPlan {
    let Some(target) = tree.get(target_leaf) else {
        return PromoteLeafPlan::Denied(PromoteLeafDenial::TargetNotFound {
            target_id: target_leaf.clone(),
        });
    };

    if !matches!(target.mode(), DirectoryMode::Leaf { .. }) {
        return PromoteLeafPlan::Denied(PromoteLeafDenial::TargetNotLeaf {
            target_id: target.id().clone(),
            actual_mode: target.mode().kind_name(),
        });
    }

    let authorized = match actor {
        SenderIdentity::Boss { .. } => true,
        SenderIdentity::Manager { node_id } => tree.parent_of(target.id()) == Some(node_id),
        SenderIdentity::Peer { .. } | SenderIdentity::System { .. } => false,
    };

    if !authorized {
        return PromoteLeafPlan::Denied(PromoteLeafDenial::UnauthorizedActor);
    }

    if child_specs.is_empty() {
        return PromoteLeafPlan::Denied(PromoteLeafDenial::EmptyChildSpecs);
    }

    let promoted = match ManagedNode::new(ManagedNodeParams {
        id: target.id().clone(),
        display_name: target.display_name().clone(),
        dir: target.dir().clone(),
        mode: DirectoryMode::Manager {
            own_writable_globs: manager_own_globs,
        },
        agent: target.agent().cloned(),
        fallback_agents: target.fallback_agents().to_vec(),
        git_mode: target.git_mode(),
        watch_voice: target.watch_voice(),
        agent_sandbox: target.agent_sandbox(),
    }) {
        Ok(node) => node,
        Err(err) => {
            return PromoteLeafPlan::Denied(PromoteLeafDenial::InvalidChildNode {
                detail: err.to_string(),
            });
        }
    };

    let mut next_nodes: Vec<ManagedNode> = tree
        .nodes()
        .map(|node| {
            if node.id() == target.id() {
                promoted.clone()
            } else {
                node.clone()
            }
        })
        .collect();

    for spec in child_specs {
        let child_dir = target.dir().join_segment(&spec.dir_name);
        let child_node = match ManagedNode::new(ManagedNodeParams {
            id: spec.node_id,
            display_name: spec.display_name,
            dir: child_dir,
            mode: spec.mode,
            agent: spec.agent,
            fallback_agents: spec.fallback_agents,
            git_mode: spec.git_mode,
            watch_voice: spec.watch_voice,
            agent_sandbox: target.agent_sandbox(),
        }) {
            Ok(node) => node,
            Err(err) => {
                return PromoteLeafPlan::Denied(PromoteLeafDenial::InvalidChildNode {
                    detail: err.to_string(),
                });
            }
        };
        next_nodes.push(child_node);
    }

    match TreeTopology::build(next_nodes) {
        Ok(next_topology) => PromoteLeafPlan::Allowed { next_topology },
        Err(err) => PromoteLeafPlan::Denied(PromoteLeafDenial::InvalidTopology {
            detail: err.to_string(),
        }),
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "denial", rename_all = "snake_case")]
pub enum MergeNodeDenial {
    TargetNotFound { target_id: NodeId },
    CannotMergeRoot,
    UnauthorizedActor,
    HasManagedChildren { children: Vec<NodeId> },
    ActiveDependentsExist { dependent_ids: Vec<NodeId> },
    InvalidTopology { detail: String },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MergeNodePlan {
    Allowed {
        next_topology: TreeTopology,
        merged_node: NodeId,
        absorbed_into: NodeId,
    },
    RequiresBossApproval {
        target_node: NodeId,
        parent_node: NodeId,
    },
    Denied(MergeNodeDenial),
}

/// Plans merging a managed node back into its parent Manager.
/// Requires BOSS confirmation; parent Manager may initiate a request, BOSS executes it.
#[must_use]
pub fn plan_merge_node(
    tree: &TreeTopology,
    actor: &SenderIdentity,
    target_node: &NodeId,
) -> MergeNodePlan {
    if tree.get(target_node).is_none() {
        return MergeNodePlan::Denied(MergeNodeDenial::TargetNotFound {
            target_id: target_node.clone(),
        });
    }

    let Some(parent_id) = tree.parent_of(target_node) else {
        return MergeNodePlan::Denied(MergeNodeDenial::CannotMergeRoot);
    };

    let children = tree.children_of(target_node);
    if !children.is_empty() {
        return MergeNodePlan::Denied(MergeNodeDenial::HasManagedChildren {
            children: children.to_vec(),
        });
    }

    match actor {
        SenderIdentity::Boss { .. } => {}
        SenderIdentity::Manager { node_id } if node_id == parent_id => {
            return MergeNodePlan::RequiresBossApproval {
                target_node: target_node.clone(),
                parent_node: parent_id.clone(),
            };
        }
        SenderIdentity::Manager { .. }
        | SenderIdentity::Peer { .. }
        | SenderIdentity::System { .. } => {
            return MergeNodePlan::Denied(MergeNodeDenial::UnauthorizedActor);
        }
    }

    let dependents = tree.dependents_of(target_node);
    if !dependents.is_empty() {
        return MergeNodePlan::Denied(MergeNodeDenial::ActiveDependentsExist {
            dependent_ids: dependents,
        });
    }

    let remaining: Vec<ManagedNode> = tree
        .nodes()
        .filter(|node| node.id() != target_node)
        .cloned()
        .collect();

    match TreeTopology::build(remaining) {
        Ok(next_topology) => MergeNodePlan::Allowed {
            next_topology,
            merged_node: target_node.clone(),
            absorbed_into: parent_id.clone(),
        },
        Err(err) => MergeNodePlan::Denied(MergeNodeDenial::InvalidTopology {
            detail: err.to_string(),
        }),
    }
}
