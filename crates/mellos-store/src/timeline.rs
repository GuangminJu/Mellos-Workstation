use mellos_core::data::node::NodeId;
use mellos_core::data::text::{NonEmptyText, TextError};
use mellos_core::data::thought::ThoughtId;
use mellos_core::data::timestamp::TimestampMs;
use mellos_core::data::waiver::WaiverId;
use mellos_core::data::work_order::{OrderGroupId, WorkOrderId};
use rusqlite::{Connection, Row, params};
use serde::Serialize;

use crate::error::StoreError;
use crate::workspaces::WorkspaceId;

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
#[serde(transparent)]
pub struct TimelineEntryId(NonEmptyText);

impl TimelineEntryId {
    pub fn parse(raw: &str) -> Result<Self, TextError> {
        Ok(Self(NonEmptyText::parse(raw)?))
    }

    #[must_use]
    pub fn as_str(&self) -> &str {
        self.0.as_str()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum TimelineEventKind {
    ThoughtRaised,
    BossRuling,
    ConflictRuled,
    WaiverDecided,
    DirectoryApproval,
    OrderCompleted,
    CommitLanded,
}

impl TimelineEventKind {
    #[must_use]
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim() {
            "thought_raised" => Some(Self::ThoughtRaised),
            "boss_ruling" => Some(Self::BossRuling),
            "conflict_ruled" => Some(Self::ConflictRuled),
            "waiver_decided" => Some(Self::WaiverDecided),
            "directory_approval" => Some(Self::DirectoryApproval),
            "order_completed" => Some(Self::OrderCompleted),
            "commit_landed" => Some(Self::CommitLanded),
            _ => None,
        }
    }

    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::ThoughtRaised => "thought_raised",
            Self::BossRuling => "boss_ruling",
            Self::ConflictRuled => "conflict_ruled",
            Self::WaiverDecided => "waiver_decided",
            Self::DirectoryApproval => "directory_approval",
            Self::OrderCompleted => "order_completed",
            Self::CommitLanded => "commit_landed",
        }
    }
}

/// Causal decision timeline entry linking Yellow/Red thought -> BOSS ruling -> work order -> commit hash.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct DecisionTimelineEntry {
    pub id: TimelineEntryId,
    pub workspace_id: WorkspaceId,
    pub branch: NonEmptyText,
    pub node_id: NodeId,
    pub kind: TimelineEventKind,
    pub summary: NonEmptyText,
    pub thought_id: Option<ThoughtId>,
    pub work_order_id: Option<WorkOrderId>,
    pub group_id: Option<OrderGroupId>,
    pub waiver_id: Option<WaiverId>,
    pub commit_hash: Option<NonEmptyText>,
    pub actor_label: NonEmptyText,
    pub created_at: TimestampMs,
}

#[derive(Debug)]
pub struct TimelineRepository<'conn> {
    conn: &'conn Connection,
}

impl<'conn> TimelineRepository<'conn> {
    #[must_use]
    pub const fn new(conn: &'conn Connection) -> Self {
        Self { conn }
    }

    pub fn append(&self, entry: &DecisionTimelineEntry) -> Result<(), StoreError> {
        self.conn.execute(
            "INSERT INTO decision_timeline (
                id, workspace_id, branch, node_id, kind, summary,
                thought_id, work_order_id, group_id, waiver_id,
                commit_hash, actor_label, created_at_ms
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)",
            params![
                entry.id.as_str(),
                entry.workspace_id.as_str(),
                entry.branch.as_str(),
                entry.node_id.as_str(),
                entry.kind.as_str(),
                entry.summary.as_str(),
                entry.thought_id.as_ref().map(ThoughtId::as_str),
                entry.work_order_id.as_ref().map(WorkOrderId::as_str),
                entry.group_id.as_ref().map(OrderGroupId::as_str),
                entry.waiver_id.as_ref().map(WaiverId::as_str),
                entry.commit_hash.as_ref().map(NonEmptyText::as_str),
                entry.actor_label.as_str(),
                entry.created_at.as_epoch_ms().cast_signed(),
            ],
        )?;
        Ok(())
    }

    pub fn attach_commit_hash(
        &self,
        id: &TimelineEntryId,
        commit_hash: &NonEmptyText,
    ) -> Result<(), StoreError> {
        let affected = self.conn.execute(
            "UPDATE decision_timeline SET commit_hash = ?1 WHERE id = ?2",
            params![commit_hash.as_str(), id.as_str()],
        )?;
        if affected == 0 {
            return Err(StoreError::NotFound {
                table: "decision_timeline",
            });
        }
        Ok(())
    }

    pub fn list_for_workspace(
        &self,
        workspace_id: &WorkspaceId,
    ) -> Result<Vec<DecisionTimelineEntry>, StoreError> {
        let mut stmt = self.conn.prepare(
            "SELECT id, workspace_id, branch, node_id, kind, summary,
                    thought_id, work_order_id, group_id, waiver_id,
                    commit_hash, actor_label, created_at_ms
             FROM decision_timeline
             WHERE workspace_id = ?1
             ORDER BY created_at_ms ASC, id ASC",
        )?;
        let rows = stmt.query_map([workspace_id.as_str()], parse_timeline_row)?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row??);
        }
        Ok(out)
    }

    pub fn list_by_thought(
        &self,
        workspace_id: &WorkspaceId,
        thought_id: &ThoughtId,
    ) -> Result<Vec<DecisionTimelineEntry>, StoreError> {
        let mut stmt = self.conn.prepare(
            "SELECT id, workspace_id, branch, node_id, kind, summary,
                    thought_id, work_order_id, group_id, waiver_id,
                    commit_hash, actor_label, created_at_ms
             FROM decision_timeline
             WHERE workspace_id = ?1 AND thought_id = ?2
             ORDER BY created_at_ms ASC, id ASC",
        )?;
        let rows = stmt.query_map(
            params![workspace_id.as_str(), thought_id.as_str()],
            parse_timeline_row,
        )?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row??);
        }
        Ok(out)
    }
}

