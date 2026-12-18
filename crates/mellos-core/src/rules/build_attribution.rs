use serde::Serialize;

use crate::data::node::{DirectoryMode, NodeId};
use crate::data::paths::RelFilePath;
use crate::data::text::NonEmptyText;
use crate::data::tree::TreeTopology;
use crate::rules::path_ownership::resolve_owner;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum DiagnosticSeverity {
    Error,
    Warning,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct BuildDiagnostic {
    pub file: RelFilePath,
    pub line: Option<u32>,
    pub column: Option<u32>,
    pub severity: DiagnosticSeverity,
    pub message: NonEmptyText,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "attribution", rename_all = "snake_case")]
pub enum DiagnosticAttribution {
    SelfError,
    ContractBreakage { contract_node: NodeId },
    CrossNodeBreakage { owner_node: NodeId },
    SandboxLeak { sandbox_node: NodeId },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct AttributedDiagnostic {
    pub diagnostic: BuildDiagnostic,
    pub owner_node: NodeId,
    pub attribution: DiagnosticAttribution,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct BuildAttributionReport {
    pub acting_node: NodeId,
    pub self_errors: Vec<AttributedDiagnostic>,
    pub contract_breakages: Vec<AttributedDiagnostic>,
    pub cross_node_breakages: Vec<AttributedDiagnostic>,
    pub sandbox_leaks: Vec<AttributedDiagnostic>,
}

impl BuildAttributionReport {
    #[must_use]
    pub fn has_cross_node_impact(&self) -> bool {
        !self.contract_breakages.is_empty()
            || !self.cross_node_breakages.is_empty()
            || !self.sandbox_leaks.is_empty()
    }

    #[must_use]
    pub fn total_diagnostics(&self) -> usize {
        self.self_errors.len()
            + self.contract_breakages.len()
            + self.cross_node_breakages.len()
            + self.sandbox_leaks.len()
    }

    #[must_use]
    pub fn affected_external_nodes(&self) -> Vec<NodeId> {
        let mut nodes = Vec::new();
        for item in self
            .contract_breakages
            .iter()
            .chain(self.cross_node_breakages.iter())
            .chain(self.sandbox_leaks.iter())
        {
            if !nodes.contains(&item.owner_node) {
                nodes.push(item.owner_node.clone());
            }
        }
        nodes.sort();
        nodes
    }
}

/// Maps compiler/test diagnostics to their owning managed nodes via `resolve_owner` to distinguish
/// self-contained errors from cross-node and contract breakages.
#[must_use]
pub fn attribute_build_errors(
    tree: &TreeTopology,
    acting_node: &NodeId,
    diagnostics: &[BuildDiagnostic],
) -> BuildAttributionReport {
    let mut self_errors = Vec::new();
    let mut contract_breakages = Vec::new();
    let mut cross_node_breakages = Vec::new();
    let mut sandbox_leaks = Vec::new();

    for diag in diagnostics {
        let resolved = resolve_owner(tree, &diag.file);
        let owner = tree
            .get(&resolved.owner_id)
            .expect("resolved owner always exists");

        if owner.id() == acting_node {
            self_errors.push(AttributedDiagnostic {
                diagnostic: diag.clone(),
                owner_node: owner.id().clone(),
                attribution: DiagnosticAttribution::SelfError,
            });
            continue;
        }

        match owner.mode() {
            DirectoryMode::Contract { .. } => {
                contract_breakages.push(AttributedDiagnostic {
                    diagnostic: diag.clone(),
                    owner_node: owner.id().clone(),
                    attribution: DiagnosticAttribution::ContractBreakage {
                        contract_node: owner.id().clone(),
                    },
                });
            }
            DirectoryMode::Sandbox { .. } => {
                sandbox_leaks.push(AttributedDiagnostic {
                    diagnostic: diag.clone(),
                    owner_node: owner.id().clone(),
                    attribution: DiagnosticAttribution::SandboxLeak {
                        sandbox_node: owner.id().clone(),
                    },
                });
            }
            DirectoryMode::Manager { .. } | DirectoryMode::Leaf { .. } | DirectoryMode::Frozen => {
                cross_node_breakages.push(AttributedDiagnostic {
                    diagnostic: diag.clone(),
                    owner_node: owner.id().clone(),
                    attribution: DiagnosticAttribution::CrossNodeBreakage {
                        owner_node: owner.id().clone(),
                    },
                });
            }
        }
    }

    BuildAttributionReport {
        acting_node: acting_node.clone(),
        self_errors,
        contract_breakages,
        cross_node_breakages,
        sandbox_leaks,
    }
}
