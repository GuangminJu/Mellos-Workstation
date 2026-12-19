use rusqlite::Connection;

use crate::error::StoreError;

pub const CURRENT_SCHEMA_VERSION: u32 = 5;

/// The only earlier schema that was ever installed; older development schemas are not migrated.
const OLDEST_MIGRATABLE_VERSION: u32 = 3;

const CREATE_WORKSPACES_SQL: &str = "
CREATE TABLE workspaces (
    id TEXT PRIMARY KEY,
    name TEXT NOT NULL,
    repo_root TEXT NOT NULL UNIQUE,
    emergency_brake_active INTEGER NOT NULL DEFAULT 0,
    emergency_brake_reason TEXT,
    created_at_ms INTEGER NOT NULL,
    updated_at_ms INTEGER NOT NULL
);";

const CREATE_SESSIONS_SQL: &str = "
CREATE TABLE sessions (
    workspace_id TEXT NOT NULL,
    node_id TEXT NOT NULL,
    agent TEXT NOT NULL,
    session_id TEXT,
    runtime_state TEXT NOT NULL,
    status_summary TEXT,
    status_at_ms INTEGER,
    updated_at_ms INTEGER NOT NULL,
    PRIMARY KEY (workspace_id, node_id),
    FOREIGN KEY (workspace_id) REFERENCES workspaces(id) ON DELETE CASCADE
);";

const CREATE_MESSAGES_SQL: &str = "
CREATE TABLE messages (
    seq INTEGER PRIMARY KEY AUTOINCREMENT,
    id TEXT NOT NULL UNIQUE,
    workspace_id TEXT NOT NULL,
    from_node TEXT NOT NULL,
    to_node TEXT NOT NULL,
    direction TEXT NOT NULL,
    body TEXT NOT NULL,
    created_at_ms INTEGER NOT NULL,
    held INTEGER NOT NULL DEFAULT 0,
    FOREIGN KEY (workspace_id) REFERENCES workspaces(id) ON DELETE CASCADE
);
CREATE INDEX idx_messages_workspace ON messages (workspace_id, seq);";

/// Version 3 kept one session row per branch; the newest row of each unit is the one to continue.
const MIGRATE_V3_COPY_SESSIONS_SQL: &str = "
INSERT INTO sessions (workspace_id, node_id, agent, session_id, runtime_state, updated_at_ms)
SELECT workspace_id, node_id, agent, session_id, 'Dormant', updated_at_ms
FROM sessions_v3 AS old
WHERE branch = (
    SELECT branch FROM sessions_v3 AS newest
    WHERE newest.workspace_id = old.workspace_id AND newest.node_id = old.node_id
    ORDER BY newest.updated_at_ms DESC, newest.branch ASC
    LIMIT 1
);
DROP TABLE sessions_v3;";

const MIGRATE_V3_DROP_REMOVED_SQL: &str = "
DROP TABLE thought_replies;
DROP TABLE conflict_rulings;
DROP TABLE thoughts;
DROP TABLE work_order_history;
DROP TABLE work_orders;
DROP TABLE directory_delete_approvals;
DROP TABLE waivers;
DROP TABLE decision_timeline;
DROP TABLE metric_snapshots;
DROP TABLE build_runs;
ALTER TABLE workspaces DROP COLUMN active_branch;
ALTER TABLE workspaces DROP COLUMN participation_mode;";

const DROP_BOSS_FAMILIARITY_SQL: &str =
    "ALTER TABLE workspaces DROP COLUMN boss_familiarity_percent;";

pub fn apply_migrations(conn: &mut Connection) -> Result<u32, StoreError> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS schema_migrations (
            version INTEGER PRIMARY KEY,
            applied_at_ms INTEGER NOT NULL
        );",
    )?;

    let found: u32 = conn.query_row(
        "SELECT COALESCE(MAX(version), 0) FROM schema_migrations",
        [],
        |row| row.get(0),
    )?;
    if found == CURRENT_SCHEMA_VERSION {
        return Ok(found);
    }

    let tx = conn.transaction()?;
    match found {
        0 => {
            tx.execute_batch(CREATE_WORKSPACES_SQL)?;
            tx.execute_batch(CREATE_SESSIONS_SQL)?;
            tx.execute_batch(CREATE_MESSAGES_SQL)?;
        }
        OLDEST_MIGRATABLE_VERSION => {
            tx.execute_batch(MIGRATE_V3_DROP_REMOVED_SQL)?;
            tx.execute_batch("ALTER TABLE sessions RENAME TO sessions_v3;")?;
            tx.execute_batch(CREATE_SESSIONS_SQL)?;
            tx.execute_batch(MIGRATE_V3_COPY_SESSIONS_SQL)?;
            tx.execute_batch(CREATE_MESSAGES_SQL)?;
            tx.execute_batch(DROP_BOSS_FAMILIARITY_SQL)?;
        }
        4 => tx.execute_batch(DROP_BOSS_FAMILIARITY_SQL)?,
        _ => {
            return Err(StoreError::UnsupportedSchemaVersion {
                found,
                oldest: OLDEST_MIGRATABLE_VERSION,
                current: CURRENT_SCHEMA_VERSION,
            });
        }
    }
    tx.execute(
        "INSERT INTO schema_migrations (version, applied_at_ms) VALUES (?1, strftime('%s', 'now') * 1000)",
        [CURRENT_SCHEMA_VERSION],
    )?;
    tx.commit()?;
    Ok(CURRENT_SCHEMA_VERSION)
}
