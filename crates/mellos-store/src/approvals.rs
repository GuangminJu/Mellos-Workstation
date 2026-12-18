use mellos_core::data::node::NodeId;
use mellos_core::data::paths::{RelDirPath, RelFilePath};
use mellos_core::data::text::{NonEmptyText, TextError};
use mellos_core::data::timestamp::TimestampMs;
use mellos_core::data::waiver::{PersistedWaiverParams, Waiver, WaiverId};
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
                approval.file_count.cast_signed(),
                approval.reason.as_str(),
                approval.status.as_str(),
                approval.decision_note.as_ref().map(NonEmptyText::as_str),
                approval
                    .decided_at
                    .map(|ts| ts.as_epoch_ms().cast_signed()),
                approval.created_at.as_epoch_ms().cast_signed(),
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
                decided_at.as_epoch_ms().cast_signed(),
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

    /// Persists a BOSS-approved `Waiver` for auditability and runtime enforcement across restarts.
    pub fn insert_waiver(
        &self,
        workspace_id: &WorkspaceId,
        waiver: &Waiver,
        created_at: TimestampMs,
    ) -> Result<(), StoreError> {
        let files_raw: Vec<&str> = waiver
            .scope_files()
            .iter()
            .map(RelFilePath::as_str)
            .collect();
        let scope_json = serde_json::to_string(&files_raw).map_err(|source| StoreError::Json {
            context: "waivers.scope_files_json",
            source,
        })?;
        self.conn.execute(
            "INSERT INTO waivers (
                id, workspace_id, node_id, rule, reason, scope_files_json,
                approved_by_boss, approved_at_ms, approval_rationale, expires_at_ms, created_at_ms
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, 1, ?7, ?8, ?9, ?10)",
            params![
                waiver.id().as_str(),
                workspace_id.as_str(),
                waiver.node_id().as_str(),
                waiver.rule().as_str(),
                waiver.reason().as_str(),
                scope_json,
                waiver.approved_at().as_epoch_ms().cast_signed(),
                waiver.approval_rationale().as_str(),
                waiver.expires_at().as_epoch_ms().cast_signed(),
                created_at.as_epoch_ms().cast_signed(),
            ],
        )?;
        Ok(())
    }

    pub fn list_active_waivers(
        &self,
        workspace_id: &WorkspaceId,
        now: TimestampMs,
    ) -> Result<Vec<Waiver>, StoreError> {
        let mut stmt = self.conn.prepare(
            "SELECT id, node_id, rule, reason, scope_files_json,
                    approved_by_boss, approved_at_ms, approval_rationale, expires_at_ms
             FROM waivers
             WHERE workspace_id = ?1 AND expires_at_ms > ?2
             ORDER BY approved_at_ms ASC, id ASC",
        )?;
        let rows = stmt.query_map(
            params![workspace_id.as_str(), now.as_epoch_ms().cast_signed()],
            parse_waiver_row,
        )?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row??);
        }
        Ok(out)
    }

    pub fn list_all_waivers(&self, workspace_id: &WorkspaceId) -> Result<Vec<Waiver>, StoreError> {
        let mut stmt = self.conn.prepare(
            "SELECT id, node_id, rule, reason, scope_files_json,
                    approved_by_boss, approved_at_ms, approval_rationale, expires_at_ms
             FROM waivers
             WHERE workspace_id = ?1
             ORDER BY approved_at_ms ASC, id ASC",
        )?;
        let rows = stmt.query_map([workspace_id.as_str()], parse_waiver_row)?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row??);
        }
        Ok(out)
    }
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
        let target_node_id = match raw_target_node {
            Some(nid) => Some(NodeId::parse(&nid).map_err(|e| StoreError::CorruptRecord {
                table: "directory_delete_approvals",
                column: "target_node_id",
                detail: e.to_string(),
            })?),
            None => None,
        };
        let decision_note = match raw_note {
            Some(n) => Some(NonEmptyText::parse(&n).map_err(|e| StoreError::CorruptRecord {
                table: "directory_delete_approvals",
                column: "decision_note",
                detail: e.to_string(),
            })?),
            None => None,
        };
        let status = ApprovalStatus::parse(&raw_status).ok_or_else(|| StoreError::CorruptRecord {
            table: "directory_delete_approvals",
            column: "status",
            detail: format!("unknown status '{raw_status}'"),
        })?;
        Ok(DirectoryDeleteApproval {
            id: ApprovalId::parse(&raw_id).map_err(|e| StoreError::CorruptRecord {
                table: "directory_delete_approvals",
                column: "id",
                detail: e.to_string(),
            })?,
            workspace_id: WorkspaceId::parse(&raw_ws).map_err(|e| StoreError::CorruptRecord {
                table: "directory_delete_approvals",
                column: "workspace_id",
                detail: e.to_string(),
            })?,
            requested_by_node: NodeId::parse(&raw_req_by).map_err(|e| {
                StoreError::CorruptRecord {
                    table: "directory_delete_approvals",
                    column: "requested_by_node",
                    detail: e.to_string(),
                }
            })?,
            target_rel_path: RelDirPath::parse(&raw_path).map_err(|e| {
                StoreError::CorruptRecord {
                    table: "directory_delete_approvals",
                    column: "target_rel_path",
                    detail: e.to_string(),
                }
            })?,
            target_node_id,
            is_non_empty: raw_non_empty != 0,
            is_managed: raw_managed != 0,
            file_count: raw_count.cast_unsigned(),
            reason: NonEmptyText::parse(&raw_reason).map_err(|e| StoreError::CorruptRecord {
                table: "directory_delete_approvals",
                column: "reason",
                detail: e.to_string(),
            })?,
            status,
            decision_note,
            decided_at: raw_decided_ms.map(|ms| TimestampMs::from_epoch_ms(ms.cast_unsigned())),
            created_at: TimestampMs::from_epoch_ms(created_ms.cast_unsigned()),
        })
    })();

    Ok(parsed)
}

