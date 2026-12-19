//! Safe, serialized merge-back of isolated `per_node_worktree` commits into the workspace's
//! primary branch without silently stashing or overwriting BOSS edits.

use std::collections::BTreeSet;
use std::path::PathBuf;

use mellos_core::data::node::{GitMode, NodeId};
use mellos_core::data::paths::{RelFilePath, RepoRoot};
use mellos_core::data::text::NonEmptyText;
use mellos_core::data::thought::{
    NodeGateState, Thought, ThoughtCategory, ThoughtId, ThoughtLevel, ThoughtParams, ThoughtStatus,
};
use mellos_core::data::timestamp::TimestampMs;
use mellos_core::data::tree::TreeTopology;
use mellos_core::data::waiver::Waiver;
use mellos_store::timeline::{
    DecisionTimelineEntry, TimelineEntryId, TimelineEventKind, TimelineRepository,
};
use mellos_store::workspaces::WorkspaceId;
use serde::Serialize;
use serde_json::json;

use crate::api_error::{ApiError, ApiErrorCode};
use crate::dto::{TimelineEntryDto, effective_git_mode};
use crate::events::ServerEvent;
use crate::git_ops::{
    CherryPickOutcome, cherry_pick_commits, commit_touched_paths, commits_between,
    detect_current_branch, fast_forward_to, head_commit_full, is_ancestor, node_worktree_branch,
    resolve_node_git_root, staged_paths, sync_clean_worktree_branch, working_tree_dirty_paths,
};
use crate::id_gen::{generate_prefixed_id, now_timestamp_ms};
use crate::orchestrator::{Orchestrator, effective_gate_state};
use crate::scope_gate_run::evaluate_paths_against_scope_gate;

#[derive(Debug, Clone, Serialize)]
pub struct WorktreeMergeResponse {
    pub node_id: NodeId,
    pub main_branch: String,
    pub worktree_branch: String,
    /// `"up_to_date" | "merged" | "main_dirty_blocked" | "conflict"`
    pub status: &'static str,
    /// `"fast_forward" | "cherry_pick" | null`
    pub strategy: Option<&'static str>,
    pub previous_main_head: Option<String>,
    pub new_main_head: Option<String>,
    pub merged_commits: Vec<String>,
    pub merged_files: Vec<String>,
    pub blocking_paths: Vec<String>,
    pub conflict_paths: Vec<String>,
    pub conflict_thought_id: Option<ThoughtId>,
    pub timeline_entry_id: Option<String>,
    pub message: String,
}

struct MergeSnapshot {
    main_root: RepoRoot,
    wt_root: RepoRoot,
    branch: NonEmptyText,
    wt_branch: String,
    tree: TreeTopology,
    gate_state: NodeGateState,
    waivers: Vec<Waiver>,
}

enum MainIntegrationOutcome {
    Merged {
        strategy: &'static str,
        new_main_head: NonEmptyText,
    },
    MainDirtyBlocked {
        blocking_paths: Vec<String>,
        reason: String,
    },
    Conflict {
        conflict_paths: Vec<String>,
    },
}

impl Orchestrator {
    /// Serializes and safely integrates committed `per_node_worktree` changes back onto the
    /// workspace's main branch. Never silently stashes or overwrites BOSS edits, and immediately
    /// aborts + raises a Red `Thought` if a cherry-pick conflict occurs.
    pub fn merge_node_worktree(
        &self,
        workspace_id: &WorkspaceId,
        node_id: &NodeId,
    ) -> Result<WorktreeMergeResponse, ApiError> {
        let merge_lock = self.workspace_merge_lock(workspace_id);
        let _guard = merge_lock
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);

        let now = now_timestamp_ms();
        let snap = self.snapshot_merge_context(workspace_id, node_id, now)?;
        verify_main_branch_matches(&snap.main_root, &snap.branch)?;

