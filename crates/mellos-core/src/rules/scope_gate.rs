use serde::Serialize;

use crate::data::node::NodeId;
use crate::data::paths::{PathError, RelFilePath};
use crate::data::thought::NodeGateState;
use crate::data::timestamp::TimestampMs;
use crate::data::tree::TreeTopology;
use crate::data::waiver::{Waiver, WaiverId};
use crate::rules::path_ownership::{WriteAccessDecision, evaluate_write_access, resolve_owner};

/// Represents a source file importing, including, or referencing another repository path.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct FileReference {
    pub source_file: RelFilePath,
    pub referenced_path: RelFilePath,
}

/// One repository path reported as changed since a session's base commit.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ChangedPath {
    File(RelFilePath),
    Protected { raw: String, error: PathError },
}

impl ChangedPath {
    #[must_use]
    pub fn classify(raw: &str) -> Self {
        match RelFilePath::parse(raw) {
            Ok(file) => Self::File(file),
            Err(error) => Self::Protected {
                raw: raw.to_owned(),
                error,
            },
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "violation", rename_all = "snake_case")]
pub enum ScopeViolation {
    WriteDenied {
        file: RelFilePath,
        decision: WriteAccessDecision,
    },
    ProtectedPathChanged {
        path: String,
        reason: String,
    },
    SandboxReferenceForbidden {
        source_node: NodeId,
        source_file: RelFilePath,
        referenced_sandbox: NodeId,
        referenced_path: RelFilePath,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "outcome", rename_all = "snake_case")]
pub enum ScopeGateOutcome {
    Passed {
        verified_files: usize,
        waived_files: Vec<(RelFilePath, WaiverId)>,
    },
    Blocked {
        violations: Vec<ScopeViolation>,
    },
}

impl ScopeGateOutcome {
    #[must_use]
    pub const fn is_passed(&self) -> bool {
        matches!(self, Self::Passed { .. })
    }
}

/// Evaluates whether every path changed since the actor's base commit lies within its write scope.
/// Governance metadata and any path that is not an ordinary repository file always block.
#[must_use]
pub fn evaluate_scope_gate(
    tree: &TreeTopology,
    actor: &NodeId,
    changed_paths: &[ChangedPath],
    gate_state: &NodeGateState,
    waivers: &[Waiver],
    now: TimestampMs,
) -> ScopeGateOutcome {
    let mut violations = Vec::new();
    let mut waived_files = Vec::new();

    for changed in changed_paths {
        let file = match changed {
            ChangedPath::File(file) => file,
            ChangedPath::Protected { raw, error } => {
                violations.push(ScopeViolation::ProtectedPathChanged {
                    path: raw.clone(),
                    reason: error.to_string(),
                });
                continue;
            }
        };
        let decision = evaluate_write_access(tree, actor, file, gate_state, waivers, now);
        match decision {
            WriteAccessDecision::Allowed => {}
            WriteAccessDecision::AllowedByWaiver { waiver_id } => {
                waived_files.push((file.clone(), waiver_id));
            }
            denied => {
                violations.push(ScopeViolation::WriteDenied {
                    file: file.clone(),
                    decision: denied,
                });
            }
        }
    }

    if violations.is_empty() {
        ScopeGateOutcome::Passed {
            verified_files: changed_paths.len(),
            waived_files,
        }
    } else {
        ScopeGateOutcome::Blocked { violations }
    }
}

/// Checks code references to guarantee that formal (non-Sandbox) nodes NEVER reference Sandbox paths.
#[must_use]
pub fn evaluate_sandbox_references(
    tree: &TreeTopology,
    references: &[FileReference],
) -> Vec<ScopeViolation> {
    let mut violations = Vec::new();

    for reference in references {
        let source_owner = resolve_owner(tree, &reference.source_file);
        let target_owner = resolve_owner(tree, &reference.referenced_path);

        let source_node = tree
            .get(&source_owner.owner_id)
            .expect("resolved owner always exists");
        let target_node = tree
            .get(&target_owner.owner_id)
            .expect("resolved owner always exists");

        if !source_node.mode().is_sandbox() && target_node.mode().is_sandbox() {
            violations.push(ScopeViolation::SandboxReferenceForbidden {
                source_node: source_node.id().clone(),
                source_file: reference.source_file.clone(),
                referenced_sandbox: target_node.id().clone(),
                referenced_path: reference.referenced_path.clone(),
            });
        }
    }

    violations
}

/// Combined Scope Gate checking both write-scope boundaries and sandbox reference isolation.
#[must_use]
pub fn evaluate_full_scope_gate(
    tree: &TreeTopology,
    actor: &NodeId,
    changed_paths: &[ChangedPath],
    references: &[FileReference],
    gate_state: &NodeGateState,
    waivers: &[Waiver],
    now: TimestampMs,
) -> ScopeGateOutcome {
    let mut violations = Vec::new();
    let mut waived_files = Vec::new();

    match evaluate_scope_gate(tree, actor, changed_paths, gate_state, waivers, now) {
        ScopeGateOutcome::Passed {
            waived_files: wf, ..
        } => {
            waived_files = wf;
        }
        ScopeGateOutcome::Blocked { violations: v } => {
            violations.extend(v);
        }
    }

    violations.extend(evaluate_sandbox_references(tree, references));

    if violations.is_empty() {
        ScopeGateOutcome::Passed {
            verified_files: changed_paths.len(),
            waived_files,
        }
    } else {
        ScopeGateOutcome::Blocked { violations }
    }
}
