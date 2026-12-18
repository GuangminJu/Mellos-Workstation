use mellos_core::data::node::NodeId;
use mellos_core::data::text::NonEmptyText;
use mellos_core::data::timestamp::TimestampMs;
use rusqlite::{Connection, OptionalExtension, Row, params};
use serde::Serialize;

use crate::error::StoreError;
use crate::workspaces::WorkspaceId;

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct MetricSnapshotRecord {
    pub id: NonEmptyText,
    pub workspace_id: WorkspaceId,
    pub branch: NonEmptyText,
    pub node_id: NodeId,
    pub orders_7d: u32,
    pub red_alerts_7d: u32,
    pub rejections_7d: u32,
    pub boundary_blocks_7d: u32,
    pub expired_waivers: u32,
    pub max_function_lines_delta: i32,
    pub max_nesting_delta: i32,
    pub short_function_ratio: f64,
    pub todo_hack_demo_delta: i32,
    pub illegal_deps_json: String,
    pub sandbox_violations_json: String,
    pub anti_demo_findings_json: String,
    pub captured_at: TimestampMs,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum BuildRunKind {
    Build,
    Test,
    BuildAndTest,
}

impl BuildRunKind {
    #[must_use]
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim() {
            "build" => Some(Self::Build),
            "test" => Some(Self::Test),
            "build_and_test" => Some(Self::BuildAndTest),
            _ => None,
        }
    }

    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Build => "build",
            Self::Test => "test",
            Self::BuildAndTest => "build_and_test",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum BuildRunStatus {
    Queued,
    Running,
    Passed,
    Failed,
    Cancelled,
}

impl BuildRunStatus {
    #[must_use]
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim() {
            "queued" => Some(Self::Queued),
            "running" => Some(Self::Running),
            "passed" => Some(Self::Passed),
            "failed" => Some(Self::Failed),
            "cancelled" => Some(Self::Cancelled),
            _ => None,
        }
    }

    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Queued => "queued",
            Self::Running => "running",
            Self::Passed => "passed",
            Self::Failed => "failed",
            Self::Cancelled => "cancelled",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct BuildRunRecord {
    pub id: NonEmptyText,
    pub workspace_id: WorkspaceId,
    pub branch: NonEmptyText,
    pub requested_by_node: NodeId,
    pub kind: BuildRunKind,
    pub command: NonEmptyText,
    pub status: BuildRunStatus,
    pub exit_code: Option<i32>,
    pub duration_ms: Option<u64>,
    pub self_error_count: u32,
    pub contract_breakage_count: u32,
    pub cross_node_error_count: u32,
    pub sandbox_leak_count: u32,
    pub diagnostics_json: String,
    pub started_at: TimestampMs,
    pub finished_at: Option<TimestampMs>,
}

#[derive(Debug)]
pub struct MetricsRepository<'conn> {
    conn: &'conn Connection,
}

impl<'conn> MetricsRepository<'conn> {
    #[must_use]
    pub const fn new(conn: &'conn Connection) -> Self {
        Self { conn }
    }

