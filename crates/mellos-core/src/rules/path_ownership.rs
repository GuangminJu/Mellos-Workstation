use std::collections::BTreeSet;

use serde::Serialize;

use crate::data::node::{ContractApprover, DirectoryMode, NodeId};
use crate::data::paths::{RelDirPath, RelFilePath};
use crate::data::text::NonEmptyText;
use crate::data::thought::{NodeGateState, ThoughtId};
use crate::data::timestamp::TimestampMs;
use crate::data::tree::TreeTopology;
use crate::data::waiver::{Waiver, WaiverId};

/// Result of walking up from a file path to its owning managed directory node.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct FileOwnerResolution {
    pub owner_id: NodeId,
    pub owner_dir: RelDirPath,
    pub file: RelFilePath,
}

/// Result of walking up from any directory path (e.g. right-click target) to its owning node.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct DirOwnerResolution {
    pub owner_id: NodeId,
    pub owner_dir: RelDirPath,
    pub clicked_dir: RelDirPath,
}

/// Walks up from `rel_dir` to the nearest managed directory node in `tree`.
/// Always succeeds because `TreeTopology` guarantees a root `Manager` at `RelDirPath::root()`.
#[must_use]
pub fn resolve_dir_owner(tree: &TreeTopology, rel_dir: &RelDirPath) -> DirOwnerResolution {
    if let Some(node) = tree.get_by_dir(rel_dir) {
        return DirOwnerResolution {
            owner_id: node.id().clone(),
            owner_dir: node.dir().clone(),
            clicked_dir: rel_dir.clone(),
        };
    }

    for ancestor in rel_dir.ancestors_to_root() {
        if let Some(node) = tree.get_by_dir(&ancestor) {
            return DirOwnerResolution {
                owner_id: node.id().clone(),
                owner_dir: node.dir().clone(),
                clicked_dir: rel_dir.clone(),
            };
        }
    }

    let root = tree.root();
    DirOwnerResolution {
        owner_id: root.id().clone(),
        owner_dir: root.dir().clone(),
        clicked_dir: rel_dir.clone(),
    }
}

/// Walks up from `rel_path`'s parent directory to its owning managed node.
#[must_use]
pub fn resolve_owner(tree: &TreeTopology, rel_path: &RelFilePath) -> FileOwnerResolution {
    let dir_owner = resolve_dir_owner(tree, &rel_path.parent_dir());
    FileOwnerResolution {
        owner_id: dir_owner.owner_id,
        owner_dir: dir_owner.owner_dir,
        file: rel_path.clone(),
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "decision", rename_all = "snake_case")]
pub enum WriteAccessDecision {
    Allowed,
    AllowedByWaiver {
        waiver_id: WaiverId,
    },
    DeniedSoftPaused {
        thought_id: ThoughtId,
        reason: NonEmptyText,
    },
    DeniedEmergencyPaused,
    DeniedActorNotFound,
    DeniedFrozenActor,
    DeniedTargetFrozen {
        target_owner: NodeId,
    },
    DeniedManagerCannotWriteChildSubtree {
        child_owner: NodeId,
    },
    DeniedManagerOutsideOwnWritableGlobs,
    DeniedLeafOutsideOwnSubtree {
        target_owner: NodeId,
    },
    DeniedOutsideOwnSubtree {
        target_owner: NodeId,
    },
    DeniedContractRequiresApproval {
        contract_node: NodeId,
        approver: ContractApprover,
    },
    DeniedFormalNodeCannotTouchSandbox {
        sandbox_node: NodeId,
    },
    DeniedSandboxCannotTouchFormalNode {
        target_owner: NodeId,
    },
    DeniedSandboxExpired {
        expired_at: TimestampMs,
    },
}

impl WriteAccessDecision {
    #[must_use]
    pub const fn is_allowed(&self) -> bool {
        matches!(self, Self::Allowed | Self::AllowedByWaiver { .. })
    }
}

fn find_covering_waiver(
    waivers: &[Waiver],
    actor: &NodeId,
    target: &RelFilePath,
    now: TimestampMs,
) -> Option<WaiverId> {
    waivers
        .iter()
        .find(|waiver| waiver.covers_file(actor, target, now))
        .map(|waiver| waiver.id().clone())
}

