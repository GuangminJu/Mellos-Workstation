use mellos_core::data::boss_profile::BossFamiliarity;
use mellos_core::data::paths::RepoRoot;
use mellos_core::data::text::{NonEmptyText, TextError};
use mellos_core::data::thought::ParticipationMode;
use mellos_core::data::timestamp::TimestampMs;
use rusqlite::{Connection, OptionalExtension, Row, params};
use serde::Serialize;

use crate::error::StoreError;

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
#[serde(transparent)]
pub struct WorkspaceId(NonEmptyText);

impl WorkspaceId {
    pub fn parse(raw: &str) -> Result<Self, TextError> {
        Ok(Self(NonEmptyText::parse(raw)?))
    }

    #[must_use]
    pub fn as_str(&self) -> &str {
        self.0.as_str()
    }
}

impl std::fmt::Display for WorkspaceId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct WorkspaceRecord {
    pub id: WorkspaceId,
    pub name: NonEmptyText,
    pub repo_root: RepoRoot,
    pub active_branch: NonEmptyText,
    pub participation_mode: ParticipationMode,
    pub emergency_brake_active: bool,
    pub emergency_brake_reason: Option<NonEmptyText>,
    pub boss_familiarity: Option<BossFamiliarity>,
    pub created_at: TimestampMs,
    pub updated_at: TimestampMs,
}

#[derive(Debug)]
pub struct WorkspaceRepository<'conn> {
    conn: &'conn Connection,
}

impl<'conn> WorkspaceRepository<'conn> {
    #[must_use]
    pub const fn new(conn: &'conn Connection) -> Self {
        Self { conn }
    }

    pub fn upsert(&self, record: &WorkspaceRecord) -> Result<(), StoreError> {
        self.conn.execute(
            "INSERT INTO workspaces (
                id, name, repo_root, active_branch, participation_mode,
                emergency_brake_active, emergency_brake_reason, created_at_ms, updated_at_ms,
                boss_familiarity_percent
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)
             ON CONFLICT(id) DO UPDATE SET
                name = excluded.name,
                repo_root = excluded.repo_root,
                active_branch = excluded.active_branch,
                participation_mode = excluded.participation_mode,
                emergency_brake_active = excluded.emergency_brake_active,
                emergency_brake_reason = excluded.emergency_brake_reason,
                boss_familiarity_percent = excluded.boss_familiarity_percent,
                updated_at_ms = excluded.updated_at_ms",
            params![
                record.id.as_str(),
                record.name.as_str(),
                record.repo_root.as_str(),
                record.active_branch.as_str(),
                record.participation_mode.as_str(),
                i64::from(record.emergency_brake_active),
                record
                    .emergency_brake_reason
                    .as_ref()
                    .map(NonEmptyText::as_str),
                StoreError::encode_timestamp(record.created_at, "workspaces", "created_at_ms")?,
                StoreError::encode_timestamp(record.updated_at, "workspaces", "updated_at_ms")?,
                record.boss_familiarity.map(BossFamiliarity::percent),
            ],
        )?;
        Ok(())
    }

    pub fn get(&self, id: &WorkspaceId) -> Result<Option<WorkspaceRecord>, StoreError> {
        let mut stmt = self.conn.prepare(
            "SELECT id, name, repo_root, active_branch, participation_mode,
                    emergency_brake_active, emergency_brake_reason, created_at_ms, updated_at_ms,
                    boss_familiarity_percent
             FROM workspaces WHERE id = ?1",
        )?;
        let raw = stmt
            .query_row([id.as_str()], parse_workspace_row)
            .optional()?;
        raw.transpose()
    }

    pub fn get_by_root(&self, root: &RepoRoot) -> Result<Option<WorkspaceRecord>, StoreError> {
        let mut stmt = self.conn.prepare(
            "SELECT id, name, repo_root, active_branch, participation_mode,
                    emergency_brake_active, emergency_brake_reason, created_at_ms, updated_at_ms,
                    boss_familiarity_percent
             FROM workspaces WHERE repo_root = ?1",
        )?;
        let raw = stmt
            .query_row([root.as_str()], parse_workspace_row)
            .optional()?;
        raw.transpose()
    }

    pub fn list(&self) -> Result<Vec<WorkspaceRecord>, StoreError> {
        let mut stmt = self.conn.prepare(
            "SELECT id, name, repo_root, active_branch, participation_mode,
                    emergency_brake_active, emergency_brake_reason, created_at_ms, updated_at_ms,
                    boss_familiarity_percent
             FROM workspaces ORDER BY created_at_ms ASC, id ASC",
        )?;
        let rows = stmt.query_map([], parse_workspace_row)?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row??);
        }
        Ok(out)
    }

    pub fn update_branch(
        &self,
        id: &WorkspaceId,
        branch: &NonEmptyText,
        updated_at: TimestampMs,
    ) -> Result<(), StoreError> {
        let affected = self.conn.execute(
            "UPDATE workspaces SET active_branch = ?1, updated_at_ms = ?2 WHERE id = ?3",
            params![
                branch.as_str(),
                StoreError::encode_timestamp(updated_at, "workspaces", "updated_at_ms")?,
                id.as_str()
            ],
        )?;
        if affected == 0 {
            return Err(StoreError::NotFound {
                table: "workspaces",
            });
        }
        Ok(())
    }

    pub fn update_boss_familiarity(
        &self,
        id: &WorkspaceId,
        familiarity: Option<BossFamiliarity>,
        updated_at: TimestampMs,
    ) -> Result<(), StoreError> {
        let affected = self.conn.execute(
            "UPDATE workspaces SET boss_familiarity_percent = ?1, updated_at_ms = ?2 WHERE id = ?3",
            params![
                familiarity.map(BossFamiliarity::percent),
                StoreError::encode_timestamp(updated_at, "workspaces", "updated_at_ms")?,
                id.as_str(),
            ],
        )?;
        if affected == 0 {
            return Err(StoreError::NotFound {
                table: "workspaces",
            });
        }
        Ok(())
    }

    pub fn update_controls(
        &self,
        id: &WorkspaceId,
        participation: ParticipationMode,
        emergency_brake_active: bool,
        emergency_brake_reason: Option<&NonEmptyText>,
        updated_at: TimestampMs,
    ) -> Result<(), StoreError> {
        let affected = self.conn.execute(
            "UPDATE workspaces
             SET participation_mode = ?1,
                 emergency_brake_active = ?2,
                 emergency_brake_reason = ?3,
                 updated_at_ms = ?4
             WHERE id = ?5",
            params![
                participation.as_str(),
                i64::from(emergency_brake_active),
                emergency_brake_reason.map(NonEmptyText::as_str),
                StoreError::encode_timestamp(updated_at, "workspaces", "updated_at_ms")?,
                id.as_str(),
            ],
        )?;
        if affected == 0 {
            return Err(StoreError::NotFound {
                table: "workspaces",
            });
        }
        Ok(())
    }

    pub fn delete(&self, id: &WorkspaceId) -> Result<bool, StoreError> {
        let affected = self
            .conn
            .execute("DELETE FROM workspaces WHERE id = ?1", [id.as_str()])?;
        Ok(affected > 0)
    }
}

