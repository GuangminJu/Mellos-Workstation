use mellos_core::data::identity::{BossTrigger, SenderIdentity};
use mellos_core::data::node::NodeId;
use mellos_core::data::paths::{RelDirPath, RepoRoot};
use mellos_core::data::text::NonEmptyText;
use mellos_core::data::timestamp::TimestampMs;
use mellos_core::data::waiver::{BossApprovalProof, WaiverId};
use mellos_core::rules::directory_lifecycle::{DeleteDirPlan, plan_delete_dir};
use mellos_core::rules::voice_policy::VoiceEvent;
use mellos_store::approvals::{
    ApprovalId, ApprovalRepository, ApprovalStatus, DirectoryDeleteApproval, WaiverRecord,
    WaiverRecordState,
};
use mellos_store::timeline::{
    DecisionTimelineEntry, TimelineEntryId, TimelineEventKind, TimelineRepository,
};
use mellos_store::workspaces::WorkspaceId;
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::api_error::{ApiError, ApiErrorCode};
use crate::dto::{DirectoryDeleteApprovalDto, TimelineEntryDto, WaiverDto};
use crate::events::ServerEvent;
use crate::id_gen::{generate_prefixed_id, now_timestamp_ms};
use crate::orchestrator::Orchestrator;
use crate::workspace_loader::{inspect_directory_contents, node_abs_dir, write_waivers_toml};