        let main_head = head_commit_full(&snap.main_root)
            .map_err(|err| ApiError::internal(format!("cannot read main HEAD: {err}")))?;
        let wt_head = head_commit_full(&snap.wt_root)
            .map_err(|err| ApiError::internal(format!("cannot read worktree HEAD: {err}")))?;

        let commits = commits_between(&snap.wt_root, main_head.as_str(), wt_head.as_str())
            .map_err(|err| ApiError::internal(format!("cannot list worktree commits: {err}")))?;
        if commits.is_empty() {
            return Ok(up_to_date_response(node_id, &snap, main_head.as_str()));
        }

        let incoming_files = commit_touched_paths(&snap.wt_root, &commits).map_err(|err| {
            ApiError::internal(format!("cannot inspect worktree commit paths: {err}"))
        })?;
        let gate_report = evaluate_paths_against_scope_gate(
            &PathBuf::from(snap.wt_root.as_str()),
            &snap.tree,
            node_id,
            &incoming_files,
            &snap.gate_state,
            &snap.waivers,
            now,
        )?;
        if !gate_report.passed() {
            self.record_scope_gate_rejection(workspace_id, node_id, &gate_report, now)?;
            return Err(ApiError::unprocessable(
                ApiErrorCode::ScopeGateFailed,
                format!(
                    "Node '{node_id}' worktree commits failed Scope Gate before merging to '{}'.",
                    snap.branch.as_str()
                ),
                json!({
                    "violating_paths": gate_report.violating_paths,
                    "sandbox_violations": gate_report.sandbox_violations,
                }),
            ));
        }

