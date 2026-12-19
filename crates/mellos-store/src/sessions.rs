use mellos_core::data::node::{AgentKind, NodeId};
use mellos_core::data::text::NonEmptyText;
use mellos_core::data::thought::{NodeGateState, NodeRuntimeState, ThoughtId};
use mellos_core::data::timestamp::TimestampMs;
use rusqlite::{Connection, OptionalExtension, Row, params};
use serde::Serialize;

use crate::error::StoreError;
use crate::workspaces::WorkspaceId;

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize)]
pub struct SessionKey {
    pub workspace_id: WorkspaceId,
    pub branch: NonEmptyText,
    pub node_id: NodeId,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SessionRecord {
    pub key: SessionKey,
    pub agent: AgentKind,
    pub session_id: Option<NonEmptyText>,
    pub last_seen_commit: Option<NonEmptyText>,
    pub base_commit: Option<NonEmptyText>,
    pub handoff_summary: Option<NonEmptyText>,
    pub runtime_state: NodeRuntimeState,
    pub gate_state: NodeGateState,
    pub crash_recovery_pending: bool,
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
        let (gate_kind, gate_thought_id, gate_reason) = encode_gate_state(&record.gate_state);
        self.conn.execute(
            "INSERT INTO sessions (
                workspace_id, branch, node_id, agent, session_id, last_seen_commit,
                handoff_summary, runtime_state, gate_state_kind, gate_thought_id,
                gate_reason, crash_recovery_pending, updated_at_ms, base_commit
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14)
             ON CONFLICT(workspace_id, branch, node_id) DO UPDATE SET
                agent = excluded.agent,
                session_id = excluded.session_id,
                last_seen_commit = excluded.last_seen_commit,
                base_commit = excluded.base_commit,
                handoff_summary = excluded.handoff_summary,
                runtime_state = excluded.runtime_state,
                gate_state_kind = excluded.gate_state_kind,
                gate_thought_id = excluded.gate_thought_id,
                gate_reason = excluded.gate_reason,
                crash_recovery_pending = excluded.crash_recovery_pending,
                updated_at_ms = excluded.updated_at_ms",
            params![
                record.key.workspace_id.as_str(),
                record.key.branch.as_str(),
                record.key.node_id.as_str(),
                record.agent.as_str(),
                record.session_id.as_ref().map(NonEmptyText::as_str),
                record.last_seen_commit.as_ref().map(NonEmptyText::as_str),
                record.handoff_summary.as_ref().map(NonEmptyText::as_str),
                record.runtime_state.as_str(),
                gate_kind,
                gate_thought_id,
                gate_reason,
                i64::from(record.crash_recovery_pending),
                StoreError::encode_timestamp(record.updated_at, "sessions", "updated_at_ms")?,
                record.base_commit.as_ref().map(NonEmptyText::as_str),
            ],
        )?;
        Ok(())
    }

    pub fn get(&self, key: &SessionKey) -> Result<Option<SessionRecord>, StoreError> {
        let mut stmt = self.conn.prepare(
            "SELECT workspace_id, branch, node_id, agent, session_id, last_seen_commit,
                    handoff_summary, runtime_state, gate_state_kind, gate_thought_id,
                    gate_reason, crash_recovery_pending, updated_at_ms, base_commit
             FROM sessions
             WHERE workspace_id = ?1 AND branch = ?2 AND node_id = ?3",
        )?;
        let raw = stmt
            .query_row(
                params![
                    key.workspace_id.as_str(),
                    key.branch.as_str(),
                    key.node_id.as_str()
                ],
                parse_session_row,
            )
            .optional()?;
        raw.transpose()
    }

    pub fn list_for_branch(
        &self,
        workspace_id: &WorkspaceId,
        branch: &NonEmptyText,
    ) -> Result<Vec<SessionRecord>, StoreError> {
        let mut stmt = self.conn.prepare(
            "SELECT workspace_id, branch, node_id, agent, session_id, last_seen_commit,
                    handoff_summary, runtime_state, gate_state_kind, gate_thought_id,
                    gate_reason, crash_recovery_pending, updated_at_ms, base_commit
             FROM sessions
             WHERE workspace_id = ?1 AND branch = ?2
             ORDER BY node_id ASC",
        )?;
        let rows = stmt.query_map(
            params![workspace_id.as_str(), branch.as_str()],
            parse_session_row,
        )?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row??);
        }
        Ok(out)
    }

    /// Returns the branch of the most recently launched session (`session_id IS NOT NULL`)
    /// for `(workspace_id, node_id)` across all branches, used to guard `ContinueLastInDir`
    /// against resuming a conversation from another branch in `single_worktree` mode.
    pub fn latest_launched_branch_for_node(
        &self,
        workspace_id: &WorkspaceId,
        node_id: &NodeId,
    ) -> Result<Option<NonEmptyText>, StoreError> {
        let mut stmt = self.conn.prepare(
            "SELECT branch
             FROM sessions
             WHERE workspace_id = ?1 AND node_id = ?2 AND session_id IS NOT NULL
             ORDER BY updated_at_ms DESC, branch ASC
             LIMIT 1",
        )?;
        let raw: Option<String> = stmt
            .query_row(params![workspace_id.as_str(), node_id.as_str()], |row| {
                row.get(0)
            })
            .optional()?;
        parse_optional_text(raw, "branch")
    }

    /// Updates handoff summary & commit watermark when compacting or failing over an agent session.
    pub fn record_handoff(
        &self,
        key: &SessionKey,
        handoff_summary: &NonEmptyText,
        last_seen_commit: Option<&NonEmptyText>,
        updated_at: TimestampMs,
    ) -> Result<(), StoreError> {
        let affected = self.conn.execute(
            "UPDATE sessions
             SET handoff_summary = ?1,
                 last_seen_commit = COALESCE(?2, last_seen_commit),
                 crash_recovery_pending = 0,
                 updated_at_ms = ?3
             WHERE workspace_id = ?4 AND branch = ?5 AND node_id = ?6",
            params![
                handoff_summary.as_str(),
                last_seen_commit.map(NonEmptyText::as_str),
                StoreError::encode_timestamp(updated_at, "sessions", "updated_at_ms")?,
                key.workspace_id.as_str(),
                key.branch.as_str(),
                key.node_id.as_str(),
            ],
        )?;
        if affected == 0 {
            return Err(StoreError::NotFound { table: "sessions" });
        }
        Ok(())
    }

    /// Executed on daemon startup after an unclean crash/reboot: transitions any previously
    /// `Working` sessions into `Dormant` with `crash_recovery_pending = true` while preserving
    /// `session_id`, `handoff_summary`, `last_seen_commit`, and active `gate_state`.
    pub fn mark_orphaned_working_sessions_for_recovery(
        &self,
        workspace_id: &WorkspaceId,
        recovered_at: TimestampMs,
    ) -> Result<usize, StoreError> {
        let affected = self.conn.execute(
            "UPDATE sessions
             SET runtime_state = ?1,
                 crash_recovery_pending = 1,
                 updated_at_ms = ?2
             WHERE workspace_id = ?3 AND runtime_state = ?4",
            params![
                NodeRuntimeState::Dormant.as_str(),
                StoreError::encode_timestamp(recovered_at, "sessions", "updated_at_ms")?,
                workspace_id.as_str(),
                NodeRuntimeState::Working.as_str(),
            ],
        )?;
        Ok(affected)
    }
}

