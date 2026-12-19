use mellos_core::data::identity::{BossTrigger, SenderIdentity};
use mellos_core::data::node::NodeId;
use mellos_core::data::paths::{RelDirPath, RelFilePath};
use mellos_core::data::text::{NonEmptyText, TextError};
use mellos_core::data::timestamp::TimestampMs;
use mellos_core::data::waiver::{
    BossApprovalProof, Waiver, WaiverError, WaiverId, WaiverRequest, WaiverRequestParams,
};
use rusqlite::{Connection, OptionalExtension, Row, params};
use serde::Serialize;

use crate::error::StoreError;
use crate::workspaces::WorkspaceId;

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
#[serde(transparent)]
pub struct ApprovalId(NonEmptyText);

impl ApprovalId {
    pub fn parse(raw: &str) -> Result<Self, TextError> {
        Ok(Self(NonEmptyText::parse(raw)?))
    }

    #[must_use]
    pub fn as_str(&self) -> &str {
        self.0.as_str()
    }
}

impl std::fmt::Display for ApprovalId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ApprovalStatus {
    PendingBoss,
    Approved,
    Rejected,
}

impl ApprovalStatus {
    #[must_use]
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim() {
            "pending_boss" => Some(Self::PendingBoss),
            "approved" => Some(Self::Approved),
            "rejected" => Some(Self::Rejected),
            _ => None,
        }
    }

    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::PendingBoss => "pending_boss",
            Self::Approved => "approved",
            Self::Rejected => "rejected",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct DirectoryDeleteApproval {
    pub id: ApprovalId,
    pub workspace_id: WorkspaceId,
    pub requested_by_node: NodeId,
    pub target_rel_path: RelDirPath,
    pub target_node_id: Option<NodeId>,
    pub is_non_empty: bool,
    pub is_managed: bool,
    pub file_count: u64,
    pub reason: NonEmptyText,
    pub status: ApprovalStatus,
    pub decision_note: Option<NonEmptyText>,
    pub decided_at: Option<TimestampMs>,
    pub created_at: TimestampMs,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum WaiverRecordState {
    PendingBoss {
        request: WaiverRequest,
    },
    Approved {
        waiver: Waiver,
    },
    Rejected {
        request: WaiverRequest,
        rejected_reason: NonEmptyText,
        decided_at: TimestampMs,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct WaiverRecord {
    pub workspace_id: WorkspaceId,
    pub state: WaiverRecordState,
}

#[derive(Debug)]
pub struct ApprovalRepository<'conn> {
    conn: &'conn Connection,
}

impl<'conn> ApprovalRepository<'conn> {
    #[must_use]
    pub const fn new(conn: &'conn Connection) -> Self {
        Self { conn }
    }

    pub fn insert_delete_approval(
        &self,
        approval: &DirectoryDeleteApproval,
    ) -> Result<(), StoreError> {
        let t = "directory_delete_approvals";
        let decided_ms = match approval.decided_at {
            Some(ts) => Some(StoreError::encode_timestamp(ts, t, "decided_at_ms")?),
            None => None,
        };
        self.conn.execute(
            "INSERT INTO directory_delete_approvals (
                id, workspace_id, requested_by_node, target_rel_path, target_node_id,
                is_non_empty, is_managed, file_count, reason, status,
                decision_note, decided_at_ms, created_at_ms
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)",
            params![
                approval.id.as_str(),
                approval.workspace_id.as_str(),
                approval.requested_by_node.as_str(),
                approval.target_rel_path.as_str(),
                approval.target_node_id.as_ref().map(NodeId::as_str),
                i64::from(approval.is_non_empty),
                i64::from(approval.is_managed),
                StoreError::encode_u64(approval.file_count, t, "file_count")?,
                approval.reason.as_str(),
                approval.status.as_str(),
                approval.decision_note.as_ref().map(NonEmptyText::as_str),
                decided_ms,
                StoreError::encode_timestamp(approval.created_at, t, "created_at_ms")?,
            ],
        )?;
        Ok(())
    }

    pub fn decide_delete_approval(
        &self,
        id: &ApprovalId,
        status: ApprovalStatus,
        note: Option<&NonEmptyText>,
        decided_at: TimestampMs,
    ) -> Result<(), StoreError> {
        let affected = self.conn.execute(
            "UPDATE directory_delete_approvals
             SET status = ?1, decision_note = ?2, decided_at_ms = ?3
             WHERE id = ?4",
            params![
                status.as_str(),
                note.map(NonEmptyText::as_str),
                StoreError::encode_timestamp(
                    decided_at,
                    "directory_delete_approvals",
                    "decided_at_ms"
                )?,
                id.as_str(),
            ],
        )?;
        if affected == 0 {
            return Err(StoreError::NotFound {
                table: "directory_delete_approvals",
            });
        }
        Ok(())
    }

    pub fn get_delete_approval(
        &self,
        id: &ApprovalId,
    ) -> Result<Option<DirectoryDeleteApproval>, StoreError> {
        let mut stmt = self.conn.prepare(
            "SELECT id, workspace_id, requested_by_node, target_rel_path, target_node_id,
                    is_non_empty, is_managed, file_count, reason, status,
                    decision_note, decided_at_ms, created_at_ms
             FROM directory_delete_approvals WHERE id = ?1",
        )?;
        let raw = stmt
            .query_row([id.as_str()], parse_delete_approval_row)
            .optional()?;
        raw.transpose()
    }

    pub fn list_pending_delete_approvals(
        &self,
        workspace_id: &WorkspaceId,
    ) -> Result<Vec<DirectoryDeleteApproval>, StoreError> {
        let mut stmt = self.conn.prepare(
            "SELECT id, workspace_id, requested_by_node, target_rel_path, target_node_id,
                    is_non_empty, is_managed, file_count, reason, status,
                    decision_note, decided_at_ms, created_at_ms
             FROM directory_delete_approvals
             WHERE workspace_id = ?1 AND status = ?2
             ORDER BY created_at_ms ASC, id ASC",
        )?;
        let rows = stmt.query_map(
            params![workspace_id.as_str(), ApprovalStatus::PendingBoss.as_str()],
            parse_delete_approval_row,
        )?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row??);
        }
        Ok(out)
    }

    /// Lists all directory deletion approvals (`pending_boss`, `approved`, `rejected`) for a workspace.
    pub fn list_all_delete_approvals(
        &self,
        workspace_id: &WorkspaceId,
    ) -> Result<Vec<DirectoryDeleteApproval>, StoreError> {
        let mut stmt = self.conn.prepare(
            "SELECT id, workspace_id, requested_by_node, target_rel_path, target_node_id,
                    is_non_empty, is_managed, file_count, reason, status,
                    decision_note, decided_at_ms, created_at_ms
             FROM directory_delete_approvals
             WHERE workspace_id = ?1
             ORDER BY created_at_ms ASC, id ASC",
        )?;
        let rows = stmt.query_map([workspace_id.as_str()], parse_delete_approval_row)?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row??);
        }
        Ok(out)
    }

    /// Persists a pending agent `WaiverRequest` (`status = 'pending_boss'`) so War Room triage
    /// survives daemon restarts.
    pub fn insert_waiver_request(
        &self,
        workspace_id: &WorkspaceId,
        request: &WaiverRequest,
    ) -> Result<(), StoreError> {
        let scope_json = encode_scope_files(request.scope_files())?;
        self.conn.execute(
            "INSERT INTO waivers (
                id, workspace_id, node_id, rule, reason, scope_files_json,
                status, requested_at_ms, expires_at_ms, approved_by_boss,
                approved_at_ms, approval_rationale, rejected_reason, decided_at_ms
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, 0, NULL, NULL, NULL, NULL)",
            params![
                request.id().as_str(),
                workspace_id.as_str(),
                request.node_id().as_str(),
                request.rule().as_str(),
                request.reason().as_str(),
                scope_json,
                ApprovalStatus::PendingBoss.as_str(),
                StoreError::encode_timestamp(request.requested_at(), "waivers", "requested_at_ms")?,
                StoreError::encode_timestamp(request.expires_at(), "waivers", "expires_at_ms")?,
            ],
        )?;
        Ok(())
    }

    /// Transitions a `pending_boss` waiver request to `approved` by consuming a `BossApprovalProof`.
    pub fn approve_waiver(
        &self,
        id: &WaiverId,
        proof: BossApprovalProof,
        expires_at_override: Option<TimestampMs>,
    ) -> Result<Waiver, StoreError> {
        let Some(record) = self.get_waiver(id)? else {
            return Err(StoreError::NotFound { table: "waivers" });
        };
        let WaiverRecordState::PendingBoss { request } = record.state else {
            return Err(StoreError::InvalidState {
                table: "waivers",
                detail: format!("waiver '{id}' is not in pending_boss state"),
            });
        };

        let effective_request = match expires_at_override {
            Some(new_expiry) => WaiverRequest::new(WaiverRequestParams {
                id: request.id().clone(),
                node_id: request.node_id().clone(),
                rule: request.rule().clone(),
                reason: request.reason().clone(),
                scope_files: request.scope_files().to_vec(),
                expires_at: new_expiry,
                requested_at: request.requested_at(),
            })?,
            None => request,
        };

        let waiver = Waiver::approve(effective_request, proof)?;
        let approved_ms =
            StoreError::encode_timestamp(waiver.approved_at(), "waivers", "approved_at_ms")?;
        let expires_ms =
            StoreError::encode_timestamp(waiver.expires_at(), "waivers", "expires_at_ms")?;

        self.conn.execute(
            "UPDATE waivers
             SET status = ?1,
                 expires_at_ms = ?2,
                 approved_by_boss = 1,
                 approved_at_ms = ?3,
                 approval_rationale = ?4,
                 decided_at_ms = ?5
             WHERE id = ?6",
            params![
                ApprovalStatus::Approved.as_str(),
                expires_ms,
                approved_ms,
                waiver.approval_rationale().as_str(),
                approved_ms,
                waiver.id().as_str(),
            ],
        )?;
        Ok(waiver)
    }

    /// Transitions a `pending_boss` waiver request to `rejected` (BOSS authority strictly required).
    pub fn reject_waiver(
        &self,
        id: &WaiverId,
        sender: &SenderIdentity,
        rejected_reason: &NonEmptyText,
        decided_at: TimestampMs,
    ) -> Result<(), StoreError> {
        if !sender.is_boss() {
            return Err(StoreError::WaiverInvariant(
                WaiverError::BossAuthorityRequired,
            ));
        }
        let Some(record) = self.get_waiver(id)? else {
            return Err(StoreError::NotFound { table: "waivers" });
        };
        if !matches!(record.state, WaiverRecordState::PendingBoss { .. }) {
            return Err(StoreError::InvalidState {
                table: "waivers",
                detail: format!("waiver '{id}' is not in pending_boss state"),
            });
        }

        self.conn.execute(
            "UPDATE waivers
             SET status = ?1,
                 approved_by_boss = 0,
                 rejected_reason = ?2,
                 decided_at_ms = ?3
             WHERE id = ?4",
            params![
                ApprovalStatus::Rejected.as_str(),
                rejected_reason.as_str(),
                StoreError::encode_timestamp(decided_at, "waivers", "decided_at_ms")?,
                id.as_str(),
            ],
        )?;
        Ok(())
    }

    /// Persists a BOSS-approved `Waiver` directly (e.g. granted during conflict ruling or synced
    /// from `waivers.toml`).
    pub fn insert_approved_waiver(
        &self,
        workspace_id: &WorkspaceId,
        waiver: &Waiver,
        requested_at: TimestampMs,
    ) -> Result<(), StoreError> {
        let scope_json = encode_scope_files(waiver.scope_files())?;
        let approved_ms =
            StoreError::encode_timestamp(waiver.approved_at(), "waivers", "approved_at_ms")?;
        self.conn.execute(
            "INSERT INTO waivers (
                id, workspace_id, node_id, rule, reason, scope_files_json,
                status, requested_at_ms, expires_at_ms, approved_by_boss,
                approved_at_ms, approval_rationale, rejected_reason, decided_at_ms
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, 1, ?10, ?11, NULL, ?12)",
            params![
                waiver.id().as_str(),
                workspace_id.as_str(),
                waiver.node_id().as_str(),
                waiver.rule().as_str(),
                waiver.reason().as_str(),
                scope_json,
                ApprovalStatus::Approved.as_str(),
                StoreError::encode_timestamp(requested_at, "waivers", "requested_at_ms")?,
                StoreError::encode_timestamp(waiver.expires_at(), "waivers", "expires_at_ms")?,
                approved_ms,
                waiver.approval_rationale().as_str(),
                approved_ms,
            ],
        )?;
        Ok(())
    }

    pub fn get_waiver(&self, id: &WaiverId) -> Result<Option<WaiverRecord>, StoreError> {
        let mut stmt = self.conn.prepare(
            "SELECT id, workspace_id, node_id, rule, reason, scope_files_json, status,
                    requested_at_ms, expires_at_ms, approved_by_boss, approved_at_ms,
                    approval_rationale, rejected_reason, decided_at_ms
             FROM waivers WHERE id = ?1",
        )?;
        let raw = stmt
            .query_row([id.as_str()], parse_waiver_record_row)
            .optional()?;
        raw.transpose()
    }

    pub fn list_pending_waivers(
        &self,
        workspace_id: &WorkspaceId,
    ) -> Result<Vec<WaiverRequest>, StoreError> {
        let mut stmt = self.conn.prepare(
            "SELECT id, workspace_id, node_id, rule, reason, scope_files_json, status,
                    requested_at_ms, expires_at_ms, approved_by_boss, approved_at_ms,
                    approval_rationale, rejected_reason, decided_at_ms
             FROM waivers
             WHERE workspace_id = ?1 AND status = ?2
             ORDER BY requested_at_ms ASC, id ASC",
        )?;
        let rows = stmt.query_map(
            params![workspace_id.as_str(), ApprovalStatus::PendingBoss.as_str()],
            parse_waiver_record_row,
        )?;
        let mut out = Vec::new();
        for row in rows {
            let record = row??;
            if let WaiverRecordState::PendingBoss { request } = record.state {
                out.push(request);
            }
        }
        Ok(out)
    }

    pub fn list_active_waivers(
        &self,
        workspace_id: &WorkspaceId,
        now: TimestampMs,
    ) -> Result<Vec<Waiver>, StoreError> {
        let mut stmt = self.conn.prepare(
            "SELECT id, workspace_id, node_id, rule, reason, scope_files_json, status,
                    requested_at_ms, expires_at_ms, approved_by_boss, approved_at_ms,
                    approval_rationale, rejected_reason, decided_at_ms
             FROM waivers
             WHERE workspace_id = ?1
               AND status = ?2
               AND approved_by_boss = 1
               AND expires_at_ms > ?3
             ORDER BY approved_at_ms ASC, id ASC",
        )?;
        let rows = stmt.query_map(
            params![
                workspace_id.as_str(),
                ApprovalStatus::Approved.as_str(),
                StoreError::encode_timestamp(now, "waivers", "expires_at_ms")?,
            ],
            parse_waiver_record_row,
        )?;
        let mut out = Vec::new();
        for row in rows {
            let record = row??;
            if let WaiverRecordState::Approved { waiver } = record.state {
                out.push(waiver);
            }
        }
        Ok(out)
    }

    pub fn list_all_waivers(
        &self,
        workspace_id: &WorkspaceId,
    ) -> Result<Vec<WaiverRecord>, StoreError> {
        let mut stmt = self.conn.prepare(
            "SELECT id, workspace_id, node_id, rule, reason, scope_files_json, status,
                    requested_at_ms, expires_at_ms, approved_by_boss, approved_at_ms,
                    approval_rationale, rejected_reason, decided_at_ms
             FROM waivers
             WHERE workspace_id = ?1
             ORDER BY requested_at_ms ASC, id ASC",
        )?;
        let rows = stmt.query_map([workspace_id.as_str()], parse_waiver_record_row)?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row??);
        }
        Ok(out)
    }
}