        match integrate_commits_into_main(
            &snap.main_root,
            main_head.as_str(),
            wt_head.as_str(),
            &commits,
            &incoming_files,
        )? {
            MainIntegrationOutcome::MainDirtyBlocked {
                blocking_paths,
                reason,
            } => Ok(main_dirty_blocked_response(
                node_id,
                &snap,
                main_head.as_str(),
                blocking_paths,
                reason,
            )),
            MainIntegrationOutcome::Conflict { conflict_paths } => {
                let thought_id = self.raise_merge_conflict_thought(
                    workspace_id,
                    node_id,
                    &snap.branch,
                    &snap.wt_branch,
                    &conflict_paths,
                    &incoming_files,
                    now,
                )?;
                Ok(conflict_response(
                    node_id,
                    &snap,
                    main_head.as_str(),
                    conflict_paths,
                    thought_id,
                ))
            }
            MainIntegrationOutcome::Merged {
                strategy,
                new_main_head,
            } => self.finalize_successful_merge(
                workspace_id,
                node_id,
                &snap,
                main_head.as_str(),
                &new_main_head,
                strategy,
                commits,
                incoming_files,
                now,
            ),
        }
    }

    fn snapshot_merge_context(
        &self,
        workspace_id: &WorkspaceId,
        node_id: &NodeId,
        now: TimestampMs,
    ) -> Result<MergeSnapshot, ApiError> {
        self.with_workspace(workspace_id, |ws| {
            let node = ws.config.topology.get(node_id).ok_or_else(|| {
                ApiError::not_found(ApiErrorCode::NodeNotFound, format!("node '{node_id}' not found"))
            })?;
            let eff_git = effective_git_mode(node, &ws.config.project);
            if eff_git != GitMode::PerNodeWorktree {
                return Err(ApiError::unprocessable(
                    ApiErrorCode::InvalidNodeMode,
                    format!("node '{node_id}' is in single_worktree mode and has no isolated worktree to merge"),
                    json!({ "node_id": node_id }),
                ));
            }
            let wt_root = resolve_node_git_root(
                &ws.repo_root,
                &self.paths.worktrees_dir,
                workspace_id,
                &ws.branch,
                node_id,
                eff_git,
            )
            .map_err(|err| {
                ApiError::unprocessable(
                    ApiErrorCode::InvalidRequest,
                    format!("node '{node_id}' worktree is not initialized yet: {err}"),
                    json!({ "node_id": node_id }),
                )
            })?;
            let live = ws.nodes_runtime.get(node_id);
            let gate_state = effective_gate_state(
                ws.emergency_brake_active,
                ws.emergency_brake_reason.as_ref(),
                live.map_or(&NodeGateState::Open, |l| &l.gate_state),
            );
            Ok(MergeSnapshot {
                main_root: ws.repo_root.clone(),
                wt_root,
                branch: ws.branch.clone(),
                wt_branch: node_worktree_branch(&ws.branch, node_id),
                tree: ws.config.topology.clone(),
                gate_state,
                waivers: self.collect_active_waivers(ws, now)?,
            })
        })
    }

    #[allow(clippy::too_many_arguments)]
    fn raise_merge_conflict_thought(
        &self,
        workspace_id: &WorkspaceId,
        node_id: &NodeId,
        main_branch: &NonEmptyText,
        wt_branch: &str,
        conflict_paths: &[String],
        fallback_paths: &[String],
        now: TimestampMs,
    ) -> Result<ThoughtId, ApiError> {
        let evidence_sources = if conflict_paths.is_empty() {
            fallback_paths
        } else {
            conflict_paths
        };
        let mut evidence: Vec<RelFilePath> = evidence_sources
            .iter()
            .filter_map(|p| RelFilePath::parse(p).ok())
            .collect();
        if evidence.is_empty() {
            evidence.push(
                RelFilePath::parse("worktree-merge-conflict.txt").expect("valid rel file path"),
            );
        }

        let summary_raw = format!(
            "Worktree merge into '{}' conflicted on {} file(s); aborted safely with '{}' preserved.",
            main_branch.as_str(),
            evidence.len(),
            wt_branch
        );
        let summary: String = summary_raw.chars().take(138).collect();
        let tid = ThoughtId::parse(&generate_prefixed_id("tht")).expect("valid tid");
        let thought = Thought::new(ThoughtParams {
            id: tid.clone(),
            node_id: node_id.clone(),
            level: ThoughtLevel::Red,
            category: ThoughtCategory::DependencyConflict,
            summary,
            evidence,
            options: Vec::new(),
            related_order_id: None,
            status: ThoughtStatus::Open,
            created_at: now,
        })
        .map_err(|err| {
            ApiError::internal(format!("failed constructing conflict thought: {err}"))
        })?;

        let _ = self.persist_and_broadcast_thought(workspace_id, &thought, None)?;
        Ok(tid)
    }

    #[allow(clippy::too_many_arguments)]
    fn finalize_successful_merge(
        &self,
        workspace_id: &WorkspaceId,
        node_id: &NodeId,
        snap: &MergeSnapshot,
        previous_main_head: &str,
        new_main_head: &NonEmptyText,
        strategy: &'static str,
        commits: Vec<String>,
        merged_files: Vec<String>,
        now: TimestampMs,
    ) -> Result<WorktreeMergeResponse, ApiError> {
        if strategy == "cherry_pick" {
            let _ =
                sync_clean_worktree_branch(&snap.wt_root, &snap.wt_branch, new_main_head.as_str());
        }
        let synced_head = head_commit_full(&snap.wt_root).unwrap_or_else(|_| new_main_head.clone());

        self.with_workspace_mut(workspace_id, |ws| {
            if let Some(live) = ws.nodes_runtime.get_mut(node_id) {
                live.base_commit = Some(synced_head.clone());
                live.last_seen_commit = Some(new_main_head.clone());
                self.persist_node_session(ws, node_id, now)?;
            }
            Ok(())
        })?;

        let tl_id = generate_prefixed_id("tl");
        let summary = NonEmptyText::parse(&format!(
            "Merged {} worktree commit(s) from '{}' into '{}' via {strategy}.",
            commits.len(),
            snap.wt_branch,
            snap.branch.as_str()
        ))
        .expect("non-empty summary");
        let entry = DecisionTimelineEntry {
            id: TimelineEntryId::parse(&tl_id).expect("valid tl id"),
            workspace_id: workspace_id.clone(),
            branch: snap.branch.clone(),
            node_id: node_id.clone(),
            kind: TimelineEventKind::CommitLanded,
            summary: summary.clone(),
            thought_id: None,
            work_order_id: None,
            group_id: None,
            waiver_id: None,
            commit_hash: Some(new_main_head.clone()),
            actor_label: NonEmptyText::parse("BOSS:worktree_merge").expect("literal"),
            created_at: now,
        };
        {
            let conn = self
                .store
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            TimelineRepository::new(conn.conn()).append(&entry)?;
        }
        let _ = self.events.publish(
            workspace_id.clone(),
            ServerEvent::TimelineAppended {
                entry: Box::new(TimelineEntryDto::from(&entry)),
            },
        );
        if let Ok(tree_snap) = self.get_tree_snapshot(workspace_id) {
            let _ = self.events.publish(
                workspace_id.clone(),
                ServerEvent::TreeUpdated {
                    root_node_id: tree_snap.root_node_id,
                    nodes: tree_snap.nodes,
                    unmanaged_dirs: tree_snap.unmanaged_dirs,
                    dependency_edges: tree_snap.dependency_edges,
                    topology_error: tree_snap.topology_error,
                    disk_config_pending: tree_snap.disk_config_pending,
                },
            );
        }

        Ok(WorktreeMergeResponse {
            node_id: node_id.clone(),
            main_branch: snap.branch.as_str().to_owned(),
            worktree_branch: snap.wt_branch.clone(),
            status: "merged",
            strategy: Some(strategy),
            previous_main_head: Some(previous_main_head.to_owned()),
            new_main_head: Some(new_main_head.as_str().to_owned()),
            merged_commits: commits,
            merged_files,
            blocking_paths: Vec::new(),
            conflict_paths: Vec::new(),
            conflict_thought_id: None,
            timeline_entry_id: Some(tl_id),
            message: summary.as_str().to_owned(),
        })
    }
}