fn encode_gate_state(gate: &NodeGateState) -> (&'static str, Option<&str>, Option<&str>) {
    match gate {
        NodeGateState::Open => ("open", None, None),
        NodeGateState::SoftPaused { thought_id, reason } => (
            "soft_paused",
            Some(thought_id.as_str()),
            Some(reason.as_str()),
        ),
        NodeGateState::EmergencyBrake { reason } => (
            "emergency_brake",
            None,
            reason.as_ref().map(NonEmptyText::as_str),
        ),
    }
}

fn parse_optional_text(
    raw: Option<String>,
    column: &'static str,
) -> Result<Option<NonEmptyText>, StoreError> {
    match raw {
        Some(text) => NonEmptyText::parse(&text)
            .map(Some)
            .map_err(|e| StoreError::CorruptRecord {
                table: "sessions",
                column,
                detail: e.to_string(),
            }),
        None => Ok(None),
    }
}

fn parse_session_row(row: &Row<'_>) -> rusqlite::Result<Result<SessionRecord, StoreError>> {
    let raw_ws: String = row.get(0)?;
    let raw_branch: String = row.get(1)?;
    let raw_node: String = row.get(2)?;
    let raw_agent: String = row.get(3)?;
    let raw_session_id: Option<String> = row.get(4)?;
    let raw_commit: Option<String> = row.get(5)?;
    let raw_handoff: Option<String> = row.get(6)?;
    let raw_runtime: String = row.get(7)?;
    let raw_gate_kind: String = row.get(8)?;
    let raw_gate_thought: Option<String> = row.get(9)?;
    let raw_gate_reason: Option<String> = row.get(10)?;
    let raw_recovery: i64 = row.get(11)?;
    let updated_ms: i64 = row.get(12)?;
    let raw_base: Option<String> = row.get(13)?;

    let parsed = (|| -> Result<SessionRecord, StoreError> {
        let workspace_id = WorkspaceId::parse(&raw_ws).map_err(|e| StoreError::CorruptRecord {
            table: "sessions",
            column: "workspace_id",
            detail: e.to_string(),
        })?;
        let branch = NonEmptyText::parse(&raw_branch).map_err(|e| StoreError::CorruptRecord {
            table: "sessions",
            column: "branch",
            detail: e.to_string(),
        })?;
        let node_id = NodeId::parse(&raw_node).map_err(|e| StoreError::CorruptRecord {
            table: "sessions",
            column: "node_id",
            detail: e.to_string(),
        })?;
        let agent = AgentKind::parse(&raw_agent).map_err(|e| StoreError::CorruptRecord {
            table: "sessions",
            column: "agent",
            detail: e.to_string(),
        })?;
        let runtime_state =
            NodeRuntimeState::parse(&raw_runtime).ok_or_else(|| StoreError::CorruptRecord {
                table: "sessions",
                column: "runtime_state",
                detail: format!("unknown runtime state '{raw_runtime}'"),
            })?;

        let gate_state = match raw_gate_kind.as_str() {
            "open" => NodeGateState::Open,
            "soft_paused" => {
                let raw_tid = raw_gate_thought.ok_or_else(|| StoreError::CorruptRecord {
                    table: "sessions",
                    column: "gate_thought_id",
                    detail: "missing thought_id for soft_paused".to_owned(),
                })?;
                let thought_id =
                    ThoughtId::parse(&raw_tid).map_err(|e| StoreError::CorruptRecord {
                        table: "sessions",
                        column: "gate_thought_id",
                        detail: e.to_string(),
                    })?;
                let raw_r = raw_gate_reason.ok_or_else(|| StoreError::CorruptRecord {
                    table: "sessions",
                    column: "gate_reason",
                    detail: "missing reason for soft_paused".to_owned(),
                })?;
                let reason =
                    NonEmptyText::parse(&raw_r).map_err(|e| StoreError::CorruptRecord {
                        table: "sessions",
                        column: "gate_reason",
                        detail: e.to_string(),
                    })?;
                NodeGateState::SoftPaused { thought_id, reason }
            }
            "emergency_brake" => {
                let reason = parse_optional_text(raw_gate_reason, "gate_reason")?;
                NodeGateState::EmergencyBrake { reason }
            }
            other => {
                return Err(StoreError::CorruptRecord {
                    table: "sessions",
                    column: "gate_state_kind",
                    detail: format!("unknown gate state '{other}'"),
                });
            }
        };

        Ok(SessionRecord {
            key: SessionKey {
                workspace_id,
                branch,
                node_id,
            },
            agent,
            session_id: parse_optional_text(raw_session_id, "session_id")?,
            last_seen_commit: parse_optional_text(raw_commit, "last_seen_commit")?,
            base_commit: parse_optional_text(raw_base, "base_commit")?,
            handoff_summary: parse_optional_text(raw_handoff, "handoff_summary")?,
            runtime_state,
            gate_state,
            crash_recovery_pending: raw_recovery != 0,
            updated_at: StoreError::decode_timestamp(updated_ms, "sessions", "updated_at_ms")?,
        })
    })();

    Ok(parsed)
}
