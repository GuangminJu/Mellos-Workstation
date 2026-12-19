import {
  parseBuildRunId,
  parseIsoTimestamp,
  parseNodeId,
  parseWorkspaceId,
} from '../domain/identifiers';
import { ok, type Result } from '../domain/result';
import type {
  AntiDemoCategory,
  AntiDemoFinding,
  AttributedDiagnostic,
  BuildRunResult,
  BuildRunStatus,
  CodeHotspot,
  DiagnosticAttribution,
  MetricsBundle,
  NodeMetricsSnapshot,
} from '../domain/telemetry';
import {
  asRecord,
  readArray,
  readBrand,
  readEnum,
  readNullableBrand,
  readNullableNumber,
  readNumber,
  readString,
  readStringArray,
  type DecodeError,
} from './decodePrimitives';
import { decodeDependencyEdge } from './dependencyEdgeDecoder';

const ATTRIBUTIONS: readonly DiagnosticAttribution[] = [
  'self_error',
  'cross_node_breakage',
  'contract_breakage',
  'unmanaged_path',
];

const BUILD_STATUSES: readonly BuildRunStatus[] = [
  'queued',
  'running',
  'passed',
  'failed',
  'cancelled',
];

export function decodeAttributedDiagnostic(
  raw: unknown,
  path: string,
): Result<AttributedDiagnostic, DecodeError> {
  const rec = asRecord(raw, path);
  if (!rec.ok) return rec;
  const filePath = readString(rec.value, 'file_path', path);
  if (!filePath.ok) return filePath;
  const line = readNullableNumber(rec.value, 'line', path);
  if (!line.ok) return line;
  const column = readNullableNumber(rec.value, 'column', path);
  if (!column.ok) return column;
  const severity = readEnum(rec.value, 'severity', ['error', 'warning'] as const, path);
  if (!severity.ok) return severity;
  const message = readString(rec.value, 'message', path);
  if (!message.ok) return message;
  const ownerNodeId = readNullableBrand(rec.value, 'owner_node_id', path, parseNodeId);
  if (!ownerNodeId.ok) return ownerNodeId;
  const attribution = readEnum(rec.value, 'attribution', ATTRIBUTIONS, path);
  if (!attribution.ok) return attribution;

  return ok({
    file_path: filePath.value,
    line: line.value,
    column: column.value,
    severity: severity.value,
    message: message.value,
    owner_node_id: ownerNodeId.value,
    attribution: attribution.value,
  });
}

export function decodeBuildRunResult(
  raw: unknown,
  path: string,
): Result<BuildRunResult, DecodeError> {
  const rec = asRecord(raw, path);
  if (!rec.ok) return rec;
  const runId = readBrand(rec.value, 'run_id', path, parseBuildRunId);
  if (!runId.ok) return runId;
  const kind = readEnum(rec.value, 'kind', ['build', 'test', 'build_and_test'] as const, path);
  if (!kind.ok) return kind;
  const requestedByNode = readBrand(rec.value, 'requested_by_node', path, parseNodeId);
  if (!requestedByNode.ok) return requestedByNode;
  const status = readEnum(rec.value, 'status', BUILD_STATUSES, path);
  if (!status.ok) return status;
  const exitCode = readNullableNumber(rec.value, 'exit_code', path);
  if (!exitCode.ok) return exitCode;
  const durationMs = readNullableNumber(rec.value, 'duration_ms', path);
  if (!durationMs.ok) return durationMs;
  const diagnostics = readArray(rec.value, 'diagnostics', path, decodeAttributedDiagnostic);
  if (!diagnostics.ok) return diagnostics;
  const selfErrorCount = readNumber(rec.value, 'self_error_count', path);
  if (!selfErrorCount.ok) return selfErrorCount;
  const crossNodeErrorCount = readNumber(rec.value, 'cross_node_error_count', path);
  if (!crossNodeErrorCount.ok) return crossNodeErrorCount;
  const startedAt = readNullableBrand(rec.value, 'started_at', path, parseIsoTimestamp);
  if (!startedAt.ok) return startedAt;
  const finishedAt = readNullableBrand(rec.value, 'finished_at', path, parseIsoTimestamp);
  if (!finishedAt.ok) return finishedAt;

  return ok({
    run_id: runId.value,
    kind: kind.value,
    requested_by_node: requestedByNode.value,
    status: status.value,
    exit_code: exitCode.value,
    duration_ms: durationMs.value,
    diagnostics: diagnostics.value,
    self_error_count: selfErrorCount.value,
    cross_node_error_count: crossNodeErrorCount.value,
    started_at: startedAt.value,
    finished_at: finishedAt.value,
  });
}

function decodeHotspot(raw: unknown, path: string): Result<CodeHotspot, DecodeError> {
  const rec = asRecord(raw, path);
  if (!rec.ok) return rec;
  const relPath = readString(rec.value, 'rel_path', path);
  if (!relPath.ok) return relPath;
  const commits30d = readNumber(rec.value, 'commits_30d', path);
  if (!commits30d.ok) return commits30d;
  const cyclomaticApprox = readNumber(rec.value, 'cyclomatic_approx', path);
  if (!cyclomaticApprox.ok) return cyclomaticApprox;
  return ok({
    rel_path: relPath.value,
    commits_30d: commits30d.value,
    cyclomatic_approx: cyclomaticApprox.value,
  });
}

const ANTI_DEMO_CATEGORIES: readonly AntiDemoCategory[] = [
  'hardcode_branch',
  'demo_placeholder',
  'generality_erosion',
  'invariant_leak',
  'other',
];

