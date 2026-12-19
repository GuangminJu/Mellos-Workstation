use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use mellos_core::data::node::{ManagedNode, NodeId};
use mellos_core::data::paths::{RelDirPath, RelFilePath, RepoRoot};
use mellos_core::data::thought::{Thought, ThoughtLevel};
use mellos_core::data::timestamp::TimestampMs;
use mellos_core::data::tree::TreeTopology;
use mellos_core::data::work_order::{OrderState, WorkOrder};
use mellos_core::rules::path_ownership::resolve_owner;
use mellos_metrics::cpp_plugin::{CppIncludeAuditReport, audit_cpp_includes};
use mellos_metrics::git_hotspots::{FileChurn, collect_git_churn, rank_hotspots};
use mellos_metrics::treesitter_scan::{FileStructuralMetrics, scan_source_str};
use mellos_store::approvals::{ApprovalRepository, WaiverRecord, WaiverRecordState};
use mellos_store::metrics_repo::{
    AntiDemoFindingRecord, IllegalDependencyRecord, MetricSnapshotRecord, MetricsRepository,
    SandboxViolationRecord,
};
use mellos_store::thoughts::ThoughtRepository;
use mellos_store::work_orders::WorkOrderRepository;
use mellos_store::workspaces::WorkspaceId;
use serde::Serialize;

use crate::api_error::ApiError;
use crate::dto::{AntiDemoFindingDto, DependencyEdgeDto};
use crate::id_gen::{generate_non_empty_id, now_timestamp_ms};
use crate::orchestrator::Orchestrator;
use crate::workspace_loader::node_abs_dir;

#[derive(Debug, Clone, Serialize)]
pub struct OrgCouplingMetricsDto {
    pub orders_7d: u32,
    pub red_alerts_7d: u32,
    pub rejections_7d: u32,
    pub boundary_blocks_7d: u32,
    pub expired_waivers: u32,
}

#[derive(Debug, Clone, Serialize)]
pub struct HotspotDto {
    pub rel_path: String,
    pub commits_30d: u32,
    pub cyclomatic_approx: u32,
}

#[derive(Debug, Clone, Serialize)]
pub struct CodeDeltaMetricsDto {
    pub max_function_lines_delta: i32,
    pub max_nesting_delta: i32,
    pub short_function_ratio: f64,
    pub todo_hack_demo_delta: i32,
    pub hotspots: Vec<HotspotDto>,
}

#[derive(Debug, Clone, Serialize)]
pub struct NodeMetricsDto {
    pub node_id: NodeId,
    pub org_coupling: OrgCouplingMetricsDto,
    pub code_delta: CodeDeltaMetricsDto,
    pub illegal_dependencies: Vec<DependencyEdgeDto>,
    pub sandbox_reference_violations: Vec<String>,
    pub anti_demo_findings: Vec<AntiDemoFindingDto>,
}

#[derive(Debug, Clone, Serialize)]
pub struct WorkspaceMetricsResponse {
    pub workspace_id: WorkspaceId,
    pub captured_at: TimestampMs,
    pub nodes: Vec<NodeMetricsDto>,
}

struct ComputedNodeMetrics {
    dto: NodeMetricsDto,
    illegal_deps: Vec<IllegalDependencyRecord>,
    sandbox_violations: Vec<SandboxViolationRecord>,
}