fn evaluate_formal_actor_write(
    tree: &TreeTopology,
    actor_node: &crate::data::node::ManagedNode,
    target_owner_node: &crate::data::node::ManagedNode,
    target: &RelFilePath,
    waivers: &[Waiver],
    now: TimestampMs,
) -> WriteAccessDecision {
    match actor_node.mode() {
        DirectoryMode::Manager { own_writable_globs } => {
            if target_owner_node.id() != actor_node.id() {
                if let Some(waiver_id) = find_covering_waiver(waivers, actor_node.id(), target, now)
                {
                    return WriteAccessDecision::AllowedByWaiver { waiver_id };
                }
                if tree.is_ancestor_of(actor_node.id(), target_owner_node.id()) {
                    return WriteAccessDecision::DeniedManagerCannotWriteChildSubtree {
                        child_owner: target_owner_node.id().clone(),
                    };
                }
                return WriteAccessDecision::DeniedOutsideOwnSubtree {
                    target_owner: target_owner_node.id().clone(),
                };
            }

            if own_writable_globs
                .iter()
                .any(|glob| glob.matches_under_dir(actor_node.dir(), target))
            {
                return WriteAccessDecision::Allowed;
            }

            if let Some(waiver_id) = find_covering_waiver(waivers, actor_node.id(), target, now) {
                return WriteAccessDecision::AllowedByWaiver { waiver_id };
            }

            WriteAccessDecision::DeniedManagerOutsideOwnWritableGlobs
        }
        DirectoryMode::Leaf { .. } => {
            if target_owner_node.id() == actor_node.id() {
                return WriteAccessDecision::Allowed;
            }
            if let Some(waiver_id) = find_covering_waiver(waivers, actor_node.id(), target, now) {
                return WriteAccessDecision::AllowedByWaiver { waiver_id };
            }
            WriteAccessDecision::DeniedLeafOutsideOwnSubtree {
                target_owner: target_owner_node.id().clone(),
            }
        }
        DirectoryMode::Contract { .. } => {
            if let Some(waiver_id) = find_covering_waiver(waivers, actor_node.id(), target, now) {
                return WriteAccessDecision::AllowedByWaiver { waiver_id };
            }
            WriteAccessDecision::DeniedOutsideOwnSubtree {
                target_owner: target_owner_node.id().clone(),
            }
        }
        DirectoryMode::Frozen | DirectoryMode::Sandbox { .. } => {
            unreachable!("frozen and sandbox actors are handled before target dispatch")
        }
    }
}

/// Pure write-access rule engine checking Soft-Pause, Emergency Brake, Sandbox isolation,
/// Manager non-invasion of child subtrees, Leaf subtree ownership, Contract approval, and Waivers.
#[must_use]
pub fn evaluate_write_access(
    tree: &TreeTopology,
    actor: &NodeId,
    target: &RelFilePath,
    gate_state: &NodeGateState,
    waivers: &[Waiver],
    now: TimestampMs,
) -> WriteAccessDecision {
    match gate_state {
        NodeGateState::EmergencyBrake { .. } => return WriteAccessDecision::DeniedEmergencyPaused,
        NodeGateState::SoftPaused { thought_id, reason } => {
            return WriteAccessDecision::DeniedSoftPaused {
                thought_id: thought_id.clone(),
                reason: reason.clone(),
            };
        }
        NodeGateState::Open => {}
    }

    let Some(actor_node) = tree.get(actor) else {
        return WriteAccessDecision::DeniedActorNotFound;
    };

    if actor_node.mode().is_frozen() {
        return WriteAccessDecision::DeniedFrozenActor;
    }

    if let DirectoryMode::Sandbox {
        expires_at: Some(exp),
    } = actor_node.mode()
        && exp.is_expired_at(now)
    {
        return WriteAccessDecision::DeniedSandboxExpired { expired_at: *exp };
    }

    let resolution = resolve_owner(tree, target);
    let target_owner_node = tree
        .get(&resolution.owner_id)
        .expect("resolved owner always exists in topology");

    // Hard Sandbox isolation (strictly non-waivable).
    if actor_node.mode().is_sandbox() {
        return if target_owner_node.id() == actor_node.id() {
            WriteAccessDecision::Allowed
        } else {
            WriteAccessDecision::DeniedSandboxCannotTouchFormalNode {
                target_owner: target_owner_node.id().clone(),
            }
        };
    }

    if target_owner_node.mode().is_sandbox() {
        return WriteAccessDecision::DeniedFormalNodeCannotTouchSandbox {
            sandbox_node: target_owner_node.id().clone(),
        };
    }

    if target_owner_node.mode().is_frozen() {
        if let Some(waiver_id) = find_covering_waiver(waivers, actor, target, now) {
            return WriteAccessDecision::AllowedByWaiver { waiver_id };
        }
        return WriteAccessDecision::DeniedTargetFrozen {
            target_owner: target_owner_node.id().clone(),
        };
    }

    if let DirectoryMode::Contract { approver, .. } = target_owner_node.mode() {
        if let Some(waiver_id) = find_covering_waiver(waivers, actor, target, now) {
            return WriteAccessDecision::AllowedByWaiver { waiver_id };
        }
        return WriteAccessDecision::DeniedContractRequiresApproval {
            contract_node: target_owner_node.id().clone(),
            approver: *approver,
        };
    }

    evaluate_formal_actor_write(tree, actor_node, target_owner_node, target, waivers, now)
}

/// Computes the minimal Git cone sparse-checkout directory list for a `per_node_worktree` node.
///
/// Returns `None` when the node is the repository root (requiring a full checkout).
/// For any non-root node, returns its own directory plus the directories of its declared
/// `allowed_deps` (when `Leaf`), sorted deterministically. In Git `--cone` mode, root-level build
/// manifests (`CMakeLists.txt`, `Cargo.toml`, `*.uproject`) and intermediate parent files are
/// materialized automatically without checking out unrelated subtrees (`Content/`, `ThirdParty/`,
/// or sibling modules).
#[must_use]
pub fn compute_worktree_sparse_dirs(
    tree: &TreeTopology,
    node_id: &NodeId,
) -> Option<Vec<RelDirPath>> {
    let node = tree.get(node_id)?;
    if node.dir().is_root() {
        return None;
    }

    let mut dirs = BTreeSet::new();
    dirs.insert(node.dir().clone());

    if let DirectoryMode::Leaf { allowed_deps, .. } = node.mode() {
        for dep_id in allowed_deps {
            if let Some(dep_node) = tree.get(dep_id)
                && !dep_node.dir().is_root()
            {
                dirs.insert(dep_node.dir().clone());
            }
        }
    }

    Some(dirs.into_iter().collect())
}
