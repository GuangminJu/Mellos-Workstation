use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use mellos_core::data::node::{GitMode, NodeId};
use mellos_core::data::paths::{RelDirPath, RelFilePath, RepoRoot};
use mellos_core::data::text::NonEmptyText;
use mellos_core::data::thought::NodeGateState;
use mellos_core::data::timestamp::TimestampMs;
use mellos_core::data::tree::TreeTopology;
use mellos_core::data::waiver::Waiver;
use mellos_core::rules::path_ownership::{WriteAccessDecision, evaluate_write_access, resolve_owner};
use mellos_core::rules::scope_gate::{
    ChangedPath, FileReference, ScopeGateOutcome, ScopeViolation, evaluate_full_scope_gate,
};
use mellos_metrics::cpp_plugin::audit_cpp_includes;
use mellos_store::timeline::TimelineRepository;
use mellos_store::workspaces::WorkspaceId;
use sha2::{Digest, Sha256};

use crate::api_error::{ApiError, ApiErrorCode};
use crate::dto::effective_git_mode;
use crate::git_ops::{
    head_commit_full, pending_changes, resolve_node_git_root, working_tree_dirty_paths,
};
use crate::metrics_collector::is_cpp_source_file;
use crate::orchestrator::Orchestrator;

/// Everything the Scope Gate needs about one node, read under the workspace lock.
pub(crate) struct ScopeGateInputs {
    pub branch: NonEmptyText,
    pub git_root: RepoRoot,
    pub node_dir: RelDirPath,
    pub tree: TreeTopology,
    pub gate_state: NodeGateState,
    pub waivers: Vec<Waiver>,
    pub is_single_worktree: bool,
    pub baseline_external_digests: BTreeMap<String, Option<[u8; 32]>>,
    pub live_leaf_siblings: BTreeSet<NodeId>,
    base_commit: Option<NonEmptyText>,
}

/// The gate's judgement of every change a node made since its session base.
pub(crate) struct ScopeGateReport {
    pub changed_paths: Vec<String>,
    /// Files a gate commit would record now; empty when nothing is uncommitted.
    pub commit_files: Vec<RelFilePath>,
    pub violating_paths: Vec<String>,
    pub sandbox_violations: Vec<String>,
    /// Uncommitted files in `single_worktree` owned by another currently-live Leaf sibling
    /// (left untouched for that sibling's own Scope Gate and excluded from `commit_files`).
    pub concurrent_sibling_paths: Vec<String>,
}

impl ScopeGateReport {
    #[must_use]
    pub fn passed(&self) -> bool {
        self.violating_paths.is_empty() && self.sandbox_violations.is_empty()
    }
}

/// Computes the exact SHA-256 content digest of `root/rel_path`, or `None` if absent/deleted.
#[must_use]
pub(crate) fn file_content_sha256(root: &Path, rel_path: &str) -> Option<[u8; 32]> {
    let bytes = std::fs::read(root.join(rel_path)).ok()?;
    let mut hasher = Sha256::new();
    hasher.update(&bytes);
    Some(hasher.finalize().into())
}

/// Captures exact SHA-256 digests of every currently dirty/untracked file outside `node_id`'s
/// write scope in `single_worktree` mode (returns empty map in `per_node_worktree` mode).
pub(crate) fn snapshot_baseline_external_digests(
    git_root: &RepoRoot,
    tree: &TreeTopology,
    node_id: &NodeId,
    eff_git: GitMode,
    now: TimestampMs,
) -> Result<BTreeMap<String, Option<[u8; 32]>>, ApiError> {
    if eff_git == GitMode::PerNodeWorktree {
        return Ok(BTreeMap::new());
    }
    let dirty = working_tree_dirty_paths(git_root)
        .map_err(|err| ApiError::internal(format!("cannot snapshot baseline dirty paths: {err}")))?;
    let root_path = PathBuf::from(git_root.as_str());
    let mut digests = BTreeMap::new();
    for raw_path in dirty {
        let is_external = match ChangedPath::classify(&raw_path) {
            ChangedPath::Protected { .. } => true,
            ChangedPath::File(ref rel) => !matches!(
                evaluate_write_access(tree, node_id, rel, &NodeGateState::Open, &[], now),
                WriteAccessDecision::Allowed
            ),
        };
        if is_external {
            let digest = file_content_sha256(&root_path, &raw_path);
            digests.insert(raw_path, digest);
        }
    }
    Ok(digests)
}