    pub fn insert_snapshot(&self, snapshot: &MetricSnapshotRecord) -> Result<(), StoreError> {
        self.conn.execute(
            "INSERT INTO metric_snapshots (
                id, workspace_id, branch, node_id,
                orders_7d, red_alerts_7d, rejections_7d, boundary_blocks_7d, expired_waivers,
                max_function_lines_delta, max_nesting_delta, short_function_ratio, todo_hack_demo_delta,
                illegal_deps_json, sandbox_violations_json, anti_demo_findings_json, captured_at_ms
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17)",
            params![
                snapshot.id.as_str(),
                snapshot.workspace_id.as_str(),
                snapshot.branch.as_str(),
                snapshot.node_id.as_str(),
                i64::from(snapshot.orders_7d),
                i64::from(snapshot.red_alerts_7d),
                i64::from(snapshot.rejections_7d),
                i64::from(snapshot.boundary_blocks_7d),
                i64::from(snapshot.expired_waivers),
                i64::from(snapshot.max_function_lines_delta),
                i64::from(snapshot.max_nesting_delta),
                snapshot.short_function_ratio,
                i64::from(snapshot.todo_hack_demo_delta),
                snapshot.illegal_deps_json,
                snapshot.sandbox_violations_json,
                snapshot.anti_demo_findings_json,
                snapshot.captured_at.as_epoch_ms().cast_signed(),
            ],
        )?;
        Ok(())
    }

    pub fn latest_snapshot(
        &self,
        workspace_id: &WorkspaceId,
        node_id: &NodeId,
    ) -> Result<Option<MetricSnapshotRecord>, StoreError> {
        let mut stmt = self.conn.prepare(
            "SELECT id, workspace_id, branch, node_id,
                    orders_7d, red_alerts_7d, rejections_7d, boundary_blocks_7d, expired_waivers,
                    max_function_lines_delta, max_nesting_delta, short_function_ratio, todo_hack_demo_delta,
                    illegal_deps_json, sandbox_violations_json, anti_demo_findings_json, captured_at_ms
             FROM metric_snapshots
             WHERE workspace_id = ?1 AND node_id = ?2
             ORDER BY captured_at_ms DESC, id DESC
             LIMIT 1",
        )?;
        let raw = stmt
            .query_row(
                params![workspace_id.as_str(), node_id.as_str()],
                parse_snapshot_row,
            )
            .optional()?;
        raw.transpose()
    }

    pub fn insert_build_run(&self, run: &BuildRunRecord) -> Result<(), StoreError> {
        self.conn.execute(
            "INSERT INTO build_runs (
                id, workspace_id, branch, requested_by_node, kind, command, status,
                exit_code, duration_ms, self_error_count, contract_breakage_count,
                cross_node_error_count, sandbox_leak_count, diagnostics_json,
                started_at_ms, finished_at_ms
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16)",
            params![
                run.id.as_str(),
                run.workspace_id.as_str(),
                run.branch.as_str(),
                run.requested_by_node.as_str(),
                run.kind.as_str(),
                run.command.as_str(),
                run.status.as_str(),
                run.exit_code.map(i64::from),
                run.duration_ms.map(u64::cast_signed),
                i64::from(run.self_error_count),
                i64::from(run.contract_breakage_count),
                i64::from(run.cross_node_error_count),
                i64::from(run.sandbox_leak_count),
                run.diagnostics_json,
                run.started_at.as_epoch_ms().cast_signed(),
                run.finished_at.map(|ts| ts.as_epoch_ms().cast_signed()),
            ],
        )?;
        Ok(())
    }

    pub fn list_build_runs(
        &self,
        workspace_id: &WorkspaceId,
    ) -> Result<Vec<BuildRunRecord>, StoreError> {
        let mut stmt = self.conn.prepare(
            "SELECT id, workspace_id, branch, requested_by_node, kind, command, status,
                    exit_code, duration_ms, self_error_count, contract_breakage_count,
                    cross_node_error_count, sandbox_leak_count, diagnostics_json,
                    started_at_ms, finished_at_ms
             FROM build_runs
             WHERE workspace_id = ?1
             ORDER BY started_at_ms DESC, id DESC",
        )?;
        let rows = stmt.query_map([workspace_id.as_str()], parse_build_run_row)?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row??);
        }
        Ok(out)
    }
}

fn try_u32(val: i64, table: &'static str, column: &'static str) -> Result<u32, StoreError> {
    u32::try_from(val).map_err(|_| StoreError::CorruptRecord {
        table,
        column,
        detail: format!("out-of-range u32 value {val}"),
    })
}

fn try_i32(val: i64, table: &'static str, column: &'static str) -> Result<i32, StoreError> {
    i32::try_from(val).map_err(|_| StoreError::CorruptRecord {
        table,
        column,
        detail: format!("out-of-range i32 value {val}"),
    })
}

fn parse_snapshot_row(
    row: &Row<'_>,
) -> rusqlite::Result<Result<MetricSnapshotRecord, StoreError>> {
    let raw_id: String = row.get(0)?;
    let raw_ws: String = row.get(1)?;
    let raw_branch: String = row.get(2)?;
    let raw_node: String = row.get(3)?;
    let orders_7d: i64 = row.get(4)?;
    let red_alerts_7d: i64 = row.get(5)?;
    let rejections_7d: i64 = row.get(6)?;
    let boundary_blocks_7d: i64 = row.get(7)?;
    let expired_waivers: i64 = row.get(8)?;
    let max_fn_delta: i64 = row.get(9)?;
    let max_nest_delta: i64 = row.get(10)?;
    let short_ratio: f64 = row.get(11)?;
    let todo_delta: i64 = row.get(12)?;
    let illegal_deps_json: String = row.get(13)?;
    let sandbox_violations_json: String = row.get(14)?;
    let anti_demo_findings_json: String = row.get(15)?;
    let captured_ms: i64 = row.get(16)?;

    let parsed = (|| -> Result<MetricSnapshotRecord, StoreError> {
        let t = "metric_snapshots";
        Ok(MetricSnapshotRecord {
            id: NonEmptyText::parse(&raw_id).map_err(|e| StoreError::CorruptRecord {
                table: t,
                column: "id",
                detail: e.to_string(),
            })?,
            workspace_id: WorkspaceId::parse(&raw_ws).map_err(|e| StoreError::CorruptRecord {
                table: t,
                column: "workspace_id",
                detail: e.to_string(),
            })?,
            branch: NonEmptyText::parse(&raw_branch).map_err(|e| StoreError::CorruptRecord {
                table: t,
                column: "branch",
                detail: e.to_string(),
            })?,
            node_id: NodeId::parse(&raw_node).map_err(|e| StoreError::CorruptRecord {
                table: t,
                column: "node_id",
                detail: e.to_string(),
            })?,
            orders_7d: try_u32(orders_7d, t, "orders_7d")?,
            red_alerts_7d: try_u32(red_alerts_7d, t, "red_alerts_7d")?,
            rejections_7d: try_u32(rejections_7d, t, "rejections_7d")?,
            boundary_blocks_7d: try_u32(boundary_blocks_7d, t, "boundary_blocks_7d")?,
            expired_waivers: try_u32(expired_waivers, t, "expired_waivers")?,
            max_function_lines_delta: try_i32(max_fn_delta, t, "max_function_lines_delta")?,
            max_nesting_delta: try_i32(max_nest_delta, t, "max_nesting_delta")?,
            short_function_ratio: short_ratio,
            todo_hack_demo_delta: try_i32(todo_delta, t, "todo_hack_demo_delta")?,
            illegal_deps_json,
            sandbox_violations_json,
            anti_demo_findings_json,
            captured_at: TimestampMs::from_epoch_ms(captured_ms.cast_unsigned()),
        })
    })();

    Ok(parsed)
}