fn encode_scope_files(scope_files: &[RelFilePath]) -> Result<String, StoreError> {
    let files_raw: Vec<&str> = scope_files.iter().map(RelFilePath::as_str).collect();
    serde_json::to_string(&files_raw).map_err(|source| StoreError::Json {
        context: "waivers.scope_files_json",
        source,
    })
}

fn parse_delete_approval_row(
    row: &Row<'_>,
) -> rusqlite::Result<Result<DirectoryDeleteApproval, StoreError>> {
    let raw_id: String = row.get(0)?;
    let raw_ws: String = row.get(1)?;
    let raw_req_by: String = row.get(2)?;
    let raw_path: String = row.get(3)?;
    let raw_target_node: Option<String> = row.get(4)?;
    let raw_non_empty: i64 = row.get(5)?;
    let raw_managed: i64 = row.get(6)?;
    let raw_count: i64 = row.get(7)?;
    let raw_reason: String = row.get(8)?;
    let raw_status: String = row.get(9)?;
    let raw_note: Option<String> = row.get(10)?;
    let raw_decided_ms: Option<i64> = row.get(11)?;
    let created_ms: i64 = row.get(12)?;

    let parsed = (|| -> Result<DirectoryDeleteApproval, StoreError> {
        let t = "directory_delete_approvals";
        let target_node_id = match raw_target_node {
            Some(nid) => Some(NodeId::parse(&nid).map_err(|e| StoreError::CorruptRecord {
                table: t,
                column: "target_node_id",
                detail: e.to_string(),
            })?),
            None => None,
        };
        let decision_note = match raw_note {
            Some(n) => Some(
                NonEmptyText::parse(&n).map_err(|e| StoreError::CorruptRecord {
                    table: t,
                    column: "decision_note",
                    detail: e.to_string(),
                })?,
            ),
            None => None,
        };
        let status =
            ApprovalStatus::parse(&raw_status).ok_or_else(|| StoreError::CorruptRecord {
                table: t,
                column: "status",
                detail: format!("unknown status '{raw_status}'"),
            })?;
        let decided_at = match raw_decided_ms {
            Some(ms) => Some(StoreError::decode_timestamp(ms, t, "decided_at_ms")?),
            None => None,
        };
        Ok(DirectoryDeleteApproval {
            id: ApprovalId::parse(&raw_id).map_err(|e| StoreError::CorruptRecord {
                table: t,
                column: "id",
                detail: e.to_string(),
            })?,
            workspace_id: WorkspaceId::parse(&raw_ws).map_err(|e| StoreError::CorruptRecord {
                table: t,
                column: "workspace_id",
                detail: e.to_string(),
            })?,
            requested_by_node: NodeId::parse(&raw_req_by).map_err(|e| {
                StoreError::CorruptRecord {
                    table: t,
                    column: "requested_by_node",
                    detail: e.to_string(),
                }
            })?,
            target_rel_path: RelDirPath::parse(&raw_path).map_err(|e| {
                StoreError::CorruptRecord {
                    table: t,
                    column: "target_rel_path",
                    detail: e.to_string(),
                }
            })?,
            target_node_id,
            is_non_empty: raw_non_empty != 0,
            is_managed: raw_managed != 0,
            file_count: StoreError::decode_u64(raw_count, t, "file_count")?,
            reason: NonEmptyText::parse(&raw_reason).map_err(|e| StoreError::CorruptRecord {
                table: t,
                column: "reason",
                detail: e.to_string(),
            })?,
            status,
            decision_note,
            decided_at,
            created_at: StoreError::decode_timestamp(created_ms, t, "created_at_ms")?,
        })
    })();

    Ok(parsed)
}

