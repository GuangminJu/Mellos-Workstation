import type { BuildRunId, IsoTimestamp, NodeId, WorkspaceId } from './identifiers';
import type { AgentKind, DependencyEdge } from './topology';

export type DiagnosticAttribution =
  | 'self_error'
  | 'cross_node_breakage'
  | 'contract_breakage'
  | 'unmanaged_path';

export interface AttributedDiagnostic {
  readonly file_path: string;
  readonly line: number | null;
  readonly column: number | null;
  readonly severity: 'error' | 'warning';
  readonly message: string;
  readonly owner_node_id: NodeId | null;
  readonly attribution: DiagnosticAttribution;
}

export type BuildRunStatus = 'queued' | 'running' | 'passed' | 'failed' | 'cancelled';

export interface BuildRunResult {
  readonly run_id: BuildRunId;
  readonly kind: 'build' | 'test' | 'build_and_test';
  readonly requested_by_node: NodeId;
  readonly status: BuildRunStatus;
  readonly exit_code: number | null;
  readonly duration_ms: number | null;
  readonly diagnostics: readonly AttributedDiagnostic[];
  readonly self_error_count: number;
  readonly cross_node_error_count: number;
  readonly started_at: IsoTimestamp | null;
  readonly finished_at: IsoTimestamp | null;
}

export interface OrgCouplingMetrics {
  readonly orders_7d: number;
  readonly red_alerts_7d: number;
  readonly rejections_7d: number;
  readonly boundary_blocks_7d: number;
  readonly expired_waivers: number;
}

export interface CodeHotspot {
  readonly rel_path: string;
  readonly commits_30d: number;
  readonly cyclomatic_approx: number;
}

export interface CodeDeltaMetrics {
  readonly max_function_lines_delta: number;
  readonly max_nesting_delta: number;
  readonly short_function_ratio: number;
  readonly todo_hack_demo_delta: number;
  readonly hotspots: readonly CodeHotspot[];
}

export type AntiDemoCategory =
  | 'hardcode_branch'
  | 'demo_placeholder'
  | 'generality_erosion'
  | 'invariant_leak'
  | 'other';

export interface AntiDemoFinding {
  readonly severity: 'warning' | 'error' | 'info';
  readonly category: AntiDemoCategory;
  readonly rel_path: string;
  readonly line: number | null;
  readonly summary: string;
  readonly reviewer_agent: AgentKind;
}

export interface NodeMetricsSnapshot {
  readonly node_id: NodeId;
  readonly org_coupling: OrgCouplingMetrics;
  readonly code_delta: CodeDeltaMetrics;
  readonly illegal_dependencies: readonly DependencyEdge[];
  readonly sandbox_reference_violations: readonly string[];
  readonly anti_demo_findings: readonly AntiDemoFinding[];
}

export interface MetricsBundle {
  readonly workspace_id: WorkspaceId;
  readonly captured_at: IsoTimestamp;
  readonly nodes: readonly NodeMetricsSnapshot[];
}