#[derive(Debug, Clone, Default, Deserialize)]
pub struct WaiversQuery {
    pub status: Option<String>,
    pub node_id: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct WaiversListResponse {
    pub waivers: Vec<WaiverDto>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct ApproveWaiverRequest {
    pub expires_at: Option<String>,
    pub note: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct WaiverDecisionResponse {
    pub waiver: WaiverDto,
    pub timeline_entry_id: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct RejectReasonRequest {
    pub reason: String,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct ApprovalsQuery {
    pub status: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct DeleteApprovalsListResponse {
    pub approvals: Vec<DirectoryDeleteApprovalDto>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct DeleteDirBossRequest {
    pub target_rel_path: String,
    pub reason: String,
    #[serde(default)]
    pub allow_immediate_empty: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct DeleteDirBossResponse {
    pub executed_immediately: bool,
    pub approval: Option<DirectoryDeleteApprovalDto>,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct ApproveDeleteRequest {
    pub note: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct DeleteApprovalDecisionResponse {
    pub approval: DirectoryDeleteApprovalDto,
    pub timeline_entry_id: String,
}

impl Orchestrator {
    /// Lists waivers for a workspace (`GET /waivers`).
    pub fn list_waivers(
        &self,
        workspace_id: &WorkspaceId,
        query: &WaiversQuery,
    ) -> Result<WaiversListResponse, ApiError> {
        self.with_workspace(workspace_id, |_| Ok(()))?;
        let now = now_timestamp_ms();
        let records = {
            let conn = self
                .store
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            ApprovalRepository::new(conn.conn()).list_all_waivers(workspace_id)?
        };
        let waivers = records
            .iter()
            .map(|r| WaiverDto::from_record(r, now))
            .filter(|dto| query.status.as_deref().is_none_or(|s| dto.status == s))
            .filter(|dto| {
                query
                    .node_id
                    .as_deref()
                    .is_none_or(|n| dto.node_id.as_str() == n)
            })
            .collect();
        Ok(WaiversListResponse { waivers })
    }

    /// BOSS-only waiver approval (`POST /waivers/:wid/approve`).
    pub fn approve_waiver(
        &self,
        workspace_id: &WorkspaceId,
        raw_waiver_id: &str,
        req: ApproveWaiverRequest,
    ) -> Result<WaiverDecisionResponse, ApiError> {
        let wid = WaiverId::parse(raw_waiver_id)
            .map_err(|err| ApiError::invalid_request(format!("invalid waiver_id: {err}")))?;
        let rationale = NonEmptyText::parse(&req.note)
            .map_err(|_| ApiError::invalid_request("approval note cannot be empty"))?;
        let expires_override =
            match req.expires_at {
                Some(ts) => Some(TimestampMs::parse_rfc3339(&ts).map_err(|err| {
                    ApiError::invalid_request(format!("invalid expires_at: {err}"))
                })?),
                None => None,
            };
        let now = now_timestamp_ms();
        let (repo_root, branch) = self.with_workspace(workspace_id, |ws| {
            Ok((ws.repo_root.clone(), ws.branch.clone()))
        })?;

        let boss = SenderIdentity::boss(BossTrigger::TriageApproval, None);
        let proof = BossApprovalProof::issue_by_boss(&boss, rationale, now)
            .map_err(|err| ApiError::internal(err.to_string()))?;

        let (waiver, all_active) = {
            let conn = self
                .store
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let repo = ApprovalRepository::new(conn.conn());
            let existing = repo
                .get_waiver(&wid)?
                .filter(|r| r.workspace_id == *workspace_id);
            if existing.is_none() {
                return Err(ApiError::not_found(
                    ApiErrorCode::WaiverNotFound,
                    format!("waiver '{wid}' not found"),
                ));
            }
            let approved = repo
                .approve_waiver(&wid, proof, expires_override)
                .map_err(|err| match err {
                    mellos_store::error::StoreError::NotFound { .. } => ApiError::not_found(
                        ApiErrorCode::WaiverNotFound,
                        format!("waiver '{wid}' not found"),
                    ),
                    other => ApiError::unprocessable(
                        ApiErrorCode::InvalidRequest,
                        other.to_string(),
                        json!({}),
                    ),
                })?;
            let active = repo.list_active_waivers(workspace_id, now)?;
            (approved, active)
        };

        write_waivers_toml(&repo_root, &all_active)
            .map_err(|err| ApiError::internal(err.to_string()))?;

        let tl_id = generate_prefixed_id("tl");
        let entry = DecisionTimelineEntry {
            id: TimelineEntryId::parse(&tl_id).expect("valid id"),
            workspace_id: workspace_id.clone(),
            branch,
            node_id: waiver.node_id().clone(),
            kind: TimelineEventKind::WaiverDecided,
            summary: NonEmptyText::parse(&format!(
                "BOSS approved waiver '{}': {}",
                waiver.id(),
                waiver.approval_rationale()
            ))
            .expect("non-empty"),
            thought_id: None,
            work_order_id: None,
            group_id: None,
            waiver_id: Some(waiver.id().clone()),
            commit_hash: None,
            actor_label: NonEmptyText::parse("BOSS:triage_approval").expect("literal"),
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

        let dto = WaiverDto::from_record(
            &WaiverRecord {
                workspace_id: workspace_id.clone(),
                state: WaiverRecordState::Approved { waiver },
            },
            now,
        );
        Ok(WaiverDecisionResponse {
            waiver: dto,
            timeline_entry_id: tl_id,
        })
    }

    /// BOSS-only waiver rejection (`POST /waivers/:wid/reject`).
    pub fn reject_waiver(
        &self,
        workspace_id: &WorkspaceId,
        raw_waiver_id: &str,
        req: &RejectReasonRequest,
    ) -> Result<WaiverDecisionResponse, ApiError> {
        let wid = WaiverId::parse(raw_waiver_id)
            .map_err(|err| ApiError::invalid_request(format!("invalid waiver_id: {err}")))?;
        let reason = NonEmptyText::parse(&req.reason)
            .map_err(|_| ApiError::invalid_request("rejection reason cannot be empty"))?;
        let now = now_timestamp_ms();
        let branch = self.with_workspace(workspace_id, |ws| Ok(ws.branch.clone()))?;
        let boss = SenderIdentity::boss(BossTrigger::TriageApproval, None);

        let updated = {
            let conn = self
                .store
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let repo = ApprovalRepository::new(conn.conn());
            let existing = repo
                .get_waiver(&wid)?
                .filter(|r| r.workspace_id == *workspace_id);
            if existing.is_none() {
                return Err(ApiError::not_found(
                    ApiErrorCode::WaiverNotFound,
                    format!("waiver '{wid}' not found"),
                ));
            }
            repo.reject_waiver(&wid, &boss, &reason, now)
                .map_err(|err| match err {
                    mellos_store::error::StoreError::NotFound { .. } => ApiError::not_found(
                        ApiErrorCode::WaiverNotFound,
                        format!("waiver '{wid}' not found"),
                    ),
                    other => ApiError::unprocessable(
                        ApiErrorCode::InvalidRequest,
                        other.to_string(),
                        json!({}),
                    ),
                })?;
            repo.get_waiver(&wid)?.expect("rejected waiver exists")
        };

        let dto = WaiverDto::from_record(&updated, now);
        let tl_id = generate_prefixed_id("tl");
        let entry = DecisionTimelineEntry {
            id: TimelineEntryId::parse(&tl_id).expect("valid id"),
            workspace_id: workspace_id.clone(),
            branch,
            node_id: dto.node_id.clone(),
            kind: TimelineEventKind::WaiverDecided,
            summary: NonEmptyText::parse(&format!(
                "BOSS rejected waiver '{wid}': {}",
                reason.as_str()
            ))
            .expect("non-empty"),
            thought_id: None,
            work_order_id: None,
            group_id: None,
            waiver_id: Some(wid),
            commit_hash: None,
            actor_label: NonEmptyText::parse("BOSS:triage_approval").expect("literal"),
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
        Ok(WaiverDecisionResponse {
            waiver: dto,
            timeline_entry_id: tl_id,
        })
    }

    /// Lists directory delete approvals (`GET /approvals/directory-deletes`).
    pub fn list_delete_approvals(
        &self,
        workspace_id: &WorkspaceId,
        query: &ApprovalsQuery,
    ) -> Result<DeleteApprovalsListResponse, ApiError> {
        self.with_workspace(workspace_id, |_| Ok(()))?;
        let all = {
            let conn = self
                .store
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            ApprovalRepository::new(conn.conn()).list_all_delete_approvals(workspace_id)?
        };
        let approvals = all
            .iter()
            .filter(|a| {
                query
                    .status
                    .as_deref()
                    .is_none_or(|s| a.status.as_str() == s)
            })
            .map(DirectoryDeleteApprovalDto::from)
            .collect();
        Ok(DeleteApprovalsListResponse { approvals })
    }

    /// Creates a directory delete request from BOSS/UI (`POST /nodes/:node/delete-request`).
    /// Empty unmanaged dir executes immediately ONLY when `allow_immediate_empty == true`;
    /// ANY non-empty or managed dir ALWAYS creates a `pending_boss` approval.
    pub fn request_delete_dir_boss(
        &self,
        workspace_id: &WorkspaceId,
        requested_by_node: &NodeId,
        req: &DeleteDirBossRequest,
    ) -> Result<DeleteDirBossResponse, ApiError> {
        let target_dir = RelDirPath::parse(&req.target_rel_path)
            .map_err(|err| ApiError::invalid_request(format!("invalid target_rel_path: {err}")))?;
        if target_dir.is_root() {
            return Err(ApiError::unprocessable(
                ApiErrorCode::InvalidRequest,
                "cannot delete workspace root",
                json!({}),
            ));
        }
        let reason = NonEmptyText::parse(&req.reason)
            .map_err(|_| ApiError::invalid_request("delete reason cannot be empty"))?;

        let (repo_root, is_managed, target_node_id, is_empty, file_count) =
            self.with_workspace(workspace_id, |ws| {
                let managed_at = ws.config.topology.get_by_dir(&target_dir);
                let managed_desc = ws.config.topology.managed_descendants_under(&target_dir);
                let is_managed = managed_at.is_some() || !managed_desc.is_empty();
                let abs = node_abs_dir(&ws.repo_root, &target_dir);
                let (empty, count) = inspect_directory_contents(&abs).map_err(|err| {
                    ApiError::internal(format!("failed inspecting target dir: {err}"))
                })?;
                Ok((
                    ws.repo_root.clone(),
                    is_managed,
                    managed_at.map(|n| n.id().clone()),
                    empty,
                    count,
                ))
            })?;

        if req.allow_immediate_empty && is_empty && !is_managed {
            if let Some(abs) = existing_unaliased_dir(&repo_root, &target_dir)? {
                std::fs::remove_dir(&abs).map_err(|err| {
                    ApiError::internal(format!("failed deleting empty dir: {err}"))
                })?;
            }
            self.reload_workspace(workspace_id)?;
            return Ok(DeleteDirBossResponse {
                executed_immediately: true,
                approval: None,
            });
        }

        let approval = self.create_pending_delete_approval(
            workspace_id,
            requested_by_node,
            &target_dir,
            target_node_id,
            !is_empty,
            is_managed,
            file_count,
            &reason,
        )?;
        Ok(DeleteDirBossResponse {
            executed_immediately: false,
            approval: Some(approval),
        })
    }

    /// BOSS executes an approved directory deletion and reloads topology atomically.
    pub fn approve_delete_dir(
        &self,
        workspace_id: &WorkspaceId,
        raw_approval_id: &str,
        req: &ApproveDeleteRequest,
    ) -> Result<DeleteApprovalDecisionResponse, ApiError> {
        let aid = ApprovalId::parse(raw_approval_id)
            .map_err(|err| ApiError::invalid_request(format!("invalid approval_id: {err}")))?;
        let now = now_timestamp_ms();
        let note = req
            .note
            .as_deref()
            .and_then(|n| NonEmptyText::parse(n).ok());

        let approval = {
            let conn = self
                .store
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            ApprovalRepository::new(conn.conn())
                .get_delete_approval(&aid)?
                .filter(|rec| rec.workspace_id == *workspace_id)
                .ok_or_else(|| {
                    ApiError::not_found(
                        ApiErrorCode::ApprovalNotFound,
                        format!("delete approval '{aid}' not found"),
                    )
                })?
        };
        if approval.status != ApprovalStatus::PendingBoss {
            return Err(ApiError::conflict(
                ApiErrorCode::InvalidRequest,
                format!(
                    "delete approval '{aid}' is already '{}'",
                    approval.status.as_str()
                ),
                json!({}),
            ));
        }

        let (repo_root, branch) = self.with_workspace(workspace_id, |ws| {
            let boss = SenderIdentity::boss(BossTrigger::TriageApproval, None);
            match plan_delete_dir(
                &ws.config.topology,
                &boss,
                &approval.target_rel_path,
                !approval.is_non_empty,
            ) {
                DeleteDirPlan::AllowedByBoss { .. } | DeleteDirPlan::AllowedImmediate { .. } => {
                    Ok((ws.repo_root.clone(), ws.branch.clone()))
                }
                DeleteDirPlan::Denied(denial) => Err(ApiError::unprocessable(
                    ApiErrorCode::TopologyValidationFailed,
                    format!("cannot delete '{}': {denial:?}", approval.target_rel_path),
                    json!({ "denial": denial }),
                )),
                DeleteDirPlan::RequiresBossApproval { .. } => unreachable!("BOSS actor handled"),
            }
        })?;

        if let Some(abs) = existing_unaliased_dir(&repo_root, &approval.target_rel_path)? {
            std::fs::remove_dir_all(&abs)
                .map_err(|err| ApiError::internal(format!("failed deleting directory: {err}")))?;
        }

        let updated = {
            let conn = self
                .store
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let repo = ApprovalRepository::new(conn.conn());
            repo.decide_delete_approval(&aid, ApprovalStatus::Approved, note.as_ref(), now)?;
            repo.get_delete_approval(&aid)?
                .expect("updated approval exists")
        };

        let summary = format!("BOSS approved deletion of '{}'", updated.target_rel_path);
        let tl_id = self.record_delete_decision(workspace_id, branch, &updated, &summary, now)?;
        self.reload_workspace(workspace_id)?;

        Ok(DeleteApprovalDecisionResponse {
            approval: DirectoryDeleteApprovalDto::from(&updated),
            timeline_entry_id: tl_id,
        })
    }

    /// BOSS rejects a pending directory deletion (`POST /approvals/directory-deletes/:aid/reject`).
    pub fn reject_delete_dir(
        &self,
        workspace_id: &WorkspaceId,
        raw_approval_id: &str,
        req: &RejectReasonRequest,
    ) -> Result<DeleteApprovalDecisionResponse, ApiError> {
        let aid = ApprovalId::parse(raw_approval_id)
            .map_err(|err| ApiError::invalid_request(format!("invalid approval_id: {err}")))?;
        let reason = NonEmptyText::parse(&req.reason)
            .map_err(|_| ApiError::invalid_request("rejection reason cannot be empty"))?;
        let now = now_timestamp_ms();
        let branch = self.with_workspace(workspace_id, |ws| Ok(ws.branch.clone()))?;

        let updated = {
            let conn = self
                .store
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let repo = ApprovalRepository::new(conn.conn());
            let existing = repo
                .get_delete_approval(&aid)?
                .filter(|rec| rec.workspace_id == *workspace_id)
                .ok_or_else(|| {
                    ApiError::not_found(
                        ApiErrorCode::ApprovalNotFound,
                        format!("delete approval '{aid}' not found"),
                    )
                })?;
            if existing.status != ApprovalStatus::PendingBoss {
                return Err(ApiError::conflict(
                    ApiErrorCode::InvalidRequest,
                    format!("delete approval '{aid}' already decided"),
                    json!({}),
                ));
            }
            repo.decide_delete_approval(&aid, ApprovalStatus::Rejected, Some(&reason), now)?;
            repo.get_delete_approval(&aid)?
                .expect("updated approval exists")
        };

        let summary = format!(
            "BOSS rejected deletion of '{}': {}",
            updated.target_rel_path,
            reason.as_str()
        );
        let tl_id = self.record_delete_decision(workspace_id, branch, &updated, &summary, now)?;
        self.reload_workspace(workspace_id)?;

        Ok(DeleteApprovalDecisionResponse {
            approval: DirectoryDeleteApprovalDto::from(&updated),
            timeline_entry_id: tl_id,
        })
    }

    fn record_delete_decision(
        &self,
        workspace_id: &WorkspaceId,
        branch: NonEmptyText,
        decided: &DirectoryDeleteApproval,
        summary: &str,
        now: TimestampMs,
    ) -> Result<String, ApiError> {
        let tl_id = generate_prefixed_id("tl");
        let entry = DecisionTimelineEntry {
            id: TimelineEntryId::parse(&tl_id).expect("valid id"),
            workspace_id: workspace_id.clone(),
            branch,
            node_id: decided.requested_by_node.clone(),
            kind: TimelineEventKind::DirectoryApproval,
            summary: NonEmptyText::parse(summary).expect("non-empty"),
            thought_id: None,
            work_order_id: None,
            group_id: None,
            waiver_id: None,
            commit_hash: None,
            actor_label: NonEmptyText::parse("BOSS:triage_approval").expect("literal"),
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
        Ok(tl_id)
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn create_pending_delete_approval(
        &self,
        workspace_id: &WorkspaceId,
        requested_by_node: &NodeId,
        target_rel_path: &RelDirPath,
        target_node_id: Option<NodeId>,
        is_non_empty: bool,
        is_managed: bool,
        file_count: u64,
        reason: &NonEmptyText,
    ) -> Result<DirectoryDeleteApprovalDto, ApiError> {
        let now = now_timestamp_ms();
        let aid = ApprovalId::parse(&generate_prefixed_id("apr")).expect("valid apr id");
        let record = DirectoryDeleteApproval {
            id: aid.clone(),
            workspace_id: workspace_id.clone(),
            requested_by_node: requested_by_node.clone(),
            target_rel_path: target_rel_path.clone(),
            target_node_id,
            is_non_empty,
            is_managed,
            file_count,
            reason: reason.clone(),
            status: ApprovalStatus::PendingBoss,
            decision_note: None,
            decided_at: None,
            created_at: now,
        };

        {
            let conn = self
                .store
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            ApprovalRepository::new(conn.conn()).insert_delete_approval(&record)?;
        }

        let branch = self.with_workspace_mut(workspace_id, |ws| {
            let display = ws.config.topology.get(requested_by_node).map_or_else(
                || NonEmptyText::parse(requested_by_node.as_str()).expect("non-empty"),
                |n| n.display_name().clone(),
            );
            let voice_evt = VoiceEvent::BossApprovalRequired {
                node_id: requested_by_node.clone(),
                display_name: display,
                summary: NonEmptyText::parse(&format!(
                    "Delete request for {target_rel_path} requires approval"
                ))
                .expect("non-empty"),
            };
            let _ = self.trigger_voice_event(ws, &voice_evt, now);
            Ok(ws.branch.clone())
        })?;

        let pending_count = self.count_pending_boss_decisions(workspace_id, &branch)?;
        let _ = self.events.publish(
            workspace_id.clone(),
            ServerEvent::ApprovalRequested {
                kind: "directory_delete",
                approval_id: aid.as_str().to_owned(),
                node_id: requested_by_node.clone(),
                summary: format!("Delete '{target_rel_path}' ({file_count} files): {reason}"),
                pending_boss_decisions: pending_count,
            },
        );

        Ok(DirectoryDeleteApprovalDto::from(&record))
    }
}

/// The directory `dir` names on disk, or `None` when nothing is there. Refuses a path that
/// reaches its target through an alias (8.3 short name, junction, symlink): what would be
/// removed is then not what the request named.
fn existing_unaliased_dir(
    repo_root: &RepoRoot,
    dir: &RelDirPath,
) -> Result<Option<std::path::PathBuf>, ApiError> {
    let abs = node_abs_dir(repo_root, dir);
    if !abs.exists() {
        return Ok(None);
    }
    let resolve = |path: &std::path::Path| {
        std::fs::canonicalize(path).map_err(|err| {
            ApiError::internal(format!("failed resolving '{}': {err}", path.display()))
        })
    };
    let mut expected = resolve(std::path::Path::new(repo_root.as_str()))?;
    expected.extend(dir.as_str().split('/'));
    let resolved = resolve(&abs)?;
    let same =
        resolved.to_string_lossy().to_lowercase() == expected.to_string_lossy().to_lowercase();
    if !same {
        return Err(ApiError::unprocessable(
            ApiErrorCode::InvalidRequest,
            format!(
                "'{dir}' resolves to '{}', not to the directory it names",
                resolved.display()
            ),
            json!({}),
        ));
    }
    Ok(Some(abs))
}
