use mellos_core::data::node::{AgentKind, NodeId};
use mellos_core::data::paths::RelFilePath;
use mellos_core::data::text::NonEmptyText;
use mellos_core::data::timestamp::TimestampMs;
use mellos_core::rules::build_attribution::{
    AttributedDiagnostic, BuildDiagnostic, DiagnosticAttribution, DiagnosticSeverity,
};
use rusqlite::{Connection, OptionalExtension, Row, params};
use serde::{Deserialize, Serialize};

use crate::error::StoreError;
use crate::workspaces::WorkspaceId;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum AntiDemoSeverity {
    Info,
    Warning,
    Error,
}

impl AntiDemoSeverity {
    #[must_use]
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim() {
            "info" => Some(Self::Info),
            "warning" => Some(Self::Warning),
            "error" => Some(Self::Error),
            _ => None,
        }
    }

    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Info => "info",
            Self::Warning => "warning",
            Self::Error => "error",
        }
    }
}

/// Exact 5-variant anti-demo finding category aligned with `wire-protocol.md`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum AntiDemoCategory {
    HardcodeBranch,
    DemoPlaceholder,
    GeneralityErosion,
    InvariantLeak,
    Other,
}

impl AntiDemoCategory {
    #[must_use]
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim() {
            "hardcode_branch" => Some(Self::HardcodeBranch),
            "demo_placeholder" => Some(Self::DemoPlaceholder),
            "generality_erosion" => Some(Self::GeneralityErosion),
            "invariant_leak" => Some(Self::InvariantLeak),
            "other" => Some(Self::Other),
            _ => None,
        }
    }

    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::HardcodeBranch => "hardcode_branch",
            Self::DemoPlaceholder => "demo_placeholder",
            Self::GeneralityErosion => "generality_erosion",
            Self::InvariantLeak => "invariant_leak",
            Self::Other => "other",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct AntiDemoFindingRecord {
    pub severity: AntiDemoSeverity,
    pub category: AntiDemoCategory,
    pub rel_path: RelFilePath,
    pub line: Option<u32>,
    pub summary: NonEmptyText,
    pub reviewer_agent: AgentKind,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct IllegalDependencyRecord {
    pub from_node: NodeId,
    pub to_node: NodeId,
    pub file_path: RelFilePath,
    pub detail: NonEmptyText,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SandboxViolationRecord {
    pub source_file: RelFilePath,
    pub referenced_sandbox: NodeId,
    pub referenced_path: RelFilePath,
}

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
    pub illegal_deps: Vec<IllegalDependencyRecord>,
    pub sandbox_violations: Vec<SandboxViolationRecord>,
    pub anti_demo_findings: Vec<AntiDemoFindingRecord>,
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
    pub diagnostics: Vec<AttributedDiagnostic>,
    pub started_at: TimestampMs,
    pub finished_at: Option<TimestampMs>,
}

#[derive(Serialize, Deserialize)]
struct StoredAntiDemoFinding {
    severity: String,
    category: String,
    rel_path: String,
    line: Option<u32>,
    summary: String,
    reviewer_agent: String,
}

#[derive(Serialize, Deserialize)]
struct StoredIllegalDep {
    from_node: String,
    to_node: String,
    file_path: String,
    detail: String,
}

#[derive(Serialize, Deserialize)]
struct StoredSandboxViolation {
    source_file: String,
    referenced_sandbox: String,
    referenced_path: String,
}

#[derive(Serialize, Deserialize)]
struct StoredAttributedDiagnostic {
    file: String,
    line: Option<u32>,
    column: Option<u32>,
    severity: String,
    message: String,
    owner_node: String,
    attribution_kind: String,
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
        let illegal_json = encode_illegal_deps(&snapshot.illegal_deps)?;
        let sandbox_json = encode_sandbox_violations(&snapshot.sandbox_violations)?;
        let findings_json = encode_anti_demo_findings(&snapshot.anti_demo_findings)?;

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
                illegal_json,
                sandbox_json,
                findings_json,
                StoreError::encode_timestamp(
                    snapshot.captured_at,
                    "metric_snapshots",
                    "captured_at_ms"
                )?,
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
        let t = "build_runs";
        let diagnostics_json = encode_diagnostics(&run.diagnostics)?;
        let duration_ms = match run.duration_ms {
            Some(dur) => Some(StoreError::encode_u64(dur, t, "duration_ms")?),
            None => None,
        };
        let finished_ms = match run.finished_at {
            Some(ts) => Some(StoreError::encode_timestamp(ts, t, "finished_at_ms")?),
            None => None,
        };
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
                duration_ms,
                i64::from(run.self_error_count),
                i64::from(run.contract_breakage_count),
                i64::from(run.cross_node_error_count),
                i64::from(run.sandbox_leak_count),
                diagnostics_json,
                StoreError::encode_timestamp(run.started_at, t, "started_at_ms")?,
                finished_ms,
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

fn encode_illegal_deps(items: &[IllegalDependencyRecord]) -> Result<String, StoreError> {
    let stored: Vec<StoredIllegalDep> = items
        .iter()
        .map(|item| StoredIllegalDep {
            from_node: item.from_node.as_str().to_owned(),
            to_node: item.to_node.as_str().to_owned(),
            file_path: item.file_path.as_str().to_owned(),
            detail: item.detail.as_str().to_owned(),
        })
        .collect();
    serde_json::to_string(&stored).map_err(|source| StoreError::Json {
        context: "metric_snapshots.illegal_deps_json",
        source,
    })
}

fn decode_illegal_deps(json: &str) -> Result<Vec<IllegalDependencyRecord>, StoreError> {
    let stored: Vec<StoredIllegalDep> =
        serde_json::from_str(json).map_err(|source| StoreError::Json {
            context: "metric_snapshots.illegal_deps_json",
            source,
        })?;
    let corrupt = |detail: String| StoreError::CorruptRecord {
        table: "metric_snapshots",
        column: "illegal_deps_json",
        detail,
    };
    let mut out = Vec::with_capacity(stored.len());
    for item in stored {
        out.push(IllegalDependencyRecord {
            from_node: NodeId::parse(&item.from_node).map_err(|e| corrupt(e.to_string()))?,
            to_node: NodeId::parse(&item.to_node).map_err(|e| corrupt(e.to_string()))?,
            file_path: RelFilePath::parse(&item.file_path).map_err(|e| corrupt(e.to_string()))?,
            detail: NonEmptyText::parse(&item.detail).map_err(|e| corrupt(e.to_string()))?,
        });
    }
    Ok(out)
}

fn encode_sandbox_violations(items: &[SandboxViolationRecord]) -> Result<String, StoreError> {
    let stored: Vec<StoredSandboxViolation> = items
        .iter()
        .map(|item| StoredSandboxViolation {
            source_file: item.source_file.as_str().to_owned(),
            referenced_sandbox: item.referenced_sandbox.as_str().to_owned(),
            referenced_path: item.referenced_path.as_str().to_owned(),
        })
        .collect();
    serde_json::to_string(&stored).map_err(|source| StoreError::Json {
        context: "metric_snapshots.sandbox_violations_json",
        source,
    })
}

fn decode_sandbox_violations(json: &str) -> Result<Vec<SandboxViolationRecord>, StoreError> {
    let stored: Vec<StoredSandboxViolation> =
        serde_json::from_str(json).map_err(|source| StoreError::Json {
            context: "metric_snapshots.sandbox_violations_json",
            source,
        })?;
    let corrupt = |detail: String| StoreError::CorruptRecord {
        table: "metric_snapshots",
        column: "sandbox_violations_json",
        detail,
    };
    let mut out = Vec::with_capacity(stored.len());
    for item in stored {
        out.push(SandboxViolationRecord {
            source_file: RelFilePath::parse(&item.source_file)
                .map_err(|e| corrupt(e.to_string()))?,
            referenced_sandbox: NodeId::parse(&item.referenced_sandbox)
                .map_err(|e| corrupt(e.to_string()))?,
            referenced_path: RelFilePath::parse(&item.referenced_path)
                .map_err(|e| corrupt(e.to_string()))?,
        });
    }
    Ok(out)
}

fn encode_anti_demo_findings(items: &[AntiDemoFindingRecord]) -> Result<String, StoreError> {
    let stored: Vec<StoredAntiDemoFinding> = items
        .iter()
        .map(|item| StoredAntiDemoFinding {
            severity: item.severity.as_str().to_owned(),
            category: item.category.as_str().to_owned(),
            rel_path: item.rel_path.as_str().to_owned(),
            line: item.line,
            summary: item.summary.as_str().to_owned(),
            reviewer_agent: item.reviewer_agent.as_str().to_owned(),
        })
        .collect();
    serde_json::to_string(&stored).map_err(|source| StoreError::Json {
        context: "metric_snapshots.anti_demo_findings_json",
        source,
    })
}

fn decode_anti_demo_findings(json: &str) -> Result<Vec<AntiDemoFindingRecord>, StoreError> {
    let stored: Vec<StoredAntiDemoFinding> =
        serde_json::from_str(json).map_err(|source| StoreError::Json {
            context: "metric_snapshots.anti_demo_findings_json",
            source,
        })?;
    let corrupt = |detail: String| StoreError::CorruptRecord {
        table: "metric_snapshots",
        column: "anti_demo_findings_json",
        detail,
    };
    let mut out = Vec::with_capacity(stored.len());
    for item in stored {
        let severity = AntiDemoSeverity::parse(&item.severity)
            .ok_or_else(|| corrupt(format!("unknown severity '{}'", item.severity)))?;
        let category = AntiDemoCategory::parse(&item.category)
            .ok_or_else(|| corrupt(format!("unknown category '{}'", item.category)))?;
        out.push(AntiDemoFindingRecord {
            severity,
            category,
            rel_path: RelFilePath::parse(&item.rel_path).map_err(|e| corrupt(e.to_string()))?,
            line: item.line,
            summary: NonEmptyText::parse(&item.summary).map_err(|e| corrupt(e.to_string()))?,
            reviewer_agent: AgentKind::parse(&item.reviewer_agent)
                .map_err(|e| corrupt(e.to_string()))?,
        });
    }
    Ok(out)
}

fn encode_diagnostics(items: &[AttributedDiagnostic]) -> Result<String, StoreError> {
    let stored: Vec<StoredAttributedDiagnostic> = items
        .iter()
        .map(|item| {
            let severity = match item.diagnostic.severity {
                DiagnosticSeverity::Error => "error",
                DiagnosticSeverity::Warning => "warning",
            };
            let attribution_kind = match &item.attribution {
                DiagnosticAttribution::SelfError => "self_error",
                DiagnosticAttribution::ContractBreakage { .. } => "contract_breakage",
                DiagnosticAttribution::CrossNodeBreakage { .. } => "cross_node_breakage",
                DiagnosticAttribution::SandboxLeak { .. } => "sandbox_leak",
            };
            StoredAttributedDiagnostic {
                file: item.diagnostic.file.as_str().to_owned(),
                line: item.diagnostic.line,
                column: item.diagnostic.column,
                severity: severity.to_owned(),
                message: item.diagnostic.message.as_str().to_owned(),
                owner_node: item.owner_node.as_str().to_owned(),
                attribution_kind: attribution_kind.to_owned(),
            }
        })
        .collect();
    serde_json::to_string(&stored).map_err(|source| StoreError::Json {
        context: "build_runs.diagnostics_json",
        source,
    })
}

fn decode_diagnostics(json: &str) -> Result<Vec<AttributedDiagnostic>, StoreError> {
    let stored: Vec<StoredAttributedDiagnostic> =
        serde_json::from_str(json).map_err(|source| StoreError::Json {
            context: "build_runs.diagnostics_json",
            source,
        })?;
    let corrupt = |detail: String| StoreError::CorruptRecord {
        table: "build_runs",
        column: "diagnostics_json",
        detail,
    };
    let mut out = Vec::with_capacity(stored.len());
    for item in stored {
        let severity = match item.severity.as_str() {
            "error" => DiagnosticSeverity::Error,
            "warning" => DiagnosticSeverity::Warning,
            other => return Err(corrupt(format!("unknown diagnostic severity '{other}'"))),
        };
        let owner_node = NodeId::parse(&item.owner_node).map_err(|e| corrupt(e.to_string()))?;
        let attribution = match item.attribution_kind.as_str() {
            "self_error" => DiagnosticAttribution::SelfError,
            "contract_breakage" => DiagnosticAttribution::ContractBreakage {
                contract_node: owner_node.clone(),
            },
            "cross_node_breakage" => DiagnosticAttribution::CrossNodeBreakage {
                owner_node: owner_node.clone(),
            },
            "sandbox_leak" => DiagnosticAttribution::SandboxLeak {
                sandbox_node: owner_node.clone(),
            },
            other => return Err(corrupt(format!("unknown attribution kind '{other}'"))),
        };
        out.push(AttributedDiagnostic {
            diagnostic: BuildDiagnostic {
                file: RelFilePath::parse(&item.file).map_err(|e| corrupt(e.to_string()))?,
                line: item.line,
                column: item.column,
                severity,
                message: NonEmptyText::parse(&item.message).map_err(|e| corrupt(e.to_string()))?,
            },
            owner_node,
            attribution,
        });
    }
    Ok(out)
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

fn parse_snapshot_row(row: &Row<'_>) -> rusqlite::Result<Result<MetricSnapshotRecord, StoreError>> {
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
            illegal_deps: decode_illegal_deps(&illegal_deps_json)?,
            sandbox_violations: decode_sandbox_violations(&sandbox_violations_json)?,
            anti_demo_findings: decode_anti_demo_findings(&anti_demo_findings_json)?,
            captured_at: StoreError::decode_timestamp(captured_ms, t, "captured_at_ms")?,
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
        let status =
            BuildRunStatus::parse(&raw_status).ok_or_else(|| StoreError::CorruptRecord {
                table: t,
                column: "status",
                detail: format!("unknown build status '{raw_status}'"),
            })?;
        let exit_code = match raw_exit {
            Some(code) => Some(try_i32(code, t, "exit_code")?),
            None => None,
        };
        let duration_ms = match raw_dur {
            Some(dur) => Some(StoreError::decode_u64(dur, t, "duration_ms")?),
            None => None,
        };
        let finished_at = match finished_ms {
            Some(ms) => Some(StoreError::decode_timestamp(ms, t, "finished_at_ms")?),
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
            duration_ms,
            self_error_count: try_u32(self_errs, t, "self_error_count")?,
            contract_breakage_count: try_u32(contract_errs, t, "contract_breakage_count")?,
            cross_node_error_count: try_u32(cross_errs, t, "cross_node_error_count")?,
            sandbox_leak_count: try_u32(sandbox_errs, t, "sandbox_leak_count")?,
            diagnostics: decode_diagnostics(&diagnostics_json)?,
            started_at: StoreError::decode_timestamp(started_ms, t, "started_at_ms")?,
            finished_at,
        })
    })();

    Ok(parsed)
}