fn parse_build_run_row(row: &Row<'_>) -> rusqlite::Result<Result<BuildRunRecord, StoreError>> {
    let raw_id: String = row.get(0)?;
    let raw_ws: String = row.get(1)?;
    let raw_branch: String = row.get(2)?;
    let raw_node: String = row.get(3)?;
    let raw_kind: String = row.get(4)?;
    let raw_cmd: String = row.get(5)?;
    let raw_status: String = row.get(6)?;
    let raw_exit: Option<i64> = row.get(7)?;
    let raw_dur: Option<i64> = row.get(8)?;
    let self_errs: i64 = row.get(9)?;
    let contract_errs: i64 = row.get(10)?;
    let cross_errs: i64 = row.get(11)?;
    let sandbox_errs: i64 = row.get(12)?;
    let diagnostics_json: String = row.get(13)?;
    let started_ms: i64 = row.get(14)?;
    let finished_ms: Option<i64> = row.get(15)?;

    let parsed = (|| -> Result<BuildRunRecord, StoreError> {
        let t = "build_runs";
        let kind = BuildRunKind::parse(&raw_kind).ok_or_else(|| StoreError::CorruptRecord {
            table: t,
            column: "kind",
            detail: format!("unknown build kind '{raw_kind}'"),
        })?;
        let status = BuildRunStatus::parse(&raw_status).ok_or_else(|| StoreError::CorruptRecord {
            table: t,
            column: "status",
            detail: format!("unknown build status '{raw_status}'"),
        })?;
        let exit_code = match raw_exit {
            Some(code) => Some(try_i32(code, t, "exit_code")?),
            None => None,
        };
        Ok(BuildRunRecord {
            id: NonEmptyText::parse(&raw_id).map_err(|e| StoreError::CorruptRecord {
                table: t,
                column: "id",
                detail: e.to_string(),
            })?,
            workspace_id: WorkspaceId::parse(&raw_ws).map_err(|e| StoreError::CorruptRecord {
                table: t,
                column: "workspace_id",
                detail: e.to_string(),
            })?,
            branch: NonEmptyText::parse(&raw_branch).map_err(|e| StoreError::CorruptRecord {
                table: t,
                column: "branch",
                detail: e.to_string(),
            })?,
            requested_by_node: NodeId::parse(&raw_node).map_err(|e| StoreError::CorruptRecord {
                table: t,
                column: "requested_by_node",
                detail: e.to_string(),
            })?,
            kind,
            command: NonEmptyText::parse(&raw_cmd).map_err(|e| StoreError::CorruptRecord {
                table: t,
                column: "command",
                detail: e.to_string(),
            })?,
            status,
            exit_code,
            duration_ms: raw_dur.map(i64::cast_unsigned),
            self_error_count: try_u32(self_errs, t, "self_error_count")?,
            contract_breakage_count: try_u32(contract_errs, t, "contract_breakage_count")?,
            cross_node_error_count: try_u32(cross_errs, t, "cross_node_error_count")?,
            sandbox_leak_count: try_u32(sandbox_errs, t, "sandbox_leak_count")?,
            diagnostics_json,
            started_at: TimestampMs::from_epoch_ms(started_ms.cast_unsigned()),
            finished_at: finished_ms.map(|ms| TimestampMs::from_epoch_ms(ms.cast_unsigned())),
        })
    })();

    Ok(parsed)
}