struct FilteredPendingPaths {
    gate: Vec<String>,
    commit: Vec<String>,
    concurrent_siblings: Vec<String>,
}

fn filter_single_worktree_pending(
    root_path: &Path,
    node_id: &NodeId,
    inputs: &ScopeGateInputs,
    committed_paths: &[String],
    gate_paths: &[String],
    commit_paths: &[String],
) -> FilteredPendingPaths {
    if !inputs.is_single_worktree {
        return FilteredPendingPaths {
            gate: gate_paths.to_vec(),
            commit: commit_paths.to_vec(),
            concurrent_siblings: Vec::new(),
        };
    }

    let committed_set: BTreeSet<&str> = committed_paths.iter().map(String::as_str).collect();
    let commit_set: BTreeSet<&str> = commit_paths.iter().map(String::as_str).collect();
    let mut filtered_gate = Vec::new();
    let mut filtered_commit = Vec::new();
    let mut concurrent_siblings = Vec::new();

    for path in gate_paths {
        // Any path touched in a non-gate commit is ALWAYS judged (never exempted).
        if committed_set.contains(path.as_str()) {
            filtered_gate.push(path.clone());
            if commit_set.contains(path.as_str()) {
                filtered_commit.push(path.clone());
            }
            continue;
        }

        // Unchanged pre-existing dirty/untracked external edit (e.g. BOSS hand edits).
        if let Some(baseline_digest) = inputs.baseline_external_digests.get(path)
            && file_content_sha256(root_path, path) == *baseline_digest
        {
            continue;
        }

        // Uncommitted ordinary file belonging to another currently-live Leaf sibling.
        if let Ok(rel_file) = RelFilePath::parse(path) {
            let owner_id = resolve_owner(&inputs.tree, &rel_file).owner_id;
            if owner_id != *node_id && inputs.live_leaf_siblings.contains(&owner_id) {
                concurrent_siblings.push(path.clone());
                continue;
            }
        }

        filtered_gate.push(path.clone());
        if commit_set.contains(path.as_str()) {
            filtered_commit.push(path.clone());
        }
    }

    FilteredPendingPaths {
        gate: filtered_gate,
        commit: filtered_commit,
        concurrent_siblings,
    }
}

fn build_scope_gate_report(
    filtered: FilteredPendingPaths,
    outcome: ScopeGateOutcome,
) -> Result<ScopeGateReport, ApiError> {
    let mut report = ScopeGateReport {
        changed_paths: filtered.gate,
        commit_files: Vec::new(),
        violating_paths: Vec::new(),
        sandbox_violations: Vec::new(),
        concurrent_sibling_paths: filtered.concurrent_siblings,
    };
    match outcome {
        ScopeGateOutcome::Passed { .. } => {
            report.commit_files = filtered
                .commit
                .iter()
                .map(|p| {
                    RelFilePath::parse(p).map_err(|err| {
                        ApiError::internal(format!("gate passed a path it cannot commit '{p}': {err}"))
                    })
                })
                .collect::<Result<_, _>>()?;
        }
        ScopeGateOutcome::Blocked { violations } => {
            for violation in violations {
                match violation {
                    ScopeViolation::WriteDenied { file, .. } => {
                        report.violating_paths.push(file.as_str().to_owned());
                    }
                    ScopeViolation::ProtectedPathChanged { path, reason } => {
                        report.violating_paths.push(format!("{path} ({reason})"));
                    }
                    ScopeViolation::SandboxReferenceForbidden {
                        source_file,
                        referenced_path,
                        ..
                    } => {
                        report.sandbox_violations.push(format!(
                            "{} -> {}",
                            source_file.as_str(),
                            referenced_path.as_str()
                        ));
                    }
                }
            }
        }
    }
    Ok(report)
}