impl Orchestrator {
    /// Collects deterministic Track-A metrics & Track-B findings for `GET /api/v1/workspaces/:id/metrics`.
    pub fn get_workspace_metrics(
        &self,
        workspace_id: &WorkspaceId,
        filter_node: Option<&NodeId>,
    ) -> Result<WorkspaceMetricsResponse, ApiError> {
        let now = now_timestamp_ms();
        let (repo_root, branch, tree, boundary_blocks, findings_map) =
            self.with_workspace(workspace_id, |ws| {
                Ok((
                    ws.repo_root.clone(),
                    ws.branch.clone(),
                    ws.config.topology.clone(),
                    ws.boundary_blocks_count.clone(),
                    ws.last_anti_demo_findings.clone(),
                ))
            })?;

        let (thoughts, orders, waivers) = {
            let conn = self
                .store
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let thoughts =
                ThoughtRepository::new(conn.conn()).list_for_branch(workspace_id, &branch)?;
            let orders =
                WorkOrderRepository::new(conn.conn()).list_for_branch(workspace_id, &branch)?;
            let waivers = ApprovalRepository::new(conn.conn()).list_all_waivers(workspace_id)?;
            (thoughts, orders, waivers)
        };

        let root_path = PathBuf::from(repo_root.as_str());
        let churn = collect_git_churn(&root_path, 30).unwrap_or_default();
        let cutoff_7d = now.as_epoch_ms().saturating_sub(7 * 86_400_000);
        let cpp_files = collect_repo_cpp_files(&root_path);
        let cpp_audit = audit_cpp_includes(&root_path, &tree, &cpp_files, &[]).unwrap_or_default();

        let mut node_metrics = Vec::new();
        for node in tree.nodes() {
            if let Some(target) = filter_node
                && node.id() != target
            {
                continue;
            }
            let computed = compute_node_metrics(
                &root_path,
                &tree,
                node,
                &thoughts,
                &orders,
                &waivers,
                &churn,
                &cpp_audit,
                boundary_blocks.get(node.id()).copied().unwrap_or(0),
                findings_map.get(node.id()).map_or(&[][..], Vec::as_slice),
                cutoff_7d,
                now,
            );
            let snapshot_rec = MetricSnapshotRecord {
                id: generate_non_empty_id("mtr"),
                workspace_id: workspace_id.clone(),
                branch: branch.clone(),
                node_id: node.id().clone(),
                orders_7d: computed.dto.org_coupling.orders_7d,
                red_alerts_7d: computed.dto.org_coupling.red_alerts_7d,
                rejections_7d: computed.dto.org_coupling.rejections_7d,
                boundary_blocks_7d: computed.dto.org_coupling.boundary_blocks_7d,
                expired_waivers: computed.dto.org_coupling.expired_waivers,
                max_function_lines_delta: computed.dto.code_delta.max_function_lines_delta,
                max_nesting_delta: computed.dto.code_delta.max_nesting_delta,
                short_function_ratio: computed.dto.code_delta.short_function_ratio,
                todo_hack_demo_delta: computed.dto.code_delta.todo_hack_demo_delta,
                illegal_deps: computed.illegal_deps,
                sandbox_violations: computed.sandbox_violations,
                anti_demo_findings: findings_map.get(node.id()).cloned().unwrap_or_default(),
                captured_at: now,
            };
            let stored = {
                let conn = self
                    .store
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                MetricsRepository::new(conn.conn()).insert_snapshot(&snapshot_rec)
            };
            if let Err(err) = stored {
                eprintln!(
                    "mellosd: metrics snapshot for {} not recorded: {err}",
                    node.id()
                );
            }
            node_metrics.push(computed.dto);
        }

        Ok(WorkspaceMetricsResponse {
            workspace_id: workspace_id.clone(),
            captured_at: now,
            nodes: node_metrics,
        })
    }
}

