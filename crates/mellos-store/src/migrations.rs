use rusqlite::Connection;

use crate::error::StoreError;

pub const CURRENT_SCHEMA_VERSION: u32 = 3;

const MIGRATION_V3_SQL: &str =
    "ALTER TABLE workspaces ADD COLUMN boss_familiarity_percent INTEGER;";

const MIGRATION_V2_SQL: &str = "ALTER TABLE sessions ADD COLUMN base_commit TEXT;";

const MIGRATION_V1_SQL: &str = r"
CREATE TABLE IF NOT EXISTS workspaces (
    id TEXT PRIMARY KEY,
    name TEXT NOT NULL,
    repo_root TEXT NOT NULL UNIQUE,
    active_branch TEXT NOT NULL,
    participation_mode TEXT NOT NULL,
    emergency_brake_active INTEGER NOT NULL DEFAULT 0,
    emergency_brake_reason TEXT,
    created_at_ms INTEGER NOT NULL,
    updated_at_ms INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS sessions (
    workspace_id TEXT NOT NULL,
    branch TEXT NOT NULL,
    node_id TEXT NOT NULL,
    agent TEXT NOT NULL,
    session_id TEXT,
    last_seen_commit TEXT,
    handoff_summary TEXT,
    runtime_state TEXT NOT NULL,
    gate_state_kind TEXT NOT NULL,
    gate_thought_id TEXT,
    gate_reason TEXT,
    crash_recovery_pending INTEGER NOT NULL DEFAULT 0,
    updated_at_ms INTEGER NOT NULL,
    PRIMARY KEY (workspace_id, branch, node_id),
    FOREIGN KEY (workspace_id) REFERENCES workspaces(id) ON DELETE CASCADE
);

CREATE INDEX IF NOT EXISTS idx_sessions_workspace_branch
    ON sessions (workspace_id, branch);

CREATE TABLE IF NOT EXISTS thoughts (
    id TEXT PRIMARY KEY,
    workspace_id TEXT NOT NULL,
    branch TEXT NOT NULL,
    node_id TEXT NOT NULL,
    level TEXT NOT NULL,
    category TEXT NOT NULL,
    summary TEXT NOT NULL,
    evidence_json TEXT NOT NULL,
    options_json TEXT NOT NULL,
    related_order_id TEXT,
    status_kind TEXT NOT NULL,
    resolution TEXT,
    resolved_at_ms INTEGER,
    created_at_ms INTEGER NOT NULL,
    updated_at_ms INTEGER NOT NULL,
    FOREIGN KEY (workspace_id) REFERENCES workspaces(id) ON DELETE CASCADE
);

CREATE INDEX IF NOT EXISTS idx_thoughts_workspace_branch_status
    ON thoughts (workspace_id, branch, status_kind);
CREATE INDEX IF NOT EXISTS idx_thoughts_workspace_node
    ON thoughts (workspace_id, node_id);

CREATE TABLE IF NOT EXISTS thought_replies (
    id TEXT PRIMARY KEY,
    workspace_id TEXT NOT NULL,
    thought_id TEXT NOT NULL,
    sender_role TEXT NOT NULL,
    message TEXT NOT NULL,
    attachment_ids_json TEXT NOT NULL,
    created_at_ms INTEGER NOT NULL,
    FOREIGN KEY (workspace_id) REFERENCES workspaces(id) ON DELETE CASCADE,
    FOREIGN KEY (thought_id) REFERENCES thoughts(id) ON DELETE CASCADE
);

CREATE INDEX IF NOT EXISTS idx_thought_replies_thought
    ON thought_replies (thought_id, created_at_ms);

CREATE TABLE IF NOT EXISTS conflict_rulings (
    id TEXT PRIMARY KEY,
    workspace_id TEXT NOT NULL,
    branch TEXT NOT NULL,
    thought_id TEXT NOT NULL,
    work_order_id TEXT,
    action TEXT NOT NULL,
    ruling TEXT NOT NULL,
    notified_nodes_json TEXT NOT NULL,
    created_at_ms INTEGER NOT NULL,
    FOREIGN KEY (workspace_id) REFERENCES workspaces(id) ON DELETE CASCADE,
    FOREIGN KEY (thought_id) REFERENCES thoughts(id) ON DELETE CASCADE
);

CREATE INDEX IF NOT EXISTS idx_conflict_rulings_workspace_branch
    ON conflict_rulings (workspace_id, branch);

CREATE TABLE IF NOT EXISTS work_orders (
    id TEXT PRIMARY KEY,
    workspace_id TEXT NOT NULL,
    branch TEXT NOT NULL,
    group_id TEXT,
    kind TEXT NOT NULL,
    from_node TEXT NOT NULL,
    to_node TEXT NOT NULL,
    title TEXT NOT NULL,
    intent TEXT NOT NULL,
    acceptance_criteria_json TEXT NOT NULL,
    state_kind TEXT NOT NULL,
    state_payload_json TEXT NOT NULL,
    round_count INTEGER NOT NULL DEFAULT 0,
    created_at_ms INTEGER NOT NULL,
    updated_at_ms INTEGER NOT NULL,
    FOREIGN KEY (workspace_id) REFERENCES workspaces(id) ON DELETE CASCADE
);

CREATE INDEX IF NOT EXISTS idx_work_orders_workspace_branch
    ON work_orders (workspace_id, branch);
CREATE INDEX IF NOT EXISTS idx_work_orders_group
    ON work_orders (workspace_id, group_id);
CREATE INDEX IF NOT EXISTS idx_work_orders_to_node
    ON work_orders (workspace_id, to_node);

CREATE TABLE IF NOT EXISTS work_order_history (
    seq INTEGER PRIMARY KEY AUTOINCREMENT,
    workspace_id TEXT NOT NULL,
    order_id TEXT NOT NULL,
    event_kind TEXT NOT NULL,
    actor_label TEXT NOT NULL,
    detail TEXT NOT NULL,
    round_count INTEGER NOT NULL,
    created_at_ms INTEGER NOT NULL,
    FOREIGN KEY (workspace_id) REFERENCES workspaces(id) ON DELETE CASCADE,
    FOREIGN KEY (order_id) REFERENCES work_orders(id) ON DELETE CASCADE
);

CREATE INDEX IF NOT EXISTS idx_work_order_history_order
    ON work_order_history (order_id, seq);

CREATE TABLE IF NOT EXISTS directory_delete_approvals (
    id TEXT PRIMARY KEY,
    workspace_id TEXT NOT NULL,
    requested_by_node TEXT NOT NULL,
    target_rel_path TEXT NOT NULL,
    target_node_id TEXT,
    is_non_empty INTEGER NOT NULL,
    is_managed INTEGER NOT NULL,
    file_count INTEGER NOT NULL,
    reason TEXT NOT NULL,
    status TEXT NOT NULL,
    decision_note TEXT,
    decided_at_ms INTEGER,
    created_at_ms INTEGER NOT NULL,
    FOREIGN KEY (workspace_id) REFERENCES workspaces(id) ON DELETE CASCADE
);

CREATE INDEX IF NOT EXISTS idx_dir_approvals_workspace_status
    ON directory_delete_approvals (workspace_id, status);

CREATE TABLE IF NOT EXISTS waivers (
    id TEXT PRIMARY KEY,
    workspace_id TEXT NOT NULL,
    node_id TEXT NOT NULL,
    rule TEXT NOT NULL,
    reason TEXT NOT NULL,
    scope_files_json TEXT NOT NULL,
    status TEXT NOT NULL,
    requested_at_ms INTEGER NOT NULL,
    expires_at_ms INTEGER NOT NULL,
    approved_by_boss INTEGER NOT NULL DEFAULT 0,
    approved_at_ms INTEGER,
    approval_rationale TEXT,
    rejected_reason TEXT,
    decided_at_ms INTEGER,
    FOREIGN KEY (workspace_id) REFERENCES workspaces(id) ON DELETE CASCADE
);

CREATE INDEX IF NOT EXISTS idx_waivers_workspace_node
    ON waivers (workspace_id, node_id, expires_at_ms);
CREATE INDEX IF NOT EXISTS idx_waivers_workspace_status
    ON waivers (workspace_id, status);

CREATE TABLE IF NOT EXISTS decision_timeline (
    id TEXT PRIMARY KEY,
    workspace_id TEXT NOT NULL,
    branch TEXT NOT NULL,
    node_id TEXT NOT NULL,
    kind TEXT NOT NULL,
    summary TEXT NOT NULL,
    thought_id TEXT,
    work_order_id TEXT,
    group_id TEXT,
    waiver_id TEXT,
    commit_hash TEXT,
    actor_label TEXT NOT NULL,
    created_at_ms INTEGER NOT NULL,
    FOREIGN KEY (workspace_id) REFERENCES workspaces(id) ON DELETE CASCADE
);

CREATE INDEX IF NOT EXISTS idx_timeline_workspace_created
    ON decision_timeline (workspace_id, created_at_ms);
CREATE INDEX IF NOT EXISTS idx_timeline_thought
    ON decision_timeline (workspace_id, thought_id);

CREATE TABLE IF NOT EXISTS metric_snapshots (
    id TEXT PRIMARY KEY,
    workspace_id TEXT NOT NULL,
    branch TEXT NOT NULL,
    node_id TEXT NOT NULL,
    orders_7d INTEGER NOT NULL,
    red_alerts_7d INTEGER NOT NULL,
    rejections_7d INTEGER NOT NULL,
    boundary_blocks_7d INTEGER NOT NULL,
    expired_waivers INTEGER NOT NULL,
    max_function_lines_delta INTEGER NOT NULL,
    max_nesting_delta INTEGER NOT NULL,
    short_function_ratio REAL NOT NULL,
    todo_hack_demo_delta INTEGER NOT NULL,
    illegal_deps_json TEXT NOT NULL,
    sandbox_violations_json TEXT NOT NULL,
    anti_demo_findings_json TEXT NOT NULL,
    captured_at_ms INTEGER NOT NULL,
    FOREIGN KEY (workspace_id) REFERENCES workspaces(id) ON DELETE CASCADE
);

CREATE INDEX IF NOT EXISTS idx_metrics_workspace_node_time
    ON metric_snapshots (workspace_id, node_id, captured_at_ms DESC);

CREATE TABLE IF NOT EXISTS build_runs (
    id TEXT PRIMARY KEY,
    workspace_id TEXT NOT NULL,
    branch TEXT NOT NULL,
    requested_by_node TEXT NOT NULL,
    kind TEXT NOT NULL,
    command TEXT NOT NULL,
    status TEXT NOT NULL,
    exit_code INTEGER,
    duration_ms INTEGER,
    self_error_count INTEGER NOT NULL DEFAULT 0,
    contract_breakage_count INTEGER NOT NULL DEFAULT 0,
    cross_node_error_count INTEGER NOT NULL DEFAULT 0,
    sandbox_leak_count INTEGER NOT NULL DEFAULT 0,
    diagnostics_json TEXT NOT NULL,
    started_at_ms INTEGER NOT NULL,
    finished_at_ms INTEGER,
    FOREIGN KEY (workspace_id) REFERENCES workspaces(id) ON DELETE CASCADE
);

CREATE INDEX IF NOT EXISTS idx_build_runs_workspace_started
    ON build_runs (workspace_id, started_at_ms DESC);
";

pub fn apply_migrations(conn: &mut Connection) -> Result<u32, StoreError> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS schema_migrations (
            version INTEGER PRIMARY KEY,
            applied_at_ms INTEGER NOT NULL
        );",
    )?;

    let current: u32 = conn.query_row(
        "SELECT COALESCE(MAX(version), 0) FROM schema_migrations",
        [],
        |row| row.get(0),
    )?;

    if current > CURRENT_SCHEMA_VERSION {
        return Err(StoreError::UnsupportedSchemaVersion {
            found: current,
            supported: CURRENT_SCHEMA_VERSION,
        });
    }

    if current < 1 {
        let tx = conn.transaction()?;
        tx.execute_batch(MIGRATION_V1_SQL)?;
        tx.execute(
            "INSERT INTO schema_migrations (version, applied_at_ms) VALUES (?1, strftime('%s', 'now') * 1000)",
            [1_u32],
        )?;
        tx.commit()?;
    }

    if current < 2 {
        let tx = conn.transaction()?;
        tx.execute_batch(MIGRATION_V2_SQL)?;
        tx.execute(
            "INSERT INTO schema_migrations (version, applied_at_ms) VALUES (?1, strftime('%s', 'now') * 1000)",
            [2_u32],
        )?;
        tx.commit()?;
    }

    if current < 3 {
        let tx = conn.transaction()?;
        tx.execute_batch(MIGRATION_V3_SQL)?;
        tx.execute(
            "INSERT INTO schema_migrations (version, applied_at_ms) VALUES (?1, strftime('%s', 'now') * 1000)",
            [3_u32],
        )?;
        tx.commit()?;
    }

    Ok(CURRENT_SCHEMA_VERSION)
}