export function decodeAntiDemoFinding(
  raw: unknown,
  path: string,
): Result<AntiDemoFinding, DecodeError> {
  const rec = asRecord(raw, path);
  if (!rec.ok) return rec;
  const severity = readEnum(rec.value, 'severity', ['warning', 'error', 'info'] as const, path);
  if (!severity.ok) return severity;
  const category = readEnum(rec.value, 'category', ANTI_DEMO_CATEGORIES, path);
  if (!category.ok) return category;
  const relPath = readString(rec.value, 'rel_path', path);
  if (!relPath.ok) return relPath;
  const line = readNullableNumber(rec.value, 'line', path);
  if (!line.ok) return line;
  const summary = readString(rec.value, 'summary', path);
  if (!summary.ok) return summary;
  const reviewerAgent = readString(rec.value, 'reviewer_agent', path);
  if (!reviewerAgent.ok) return reviewerAgent;

  return ok({
    severity: severity.value,
    category: category.value,
    rel_path: relPath.value,
    line: line.value,
    summary: summary.value,
    reviewer_agent: reviewerAgent.value,
  });
}

function decodeNodeMetricsSnapshot(
  raw: unknown,
  path: string,
): Result<NodeMetricsSnapshot, DecodeError> {
  const rec = asRecord(raw, path);
  if (!rec.ok) return rec;
  const nodeId = readBrand(rec.value, 'node_id', path, parseNodeId);
  if (!nodeId.ok) return nodeId;

  const orgRec = asRecord(rec.value['org_coupling'], `${path}.org_coupling`);
  if (!orgRec.ok) return orgRec;
  const orders7d = readNumber(orgRec.value, 'orders_7d', `${path}.org_coupling`);
  if (!orders7d.ok) return orders7d;
  const redAlerts7d = readNumber(orgRec.value, 'red_alerts_7d', `${path}.org_coupling`);
  if (!redAlerts7d.ok) return redAlerts7d;
  const rejections7d = readNumber(orgRec.value, 'rejections_7d', `${path}.org_coupling`);
  if (!rejections7d.ok) return rejections7d;
  const boundaryBlocks7d = readNumber(orgRec.value, 'boundary_blocks_7d', `${path}.org_coupling`);
  if (!boundaryBlocks7d.ok) return boundaryBlocks7d;
  const expiredWaivers = readNumber(orgRec.value, 'expired_waivers', `${path}.org_coupling`);
  if (!expiredWaivers.ok) return expiredWaivers;

  const codeRec = asRecord(rec.value['code_delta'], `${path}.code_delta`);
  if (!codeRec.ok) return codeRec;
  const maxFnLines = readNumber(codeRec.value, 'max_function_lines_delta', `${path}.code_delta`);
  if (!maxFnLines.ok) return maxFnLines;
  const maxNesting = readNumber(codeRec.value, 'max_nesting_delta', `${path}.code_delta`);
  if (!maxNesting.ok) return maxNesting;
  const shortFnRatio = readNumber(codeRec.value, 'short_function_ratio', `${path}.code_delta`);
  if (!shortFnRatio.ok) return shortFnRatio;
  const todoHackDelta = readNumber(codeRec.value, 'todo_hack_demo_delta', `${path}.code_delta`);
  if (!todoHackDelta.ok) return todoHackDelta;
  const hotspots = readArray(codeRec.value, 'hotspots', `${path}.code_delta`, decodeHotspot);
  if (!hotspots.ok) return hotspots;

  const illegalDeps = readArray(rec.value, 'illegal_dependencies', path, decodeDependencyEdge);
  if (!illegalDeps.ok) return illegalDeps;
  const sandboxViolations = readStringArray(rec.value, 'sandbox_reference_violations', path);
  if (!sandboxViolations.ok) return sandboxViolations;
  const antiDemoFindings = readArray(rec.value, 'anti_demo_findings', path, decodeAntiDemoFinding);
  if (!antiDemoFindings.ok) return antiDemoFindings;

  return ok({
    node_id: nodeId.value,
    org_coupling: {
      orders_7d: orders7d.value,
      red_alerts_7d: redAlerts7d.value,
      rejections_7d: rejections7d.value,
      boundary_blocks_7d: boundaryBlocks7d.value,
      expired_waivers: expiredWaivers.value,
    },
    code_delta: {
      max_function_lines_delta: maxFnLines.value,
      max_nesting_delta: maxNesting.value,
      short_function_ratio: shortFnRatio.value,
      todo_hack_demo_delta: todoHackDelta.value,
      hotspots: hotspots.value,
    },
    illegal_dependencies: illegalDeps.value,
    sandbox_reference_violations: sandboxViolations.value,
    anti_demo_findings: antiDemoFindings.value,
  });
}

export function decodeMetricsBundle(raw: unknown, path: string): Result<MetricsBundle, DecodeError> {
  const rec = asRecord(raw, path);
  if (!rec.ok) return rec;
  const workspaceId = readBrand(rec.value, 'workspace_id', path, parseWorkspaceId);
  if (!workspaceId.ok) return workspaceId;
  const capturedAt = readBrand(rec.value, 'captured_at', path, parseIsoTimestamp);
  if (!capturedAt.ok) return capturedAt;
  const nodes = readArray(rec.value, 'nodes', path, decodeNodeMetricsSnapshot);
  if (!nodes.ok) return nodes;

  return ok({
    workspace_id: workspaceId.value,
    captured_at: capturedAt.value,
    nodes: nodes.value,
  });
}
