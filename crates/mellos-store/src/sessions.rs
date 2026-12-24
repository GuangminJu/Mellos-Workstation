use mellos_core::data::node::{AgentKind, NodeId};
use mellos_core::data::runtime::NodeRuntimeState;
use mellos_core::data::text::NonEmptyText;
use mellos_core::data::timestamp::TimestampMs;
use mellos_core::data::workspace::WorkspaceId;
use rusqlite::{Connection, Row, params};

use crate::error::StoreError;

/// A unit's last session: what continues it, and what it last said about itself.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionRecord {
    pub workspace_id: WorkspaceId,
    pub node_id: NodeId,
    pub agent: AgentKind,
    pub session_id: Option<NonEmptyText>,
    pub runtime_state: NodeRuntimeState,
    pub status_summary: Option<NonEmptyText>,
    pub status_at: Option<TimestampMs>,
    pub updated_at: TimestampMs,
}

#[derive(Debug)]
pub struct SessionRepository<'conn> {
    conn: &'conn Connection,
}

impl<'conn> SessionRepository<'conn> {
    #[must_use]
    pub const fn new(conn: &'conn Connection) -> Self {
        Self { conn }
    }

    pub fn upsert(&self, record: &SessionRecord) -> Result<(), StoreError> {
        let status_at_ms = record
            .status_at
            .map(|at| StoreError::encode_timestamp(at, "sessions", "status_at_ms"))
            .transpose()?;
        self.conn.execute(
            "INSERT INTO sessions (
                workspace_id, node_id, agent, session_id, runtime_state,
                status_summary, status_at_ms, updated_at_ms
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
             ON CONFLICT(workspace_id, node_id) DO UPDATE SET
                agent = excluded.agent,
                session_id = excluded.session_id,
                runtime_state = excluded.runtime_state,
                status_summary = excluded.status_summary,
                status_at_ms = excluded.status_at_ms,
                updated_at_ms = excluded.updated_at_ms",
            params![
                record.workspace_id.as_str(),
                record.node_id.as_str(),
                record.agent.as_str(),
                record.session_id.as_ref().map(NonEmptyText::as_str),
                record.runtime_state.as_str(),
                record.status_summary.as_ref().map(NonEmptyText::as_str),
                status_at_ms,
                StoreError::encode_timestamp(record.updated_at, "sessions", "updated_at_ms")?,
            ],
        )?;
        Ok(())
    }

    pub fn list_for_workspace(
        &self,
        workspace_id: &WorkspaceId,
    ) -> Result<Vec<SessionRecord>, StoreError> {
        let mut stmt = self.conn.prepare(
            "SELECT workspace_id, node_id, agent, session_id, runtime_state,
                    status_summary, status_at_ms, updated_at_ms
             FROM sessions
             WHERE workspace_id = ?1
             ORDER BY node_id ASC",
        )?;
        let rows = stmt.query_map([workspace_id.as_str()], parse_session_row)?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row??);
        }
        Ok(out)
    }

    /// Stores that a unit no longer in the project does not run.
    pub fn mark_dormant(
        &self,
        workspace_id: &WorkspaceId,
        node_id: &NodeId,
        at: TimestampMs,
    ) -> Result<(), StoreError> {
        self.conn.execute(
            "UPDATE sessions SET runtime_state = ?1, updated_at_ms = ?2
             WHERE workspace_id = ?3 AND node_id = ?4",
            params![
                NodeRuntimeState::Dormant.as_str(),
                StoreError::encode_timestamp(at, "sessions", "updated_at_ms")?,
                workspace_id.as_str(),
                node_id.as_str(),
            ],
        )?;
        Ok(())
    }

    /// Stores that no unit of any project runs.
    pub fn mark_running_dormant(&self, at: TimestampMs) -> Result<usize, StoreError> {
        let affected = self.conn.execute(
            "UPDATE sessions SET runtime_state = ?1, updated_at_ms = ?2
             WHERE runtime_state NOT IN (?1, ?3)",
            params![
                NodeRuntimeState::Dormant.as_str(),
                StoreError::encode_timestamp(at, "sessions", "updated_at_ms")?,
                NodeRuntimeState::Crashed.as_str(),
            ],
        )?;
        Ok(affected)
    }
}

fn corrupt(column: &'static str, detail: &dyn std::fmt::Display) -> StoreError {
    StoreError::CorruptRecord {
        table: "sessions",
        column,
        detail: detail.to_string(),
    }
}

fn parse_optional_text(
    raw: Option<String>,
    column: &'static str,
) -> Result<Option<NonEmptyText>, StoreError> {
    raw.map(|text| NonEmptyText::parse(&text).map_err(|e| corrupt(column, &e)))
        .transpose()
}

fn parse_session_row(row: &Row<'_>) -> rusqlite::Result<Result<SessionRecord, StoreError>> {
    let raw_ws: String = row.get(0)?;
    let raw_node: String = row.get(1)?;
    let raw_agent: String = row.get(2)?;
    let raw_session_id: Option<String> = row.get(3)?;
    let raw_runtime: String = row.get(4)?;
    let raw_summary: Option<String> = row.get(5)?;
    let status_at_ms: Option<i64> = row.get(6)?;
    let updated_ms: i64 = row.get(7)?;

    let parsed = (|| -> Result<SessionRecord, StoreError> {
        Ok(SessionRecord {
            workspace_id: WorkspaceId::parse(&raw_ws).map_err(|e| corrupt("workspace_id", &e))?,
            node_id: NodeId::parse(&raw_node).map_err(|e| corrupt("node_id", &e))?,
            agent: AgentKind::parse(&raw_agent).map_err(|e| corrupt("agent", &e))?,
            session_id: parse_optional_text(raw_session_id, "session_id")?,
            runtime_state: NodeRuntimeState::parse(&raw_runtime).ok_or_else(|| {
                corrupt(
                    "runtime_state",
                    &format_args!("unknown runtime state '{raw_runtime}'"),
                )
            })?,
            status_summary: parse_optional_text(raw_summary, "status_summary")?,
            status_at: status_at_ms
                .map(|ms| StoreError::decode_timestamp(ms, "sessions", "status_at_ms"))
                .transpose()?,
            updated_at: StoreError::decode_timestamp(updated_ms, "sessions", "updated_at_ms")?,
        })
    })();
    Ok(parsed)
}