fn parse_workspace_row(row: &Row<'_>) -> rusqlite::Result<Result<WorkspaceRecord, StoreError>> {
    let raw_id: String = row.get(0)?;
    let raw_name: String = row.get(1)?;
    let raw_root: String = row.get(2)?;
    let raw_branch: String = row.get(3)?;
    let raw_mode: String = row.get(4)?;
    let raw_brake: i64 = row.get(5)?;
    let raw_reason: Option<String> = row.get(6)?;
    let created_ms: i64 = row.get(7)?;
    let updated_ms: i64 = row.get(8)?;
    let raw_familiarity: Option<i64> = row.get(9)?;

    let parsed = (|| -> Result<WorkspaceRecord, StoreError> {
        let id = WorkspaceId::parse(&raw_id).map_err(|e| StoreError::CorruptRecord {
            table: "workspaces",
            column: "id",
            detail: e.to_string(),
        })?;
        let name = NonEmptyText::parse(&raw_name).map_err(|e| StoreError::CorruptRecord {
            table: "workspaces",
            column: "name",
            detail: e.to_string(),
        })?;
        let repo_root = RepoRoot::parse(&raw_root).map_err(|e| StoreError::CorruptRecord {
            table: "workspaces",
            column: "repo_root",
            detail: e.to_string(),
        })?;
        let active_branch =
            NonEmptyText::parse(&raw_branch).map_err(|e| StoreError::CorruptRecord {
                table: "workspaces",
                column: "active_branch",
                detail: e.to_string(),
            })?;
        let participation_mode =
            ParticipationMode::parse(&raw_mode).ok_or_else(|| StoreError::CorruptRecord {
                table: "workspaces",
                column: "participation_mode",
                detail: format!("unknown mode '{raw_mode}'"),
            })?;
        let emergency_brake_reason = match raw_reason {
            Some(text) => {
                Some(
                    NonEmptyText::parse(&text).map_err(|e| StoreError::CorruptRecord {
                        table: "workspaces",
                        column: "emergency_brake_reason",
                        detail: e.to_string(),
                    })?,
                )
            }
            None => None,
        };
        let boss_familiarity = raw_familiarity
            .map(BossFamiliarity::from_percent)
            .transpose()
            .map_err(|e| StoreError::CorruptRecord {
                table: "workspaces",
                column: "boss_familiarity_percent",
                detail: e.to_string(),
            })?;
        Ok(WorkspaceRecord {
            id,
            name,
            repo_root,
            active_branch,
            participation_mode,
            emergency_brake_active: raw_brake != 0,
            emergency_brake_reason,
            boss_familiarity,
            created_at: StoreError::decode_timestamp(created_ms, "workspaces", "created_at_ms")?,
            updated_at: StoreError::decode_timestamp(updated_ms, "workspaces", "updated_at_ms")?,
        })
    })();

    Ok(parsed)
}