fn decode_waiver_request(
    row: &Row<'_>,
) -> rusqlite::Result<Result<(WorkspaceId, WaiverRequest), StoreError>> {
    let raw_id: String = row.get(0)?;
    let raw_ws: String = row.get(1)?;
    let raw_node: String = row.get(2)?;
    let raw_rule: String = row.get(3)?;
    let raw_reason: String = row.get(4)?;
    let scope_json: String = row.get(5)?;
    let requested_ms: i64 = row.get(7)?;
    let expires_ms: i64 = row.get(8)?;

    let parsed = (|| -> Result<(WorkspaceId, WaiverRequest), StoreError> {
        let t = "waivers";
        let raw_files: Vec<String> =
            serde_json::from_str(&scope_json).map_err(|source| StoreError::Json {
                context: "waivers.scope_files_json",
                source,
            })?;
        let mut scope_files = Vec::with_capacity(raw_files.len());
        for f in raw_files {
            scope_files.push(
                RelFilePath::parse(&f).map_err(|e| StoreError::CorruptRecord {
                    table: t,
                    column: "scope_files_json",
                    detail: e.to_string(),
                })?,
            );
        }
        let workspace_id = WorkspaceId::parse(&raw_ws).map_err(|e| StoreError::CorruptRecord {
            table: t,
            column: "workspace_id",
            detail: e.to_string(),
        })?;
        let request = WaiverRequest::new(WaiverRequestParams {
            id: WaiverId::parse(&raw_id).map_err(|e| StoreError::CorruptRecord {
                table: t,
                column: "id",
                detail: e.to_string(),
            })?,
            node_id: NodeId::parse(&raw_node).map_err(|e| StoreError::CorruptRecord {
                table: t,
                column: "node_id",
                detail: e.to_string(),
            })?,
            rule: NonEmptyText::parse(&raw_rule).map_err(|e| StoreError::CorruptRecord {
                table: t,
                column: "rule",
                detail: e.to_string(),
            })?,
            reason: NonEmptyText::parse(&raw_reason).map_err(|e| StoreError::CorruptRecord {
                table: t,
                column: "reason",
                detail: e.to_string(),
            })?,
            scope_files,
            expires_at: StoreError::decode_timestamp(expires_ms, t, "expires_at_ms")?,
            requested_at: StoreError::decode_timestamp(requested_ms, t, "requested_at_ms")?,
        })
        .map_err(|e| StoreError::CorruptRecord {
            table: t,
            column: "waiver",
            detail: e.to_string(),
        })?;
        Ok((workspace_id, request))
    })();

    Ok(parsed)
}