impl Orchestrator {
    pub(crate) fn snapshot_scope_gate_inputs(
        &self,
        workspace_id: &WorkspaceId,
        node_id: &NodeId,
        now: TimestampMs,
    ) -> Result<ScopeGateInputs, ApiError> {
        self.with_workspace(workspace_id, |ws| {
            let node = ws.config.topology.get(node_id).ok_or_else(|| {
                ApiError::not_found(ApiErrorCode::NodeNotFound, format!("node '{node_id}' not found"))
            })?;
            let eff_git = effective_git_mode(node, &ws.config.project);
            let git_root = resolve_node_git_root(
                &ws.repo_root,
                &self.paths.worktrees_dir,
                workspace_id,
                &ws.branch,
                node_id,
                eff_git,
            )
            .map_err(|err| ApiError::internal(format!("cannot locate node git root: {err}")))?;
            let live = ws.nodes_runtime.get(node_id);
            let gate_state = crate::orchestrator::effective_gate_state(
                ws.emergency_brake_active,
                ws.emergency_brake_reason.as_ref(),
                live.map_or(&NodeGateState::Open, |l| &l.gate_state),
            );
            let live_leaf_siblings: BTreeSet<NodeId> = ws
                .nodes_runtime
                .iter()
                .filter(|(other_id, other_live)| {
                    *other_id != node_id
                        && other_live.active_pty_id.is_some()
                        && ws
                            .config
                            .topology
                            .get(other_id)
                            .is_some_and(|n| n.mode().is_leaf())
                })
                .map(|(other_id, _)| other_id.clone())
                .collect();
            Ok(ScopeGateInputs {
                branch: ws.branch.clone(),
                git_root,
                node_dir: node.dir().clone(),
                tree: ws.config.topology.clone(),
                gate_state,
                waivers: self.collect_active_waivers(ws, now)?,
                is_single_worktree: eff_git != GitMode::PerNodeWorktree,
                baseline_external_digests: live
                    .map(|l| l.baseline_external_digests.clone())
                    .unwrap_or_default(),
                live_leaf_siblings,
                base_commit: live.and_then(|l| l.base_commit.clone()),
            })
        })
    }

    /// Judges every change the node made since its session base: commits the gate did not
    /// create, the staged and unstaged tree, and untracked files. Any git failure is an error.
    pub(crate) fn run_scope_gate(
        &self,
        workspace_id: &WorkspaceId,
        node_id: &NodeId,
        inputs: &ScopeGateInputs,
        now: TimestampMs,
    ) -> Result<ScopeGateReport, ApiError> {
        let git_failed = |err| ApiError::internal(format!("Scope Gate cannot read git state: {err}"));
        let base = match &inputs.base_commit {
            Some(base) => base.clone(),
            None => head_commit_full(&inputs.git_root).map_err(git_failed)?,
        };
        let gate_commits: BTreeSet<String> = {
            let conn = self
                .store
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            TimelineRepository::new(conn.conn())
                .list_gate_commits(workspace_id)?
                .into_iter()
                .map(|h| h.as_str().to_owned())
                .collect()
        };
        let pending = pending_changes(&inputs.git_root, &base, &gate_commits).map_err(git_failed)?;
        let root_path = PathBuf::from(inputs.git_root.as_str());
        let filtered = filter_single_worktree_pending(
            &root_path,
            node_id,
            inputs,
            &pending.committed_paths,
            &pending.gate_paths,
            &pending.commit_paths,
        );

        let changed: Vec<ChangedPath> = filtered
            .gate
            .iter()
            .map(|p| ChangedPath::classify(p))
            .collect();
        let existing_cpp: Vec<RelFilePath> = changed
            .iter()
            .filter_map(|c| match c {
                ChangedPath::File(f) if is_cpp_source_file(f) && root_path.join(f.as_str()).is_file() => {
                    Some(f.clone())
                }
                _ => None,
            })
            .collect();
        let audit = audit_cpp_includes(&root_path, &inputs.tree, &existing_cpp, &[])
            .map_err(|err| ApiError::internal(format!("include audit failed: {err}")))?;
        let refs: Vec<FileReference> = audit
            .sandbox_violations
            .iter()
            .map(|sv| FileReference {
                source_file: sv.source_file.clone(),
                referenced_path: sv.referenced_path.clone(),
            })
            .collect();

        let outcome = evaluate_full_scope_gate(
            &inputs.tree,
            node_id,
            &changed,
            &refs,
            &inputs.gate_state,
            &inputs.waivers,
            now,
        );
        build_scope_gate_report(filtered, outcome)
    }