fn verify_main_branch_matches(
    main_root: &RepoRoot,
    expected_branch: &NonEmptyText,
) -> Result<(), ApiError> {
    let actual = detect_current_branch(main_root);
    if actual != *expected_branch {
        return Err(ApiError::new(
            axum::http::StatusCode::CONFLICT,
            ApiErrorCode::BranchMismatch,
            format!(
                "Main repository is currently on '{}', expected '{}'.",
                actual.as_str(),
                expected_branch.as_str()
            ),
            json!({
                "expected_branch": expected_branch.as_str(),
                "actual_branch": actual.as_str(),
            }),
        ));
    }
    Ok(())
}

fn up_to_date_response(
    node_id: &NodeId,
    snap: &MergeSnapshot,
    main_head: &str,
) -> WorktreeMergeResponse {
    WorktreeMergeResponse {
        node_id: node_id.clone(),
        main_branch: snap.branch.as_str().to_owned(),
        worktree_branch: snap.wt_branch.clone(),
        status: "up_to_date",
        strategy: None,
        previous_main_head: Some(main_head.to_owned()),
        new_main_head: Some(main_head.to_owned()),
        merged_commits: Vec::new(),
        merged_files: Vec::new(),
        blocking_paths: Vec::new(),
        conflict_paths: Vec::new(),
        conflict_thought_id: None,
        timeline_entry_id: None,
        message: format!(
            "Worktree '{}' has no commits ahead of '{}'.",
            snap.wt_branch,
            snap.branch.as_str()
        ),
    }
}

fn main_dirty_blocked_response(
    node_id: &NodeId,
    snap: &MergeSnapshot,
    main_head: &str,
    blocking_paths: Vec<String>,
    reason: String,
) -> WorktreeMergeResponse {
    WorktreeMergeResponse {
        node_id: node_id.clone(),
        main_branch: snap.branch.as_str().to_owned(),
        worktree_branch: snap.wt_branch.clone(),
        status: "main_dirty_blocked",
        strategy: None,
        previous_main_head: Some(main_head.to_owned()),
        new_main_head: None,
        merged_commits: Vec::new(),
        merged_files: Vec::new(),
        blocking_paths,
        conflict_paths: Vec::new(),
        conflict_thought_id: None,
        timeline_entry_id: None,
        message: reason,
    }
}