#[allow(clippy::too_many_arguments)]
fn compute_node_metrics(
    repo_root: &Path,
    tree: &TreeTopology,
    node: &ManagedNode,
    thoughts: &[Thought],
    orders: &[WorkOrder],
    waivers: &[WaiverRecord],
    churn: &[FileChurn],
    cpp_audit: &CppIncludeAuditReport,
    boundary_blocks_7d: u32,
    findings: &[AntiDemoFindingRecord],
    cutoff_7d: u64,
    now: TimestampMs,
) -> ComputedNodeMetrics {
    let nid = node.id();
    let org_coupling = compute_org_coupling(
        nid,
        thoughts,
        orders,
        waivers,
        boundary_blocks_7d,
        cutoff_7d,
        now,
    );

    let (max_fn, max_nest, short_ratio, todo_count, file_scans) =
        scan_node_source_files(repo_root, tree, node);
    let complexity_map: BTreeMap<RelFilePath, u32> = file_scans
        .iter()
        .map(|s| (s.rel_path.clone(), s.approximate_cyclomatic))
        .collect();
    let hotspots = rank_hotspots(churn, &complexity_map, 5)
        .into_iter()
        .map(|h| HotspotDto {
            rel_path: h.rel_path.as_str().to_owned(),
            commits_30d: h.commits_30d,
            cyclomatic_approx: h.cyclomatic_approx,
        })
        .collect();

    let illegal_deps: Vec<IllegalDependencyRecord> = cpp_audit
        .illegal_deps
        .iter()
        .filter(|dep| dep.from_node == *nid)
        .cloned()
        .collect();
    let illegal_dependencies = illegal_deps
        .iter()
        .map(|dep| DependencyEdgeDto {
            from_node: dep.from_node.clone(),
            to_node: dep.to_node.clone(),
            declared: false,
            illegal: true,
            reason: Some(dep.detail.as_str().to_owned()),
            active_order_count: 0,
        })
        .collect();

    let sandbox_violations: Vec<SandboxViolationRecord> = cpp_audit
        .sandbox_violations
        .iter()
        .filter(|sv| resolve_owner(tree, &sv.source_file).owner_id == *nid)
        .cloned()
        .collect();
    let sandbox_reference_violations = sandbox_violations
        .iter()
        .map(|sv| {
            format!(
                "{} -> {} (sandbox '{}')",
                sv.source_file.as_str(),
                sv.referenced_path.as_str(),
                sv.referenced_sandbox.as_str()
            )
        })
        .collect();

    ComputedNodeMetrics {
        dto: NodeMetricsDto {
            node_id: nid.clone(),
            org_coupling,
            code_delta: CodeDeltaMetricsDto {
                max_function_lines_delta: max_fn,
                max_nesting_delta: max_nest,
                short_function_ratio: short_ratio,
                todo_hack_demo_delta: todo_count,
                hotspots,
            },
            illegal_dependencies,
            sandbox_reference_violations,
            anti_demo_findings: findings.iter().map(AntiDemoFindingDto::from).collect(),
        },
        illegal_deps,
        sandbox_violations,
    }
}

fn compute_org_coupling(
    nid: &NodeId,
    thoughts: &[Thought],
    orders: &[WorkOrder],
    waivers: &[WaiverRecord],
    boundary_blocks_7d: u32,
    cutoff_7d: u64,
    now: TimestampMs,
) -> OrgCouplingMetricsDto {
    let orders_7d = u32::try_from(
        orders
            .iter()
            .filter(|o| {
                (o.from_node() == nid || o.to_node() == nid)
                    && o.created_at().as_epoch_ms() >= cutoff_7d
            })
            .count(),
    )
    .unwrap_or(u32::MAX);
    let red_alerts_7d = u32::try_from(
        thoughts
            .iter()
            .filter(|t| {
                t.node_id() == nid
                    && t.level() == ThoughtLevel::Red
                    && t.created_at().as_epoch_ms() >= cutoff_7d
            })
            .count(),
    )
    .unwrap_or(u32::MAX);
    let rejections_7d = u32::try_from(
        orders
            .iter()
            .filter(|o| {
                o.to_node() == nid
                    && matches!(o.state(), OrderState::Rejected { .. })
                    && o.updated_at().as_epoch_ms() >= cutoff_7d
            })
            .count(),
    )
    .unwrap_or(u32::MAX);
    let expired_waivers = u32::try_from(
        waivers
            .iter()
            .filter(|w| match &w.state {
                WaiverRecordState::Approved { waiver } => {
                    waiver.node_id() == nid && waiver.expires_at().is_expired_at(now)
                }
                _ => false,
            })
            .count(),
    )
    .unwrap_or(u32::MAX);
    OrgCouplingMetricsDto {
        orders_7d,
        red_alerts_7d,
        rejections_7d,
        boundary_blocks_7d,
        expired_waivers,
    }
}