    /// Moves the node's base to a commit the gate just created and refreshes its `single_worktree`
    /// external dirty-file digest baseline so later gates start cleanly from this point.
    pub(crate) fn advance_scope_gate_base(
        &self,
        workspace_id: &WorkspaceId,
        node_id: &NodeId,
        gate_commit: &NonEmptyText,
        now: TimestampMs,
    ) -> Result<(), ApiError> {
        let (git_root, tree, eff_git) = self.with_workspace(workspace_id, |ws| {
            let node = ws.config.topology.get(node_id).ok_or_else(|| {
                ApiError::not_found(ApiErrorCode::NodeNotFound, format!("node '{node_id}' not found"))
            })?;
            let eff_git = effective_git_mode(node, &ws.config.project);
            let git_root = resolve_node_git_root(
                &ws.repo_root,
                &self.paths.worktrees_dir,
                workspace_id,
                &ws.branch,
                node_id,
                eff_git,
            )
            .map_err(|err| ApiError::internal(format!("cannot locate node git root: {err}")))?;
            Ok((git_root, ws.config.topology.clone(), eff_git))
        })?;
        let refreshed_digests =
            snapshot_baseline_external_digests(&git_root, &tree, node_id, eff_git, now)?;

        self.with_workspace_mut(workspace_id, |ws| {
            let Some(live) = ws.nodes_runtime.get_mut(node_id) else {
                return Ok(());
            };
            live.base_commit = Some(gate_commit.clone());
            live.baseline_external_digests = refreshed_digests;
            self.persist_node_session(ws, node_id, now)
        })
    }

    /// Counts a Scope Gate rejection as a boundary block of `node_id` and announces it.
    pub(crate) fn record_scope_gate_rejection(
        &self,
        workspace_id: &WorkspaceId,
        node_id: &NodeId,
        report: &ScopeGateReport,
        now: TimestampMs,
    ) -> Result<(), ApiError> {
        self.with_workspace_mut(workspace_id, |ws| {
            *ws.boundary_blocks_count.entry(node_id.clone()).or_insert(0) += 1;
            let Some(node) = ws.config.topology.get(node_id) else {
                return Ok(());
            };
            let display_name = node.display_name().clone();
            let first = report
                .violating_paths
                .first()
                .or_else(|| report.sandbox_violations.first())
                .map_or("", String::as_str);
            let summary = NonEmptyText::parse(&format!(
                "Scope Gate rejected {} path(s), first: {first}",
                report.violating_paths.len() + report.sandbox_violations.len()
            ))
            .expect("non-empty literal");
            let event = mellos_core::rules::voice_policy::VoiceEvent::BoundaryViolation {
                node_id: node_id.clone(),
                display_name,
                summary,
            };
            self.trigger_voice_event(ws, &event, now);
            Ok(())
        })
    }
}