fn parse_waiver_record_row(row: &Row<'_>) -> rusqlite::Result<Result<WaiverRecord, StoreError>> {
    let base = decode_waiver_request(row)?;
    let raw_status: String = row.get(6)?;
    let approved_by_boss: i64 = row.get(9)?;
    let raw_approved_ms: Option<i64> = row.get(10)?;
    let raw_rationale: Option<String> = row.get(11)?;
    let raw_rejected: Option<String> = row.get(12)?;
    let raw_decided_ms: Option<i64> = row.get(13)?;

    let parsed = (|| -> Result<WaiverRecord, StoreError> {
        let t = "waivers";
        let (workspace_id, request) = base?;
        let status =
            ApprovalStatus::parse(&raw_status).ok_or_else(|| StoreError::CorruptRecord {
                table: t,
                column: "status",
                detail: format!("unknown status '{raw_status}'"),
            })?;

        let state = match status {
            ApprovalStatus::PendingBoss => WaiverRecordState::PendingBoss { request },
            ApprovalStatus::Approved => {
                if approved_by_boss == 0 {
                    return Err(StoreError::CorruptRecord {
                        table: t,
                        column: "approved_by_boss",
                        detail: "approved waiver missing BOSS approval flag".to_owned(),
                    });
                }
                let approved_ms = raw_approved_ms.ok_or_else(|| StoreError::CorruptRecord {
                    table: t,
                    column: "approved_at_ms",
                    detail: "missing approved_at_ms on approved waiver".to_owned(),
                })?;
                let rationale_str = raw_rationale.ok_or_else(|| StoreError::CorruptRecord {
                    table: t,
                    column: "approval_rationale",
                    detail: "missing approval_rationale on approved waiver".to_owned(),
                })?;
                let approved_at = StoreError::decode_timestamp(approved_ms, t, "approved_at_ms")?;
                let rationale =
                    NonEmptyText::parse(&rationale_str).map_err(|e| StoreError::CorruptRecord {
                        table: t,
                        column: "approval_rationale",
                        detail: e.to_string(),
                    })?;
                let boss_identity = SenderIdentity::boss(BossTrigger::TriageApproval, None);
                let proof =
                    BossApprovalProof::issue_by_boss(&boss_identity, rationale, approved_at)
                        .map_err(|e| StoreError::CorruptRecord {
                            table: t,
                            column: "approved_by_boss",
                            detail: e.to_string(),
                        })?;
                let waiver =
                    Waiver::approve(request, proof).map_err(|e| StoreError::CorruptRecord {
                        table: t,
                        column: "waiver",
                        detail: e.to_string(),
                    })?;
                WaiverRecordState::Approved { waiver }
            }
            ApprovalStatus::Rejected => {
                let reason_str = raw_rejected.ok_or_else(|| StoreError::CorruptRecord {
                    table: t,
                    column: "rejected_reason",
                    detail: "missing rejected_reason on rejected waiver".to_owned(),
                })?;
                let decided_ms = raw_decided_ms.ok_or_else(|| StoreError::CorruptRecord {
                    table: t,
                    column: "decided_at_ms",
                    detail: "missing decided_at_ms on rejected waiver".to_owned(),
                })?;
                WaiverRecordState::Rejected {
                    request,
                    rejected_reason: NonEmptyText::parse(&reason_str).map_err(|e| {
                        StoreError::CorruptRecord {
                            table: t,
                            column: "rejected_reason",
                            detail: e.to_string(),
                        }
                    })?,
                    decided_at: StoreError::decode_timestamp(decided_ms, t, "decided_at_ms")?,
                }
            }
        };

        Ok(WaiverRecord {
            workspace_id,
            state,
        })
    })();

    Ok(parsed)
}