fn parse_waiver_row(row: &Row<'_>) -> rusqlite::Result<Result<Waiver, StoreError>> {
    let raw_id: String = row.get(0)?;
    let raw_node: String = row.get(1)?;
    let raw_rule: String = row.get(2)?;
    let raw_reason: String = row.get(3)?;
    let scope_json: String = row.get(4)?;
    let approved_by_boss: i64 = row.get(5)?;
    let approved_ms: i64 = row.get(6)?;
    let raw_rationale: String = row.get(7)?;
    let expires_ms: i64 = row.get(8)?;

    let parsed = (|| -> Result<Waiver, StoreError> {
        let raw_files: Vec<String> =
            serde_json::from_str(&scope_json).map_err(|source| StoreError::Json {
                context: "waivers.scope_files_json",
                source,
            })?;
        let mut scope_files = Vec::with_capacity(raw_files.len());
        for f in raw_files {
            scope_files.push(RelFilePath::parse(&f).map_err(|e| StoreError::CorruptRecord {
                table: "waivers",
                column: "scope_files_json",
                detail: e.to_string(),
            })?);
        }

        Waiver::from_verified_storage(
            PersistedWaiverParams {
                id: WaiverId::parse(&raw_id).map_err(|e| StoreError::CorruptRecord {
                    table: "waivers",
                    column: "id",
                    detail: e.to_string(),
                })?,
                node_id: NodeId::parse(&raw_node).map_err(|e| StoreError::CorruptRecord {
                    table: "waivers",
                    column: "node_id",
                    detail: e.to_string(),
                })?,
                rule: NonEmptyText::parse(&raw_rule).map_err(|e| StoreError::CorruptRecord {
                    table: "waivers",
                    column: "rule",
                    detail: e.to_string(),
                })?,
                reason: NonEmptyText::parse(&raw_reason).map_err(|e| StoreError::CorruptRecord {
                    table: "waivers",
                    column: "reason",
                    detail: e.to_string(),
                })?,
                scope_files,
                approved_at: TimestampMs::from_epoch_ms(approved_ms.cast_unsigned()),
                approval_rationale: NonEmptyText::parse(&raw_rationale).map_err(|e| {
                    StoreError::CorruptRecord {
                        table: "waivers",
                        column: "approval_rationale",
                        detail: e.to_string(),
                    }
                })?,
                expires_at: TimestampMs::from_epoch_ms(expires_ms.cast_unsigned()),
            },
            approved_by_boss != 0,
        )
        .map_err(|e| StoreError::CorruptRecord {
            table: "waivers",
            column: "waiver",
            detail: e.to_string(),
        })
    })();

    Ok(parsed)
}