fn scan_node_source_files(
    repo_root: &Path,
    tree: &TreeTopology,
    node: &ManagedNode,
) -> (i32, i32, f64, i32, Vec<FileStructuralMetrics>) {
    let abs_dir = node_abs_dir(
        &RepoRoot::parse(&repo_root.display().to_string()).expect("valid root"),
        node.dir(),
    );
    let mut scans = Vec::new();
    collect_source_scans(repo_root, &abs_dir, tree, node.id(), &mut scans, 0);

    let mut max_fn = 0i32;
    let mut max_nest = 0i32;
    let mut total_fns = 0u32;
    let mut short_fns = 0u32;
    let mut todo_markers = 0i32;

    for scan in &scans {
        max_fn = max_fn.max(i32::try_from(scan.max_function_lines).unwrap_or(i32::MAX));
        max_nest = max_nest.max(i32::try_from(scan.max_nesting_depth).unwrap_or(i32::MAX));
        total_fns = total_fns.saturating_add(scan.function_count);
        short_fns = short_fns.saturating_add(scan.short_function_count);
        todo_markers = todo_markers
            .saturating_add(i32::try_from(scan.marker_counts.total()).unwrap_or(i32::MAX));
    }

    let short_ratio = if total_fns == 0 {
        0.0
    } else {
        f64::from(short_fns) / f64::from(total_fns)
    };
    (max_fn, max_nest, short_ratio, todo_markers, scans)
}

fn collect_source_scans(
    repo_root: &Path,
    dir: &Path,
    tree: &TreeTopology,
    owner_node_id: &NodeId,
    out: &mut Vec<FileStructuralMetrics>,
    depth: usize,
) {
    if depth > 6 || out.len() >= 100 {
        return;
    }
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let Ok(ft) = entry.file_type() else {
            continue;
        };
        let path = entry.path();
        if ft.is_dir() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if name.starts_with('.') || name == "target" || name == "node_modules" {
                continue;
            }
            if let Ok(rel_os) = path.strip_prefix(repo_root)
                && let Ok(rel_dir) = RelDirPath::parse(&rel_os.to_string_lossy())
                && tree
                    .get_by_dir(&rel_dir)
                    .is_some_and(|n| n.id() != owner_node_id)
            {
                continue;
            }
            collect_source_scans(repo_root, &path, tree, owner_node_id, out, depth + 1);
            continue;
        }
        let Ok(rel_os) = path.strip_prefix(repo_root) else {
            continue;
        };
        let Ok(rel_file) = RelFilePath::parse(&rel_os.to_string_lossy()) else {
            continue;
        };
        if resolve_owner(tree, &rel_file).owner_id != *owner_node_id {
            continue;
        }
        if let Ok(content) = std::fs::read_to_string(&path)
            && let Ok(metrics) = scan_source_str(&rel_file, &content)
        {
            out.push(metrics);
        }
    }
}

#[must_use]
pub(crate) fn is_cpp_source_file(rel: &RelFilePath) -> bool {
    Path::new(rel.as_str())
        .extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| {
            matches!(
                ext.to_ascii_lowercase().as_str(),
                "c" | "cc" | "cpp" | "cxx" | "h" | "hh" | "hpp" | "hxx" | "inl"
            )
        })
}

fn collect_repo_cpp_files(repo_root: &Path) -> Vec<RelFilePath> {
    let mut out = Vec::new();
    collect_cpp_walk(repo_root, repo_root, &mut out, 0);
    out
}

fn collect_cpp_walk(repo_root: &Path, dir: &Path, out: &mut Vec<RelFilePath>, depth: usize) {
    if depth > 6 || out.len() >= 200 {
        return;
    }
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let Ok(ft) = entry.file_type() else {
            continue;
        };
        let path = entry.path();
        if ft.is_dir() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if !name.starts_with('.') && name != "target" && name != "node_modules" {
                collect_cpp_walk(repo_root, &path, out, depth + 1);
            }
            continue;
        }
        if let Ok(rel_os) = path.strip_prefix(repo_root)
            && let Ok(rel) = RelFilePath::parse(&rel_os.to_string_lossy())
            && is_cpp_source_file(&rel)
        {
            out.push(rel);
        }
    }
}