fn parse_timeline_row(
    row: &Row<'_>,
) -> rusqlite::Result<Result<DecisionTimelineEntry, StoreError>> {
    let raw_id: String = row.get(0)?;
    let raw_ws: String = row.get(1)?;
    let raw_branch: String = row.get(2)?;
    let raw_node: String = row.get(3)?;
    let raw_kind: String = row.get(4)?;
    let raw_summary: String = row.get(5)?;
    let raw_thought: Option<String> = row.get(6)?;
    let raw_order: Option<String> = row.get(7)?;
    let raw_group: Option<String> = row.get(8)?;
    let raw_waiver: Option<String> = row.get(9)?;
    let raw_commit: Option<String> = row.get(10)?;
    let raw_actor: String = row.get(11)?;
    let created_ms: i64 = row.get(12)?;

    let parsed = (|| -> Result<DecisionTimelineEntry, StoreError> {
        let kind = TimelineEventKind::parse(&raw_kind).ok_or_else(|| StoreError::CorruptRecord {
            table: "decision_timeline",
            column: "kind",
            detail: format!("unknown kind '{raw_kind}'"),
        })?;
        let thought_id = match raw_thought {
            Some(v) => Some(ThoughtId::parse(&v).map_err(|e| StoreError::CorruptRecord {
                table: "decision_timeline",
                column: "thought_id",
                detail: e.to_string(),
            })?),
            None => None,
        };
        let work_order_id = match raw_order {
            Some(v) => Some(WorkOrderId::parse(&v).map_err(|e| StoreError::CorruptRecord {
                table: "decision_timeline",
                column: "work_order_id",
                detail: e.to_string(),
            })?),
            None => None,
        };
        let group_id = match raw_group {
            Some(v) => Some(OrderGroupId::parse(&v).map_err(|e| StoreError::CorruptRecord {
                table: "decision_timeline",
                column: "group_id",
                detail: e.to_string(),
            })?),
            None => None,
        };
        let waiver_id = match raw_waiver {
            Some(v) => Some(WaiverId::parse(&v).map_err(|e| StoreError::CorruptRecord {
                table: "decision_timeline",
                column: "waiver_id",
                detail: e.to_string(),
            })?),
            None => None,
        };
        let commit_hash = match raw_commit {
            Some(v) => Some(NonEmptyText::parse(&v).map_err(|e| StoreError::CorruptRecord {
                table: "decision_timeline",
                column: "commit_hash",
                detail: e.to_string(),
            })?),
            None => None,
        };

        Ok(DecisionTimelineEntry {
            id: TimelineEntryId::parse(&raw_id).map_err(|e| StoreError::CorruptRecord {
                table: "decision_timeline",
                column: "id",
                detail: e.to_string(),
            })?,
            workspace_id: WorkspaceId::parse(&raw_ws).map_err(|e| StoreError::CorruptRecord {
                table: "decision_timeline",
                column: "workspace_id",
                detail: e.to_string(),
            })?,
            branch: NonEmptyText::parse(&raw_branch).map_err(|e| StoreError::CorruptRecord {
                table: "decision_timeline",
                column: "branch",
                detail: e.to_string(),
            })?,
            node_id: NodeId::parse(&raw_node).map_err(|e| StoreError::CorruptRecord {
                table: "decision_timeline",
                column: "node_id",
                detail: e.to_string(),
            })?,
            kind,
            summary: NonEmptyText::parse(&raw_summary).map_err(|e| StoreError::CorruptRecord {
                table: "decision_timeline",
                column: "summary",
                detail: e.to_string(),
            })?,
            thought_id,
            work_order_id,
            group_id,
            waiver_id,
            commit_hash,
            actor_label: NonEmptyText::parse(&raw_actor).map_err(|e| StoreError::CorruptRecord {
                table: "decision_timeline",
                column: "actor_label",
                detail: e.to_string(),
            })?,
            created_at: TimestampMs::from_epoch_ms(created_ms.cast_unsigned()),
        })
    })();

    Ok(parsed)
}