fn conflict_response(
    node_id: &NodeId,
    snap: &MergeSnapshot,
    main_head: &str,
    conflict_paths: Vec<String>,
    thought_id: ThoughtId,
) -> WorktreeMergeResponse {
    WorktreeMergeResponse {
        node_id: node_id.clone(),
        main_branch: snap.branch.as_str().to_owned(),
        worktree_branch: snap.wt_branch.clone(),
        status: "conflict",
        strategy: Some("cherry_pick"),
        previous_main_head: Some(main_head.to_owned()),
        new_main_head: None,
        merged_commits: Vec::new(),
        merged_files: Vec::new(),
        blocking_paths: Vec::new(),
        conflict_paths,
        conflict_thought_id: Some(thought_id),
        timeline_entry_id: None,
        message: format!(
            "Merge into '{}' conflicted and was cleanly aborted; commits remain safe on '{}'.",
            snap.branch.as_str(),
            snap.wt_branch
        ),
    }
}

fn integrate_commits_into_main(
    main_root: &RepoRoot,
    main_head: &str,
    wt_head: &str,
    commits: &[String],
    incoming_files: &[String],
) -> Result<MainIntegrationOutcome, ApiError> {
    let staged = staged_paths(main_root)
        .map_err(|err| ApiError::internal(format!("cannot check main staged paths: {err}")))?;
    if !staged.is_empty() {
        return Ok(MainIntegrationOutcome::MainDirtyBlocked {
            blocking_paths: staged,
            reason: "Main worktree has staged index changes; commit or unstage them before merging a node worktree.".to_owned(),
        });
    }

    let dirty = working_tree_dirty_paths(main_root)
        .map_err(|err| ApiError::internal(format!("cannot check main dirty paths: {err}")))?;
    let incoming_set: BTreeSet<&str> = incoming_files.iter().map(String::as_str).collect();
    let overlap: Vec<String> = dirty
        .into_iter()
        .filter(|path| incoming_set.contains(path.as_str()))
        .collect();
    if !overlap.is_empty() {
        return Ok(MainIntegrationOutcome::MainDirtyBlocked {
            blocking_paths: overlap,
            reason: "Main worktree has uncommitted edits overlapping the incoming worktree files; Mellos never stashes or overwrites BOSS edits automatically.".to_owned(),
        });
    }

    if is_ancestor(main_root, main_head, wt_head)
        .map_err(|err| ApiError::internal(format!("git merge-base check failed: {err}")))?
    {
        if let Err(err) = fast_forward_to(main_root, wt_head) {
            return Ok(MainIntegrationOutcome::MainDirtyBlocked {
                blocking_paths: Vec::new(),
                reason: format!("Fast-forward merge refused by Git: {err}"),
            });
        }
        let new_head = head_commit_full(main_root)
            .map_err(|err| ApiError::internal(format!("cannot read new main HEAD: {err}")))?;
        return Ok(MainIntegrationOutcome::Merged {
            strategy: "fast_forward",
            new_main_head: new_head,
        });
    }

    match cherry_pick_commits(main_root, commits)
        .map_err(|err| ApiError::internal(format!("worktree cherry-pick failed: {err}")))?
    {
        CherryPickOutcome::Applied => {
            let new_head = head_commit_full(main_root)
                .map_err(|err| ApiError::internal(format!("cannot read new main HEAD: {err}")))?;
            Ok(MainIntegrationOutcome::Merged {
                strategy: "cherry_pick",
                new_main_head: new_head,
            })
        }
        CherryPickOutcome::Conflict { conflict_paths } => {
            Ok(MainIntegrationOutcome::Conflict { conflict_paths })
        }
    }
}
