import type {
  AffectedAncestorPulse,
  PtyServerControlFrame,
  ServerEvent,
  ServerEventEnvelope,
} from '../domain/events';
import {
  parseBuildRunId,
  parseIsoTimestamp,
  parseNodeId,
  parsePtyId,
  parseWorkspaceId,
  type NodeId,
} from '../domain/identifiers';
import { err, ok, type Result } from '../domain/result';
import type { BuildRunStatus } from '../domain/telemetry';
import type { NodeRuntimeState, PulseColor } from '../domain/topology';
import {
  asRecord,
  readArray,
  readBoolean,
  readBrand,
  readEnum,
  readNullableBrand,
  readNullableNumber,
  readNullableString,
  readNumber,
  readOptionalBoolean,
  readOptionalNumber,
  readString,
  type DecodeError,
} from './decodePrimitives';
import { decodeThought, decodeTimelineEntry, decodeWorkOrder } from './governanceDecoders';
import { decodeAttributedDiagnostic } from './telemetryDecoders';
import {
  decodeDependencyEdge,
  decodeNodeGateState,
  decodeTreeNode,
  decodeUnmanagedDir,
} from './workspaceDecoders';

const PULSE_COLORS: readonly PulseColor[] = ['green', 'yellow', 'red'];
const RUNTIME_STATES: readonly NodeRuntimeState[] = [
  'Dormant',
  'Working',
  'NeedsApproval',
  'PausedForBoss',
  'Crashed',
];
const BUILD_STATUSES: readonly BuildRunStatus[] = [
  'queued',
  'running',
  'passed',
  'failed',
  'cancelled',
];

function decodeNodeIdItem(raw: unknown, path: string): Result<NodeId, DecodeError> {
  if (typeof raw !== 'string') {
    return err({ path, expected: 'NodeId string' });
  }
  const parsed = parseNodeId(raw);
  if (!parsed.ok) {
    return err({ path, expected: 'non-empty NodeId' });
  }
  return ok(parsed.value);
}

function decodeAffectedAncestor(
  raw: unknown,
  path: string,
): Result<AffectedAncestorPulse, DecodeError> {
  const rec = asRecord(raw, path);
  if (!rec.ok) return rec;
  const nodeId = readBrand(rec.value, 'node_id', path, parseNodeId);
  if (!nodeId.ok) return nodeId;
  const effectivePulse = readEnum(rec.value, 'effective_pulse', PULSE_COLORS, path);
  if (!effectivePulse.ok) return effectivePulse;
  const bubbledRedCount = readNumber(rec.value, 'bubbled_red_count', path);
  if (!bubbledRedCount.ok) return bubbledRedCount;
  const bubbledYellowCount = readNumber(rec.value, 'bubbled_yellow_count', path);
  if (!bubbledYellowCount.ok) return bubbledYellowCount;
  return ok({
    node_id: nodeId.value,
    effective_pulse: effectivePulse.value,
    bubbled_red_count: bubbledRedCount.value,
    bubbled_yellow_count: bubbledYellowCount.value,
  });
}

function decodeServerEvent(raw: unknown, path: string): Result<ServerEvent, DecodeError> {
  const rec = asRecord(raw, path);
  if (!rec.ok) return rec;
  const type = readEnum(
    rec.value,
    'type',
    [
      'TreeUpdated',
      'PulseChanged',
      'ThoughtAdded',
      'ThoughtUpdated',
      'NodeRuntimeChanged',
      'ApprovalRequested',
      'BuildOutput',
      'VoiceAnnounce',
      'EmergencyBrakeChanged',
      'BranchSwitched',
      'WorkOrderChanged',
      'TimelineAppended',
    ] as const,
    path,
  );
  if (!type.ok) return type;

  switch (type.value) {
    case 'TreeUpdated': {
      const rootNodeId = readBrand(rec.value, 'root_node_id', path, parseNodeId);
      if (!rootNodeId.ok) return rootNodeId;
      const nodes = readArray(rec.value, 'nodes', path, decodeTreeNode);
      if (!nodes.ok) return nodes;
      const unmanagedDirs = readArray(rec.value, 'unmanaged_dirs', path, decodeUnmanagedDir);
      if (!unmanagedDirs.ok) return unmanagedDirs;
      const dependencyEdges = readArray(
        rec.value,
        'dependency_edges',
        path,
        decodeDependencyEdge,
      );
      if (!dependencyEdges.ok) return dependencyEdges;
      const topologyError = readNullableString(rec.value, 'topology_error', path);
      if (!topologyError.ok) return topologyError;
      const diskConfigPending = readNullableString(rec.value, 'disk_config_pending', path);
      if (!diskConfigPending.ok) return diskConfigPending;
      return ok({
        type: 'TreeUpdated',
        root_node_id: rootNodeId.value,
        nodes: nodes.value,
        unmanaged_dirs: unmanagedDirs.value,
        dependency_edges: dependencyEdges.value,
        topology_error: topologyError.value,
        disk_config_pending: diskConfigPending.value,
      });
    }
    case 'PulseChanged': {
      const nodeId = readBrand(rec.value, 'node_id', path, parseNodeId);
      if (!nodeId.ok) return nodeId;
      const ownPulse = readEnum(rec.value, 'own_pulse', PULSE_COLORS, path);
      if (!ownPulse.ok) return ownPulse;
      const effectivePulse = readEnum(rec.value, 'effective_pulse', PULSE_COLORS, path);
      if (!effectivePulse.ok) return effectivePulse;
      const affectedAncestors = readArray(
        rec.value,
        'affected_ancestors',
        path,
        decodeAffectedAncestor,
      );
      if (!affectedAncestors.ok) return affectedAncestors;
      return ok({
        type: 'PulseChanged',
        node_id: nodeId.value,
        own_pulse: ownPulse.value,
        effective_pulse: effectivePulse.value,
        affected_ancestors: affectedAncestors.value,
      });
    }
    case 'ThoughtAdded': {
      const thought = decodeThought(rec.value['thought'], `${path}.thought`);
      if (!thought.ok) return thought;
      return ok({ type: 'ThoughtAdded', thought: thought.value });
    }
    case 'ThoughtUpdated': {
      const thought = decodeThought(rec.value['thought'], `${path}.thought`);
      if (!thought.ok) return thought;
      return ok({ type: 'ThoughtUpdated', thought: thought.value });
    }
    case 'NodeRuntimeChanged': {
      const nodeId = readBrand(rec.value, 'node_id', path, parseNodeId);
      if (!nodeId.ok) return nodeId;
      const branch = readString(rec.value, 'branch', path);
      if (!branch.ok) return branch;
      const runtimeState = readEnum(rec.value, 'runtime_state', RUNTIME_STATES, path);
      if (!runtimeState.ok) return runtimeState;
      const gateState = decodeNodeGateState(rec.value['gate_state'], `${path}.gate_state`);
      if (!gateState.ok) return gateState;
      const agent = readNullableString(rec.value, 'agent', path);
      if (!agent.ok) return agent;
      const activePtyId = readNullableBrand(rec.value, 'active_pty_id', path, parsePtyId);
      if (!activePtyId.ok) return activePtyId;
      const awaitingBossKey = readOptionalBoolean(rec.value, 'awaiting_boss_key', path, false);
      if (!awaitingBossKey.ok) return awaitingBossKey;
      const queuedTerminalMessages = readOptionalNumber(
        rec.value,
        'queued_terminal_messages',
        path,
        0,
      );
      if (!queuedTerminalMessages.ok) return queuedTerminalMessages;
      const sessionId = readNullableString(rec.value, 'session_id', path);
      if (!sessionId.ok) return sessionId;
      const failoverRecommended = readBoolean(rec.value, 'failover_recommended', path);
      if (!failoverRecommended.ok) return failoverRecommended;
      const errorReason = readNullableString(rec.value, 'error_reason', path);
      if (!errorReason.ok) return errorReason;
      return ok({
        type: 'NodeRuntimeChanged',
        node_id: nodeId.value,
        branch: branch.value,
        runtime_state: runtimeState.value,
        gate_state: gateState.value,
        agent: agent.value,
        active_pty_id: activePtyId.value,
        awaiting_boss_key: awaitingBossKey.value,
        queued_terminal_messages: queuedTerminalMessages.value,
        session_id: sessionId.value,
        failover_recommended: failoverRecommended.value,
        error_reason: errorReason.value,
      });
    }
    case 'ApprovalRequested': {
      const kind = readEnum(rec.value, 'kind', ['directory_delete', 'waiver'] as const, path);
      if (!kind.ok) return kind;
      const approvalId = readString(rec.value, 'approval_id', path);
      if (!approvalId.ok) return approvalId;
      const nodeId = readBrand(rec.value, 'node_id', path, parseNodeId);
      if (!nodeId.ok) return nodeId;
      const summary = readString(rec.value, 'summary', path);
      if (!summary.ok) return summary;
      const pendingCount = readNumber(rec.value, 'pending_boss_decisions', path);
      if (!pendingCount.ok) return pendingCount;
      return ok({
        type: 'ApprovalRequested',
        kind: kind.value,
        approval_id: approvalId.value,
        node_id: nodeId.value,
        summary: summary.value,
        pending_boss_decisions: pendingCount.value,
      });
    }
    case 'BuildOutput': {
      const runId = readBrand(rec.value, 'run_id', path, parseBuildRunId);
      if (!runId.ok) return runId;
      const status = readEnum(rec.value, 'status', BUILD_STATUSES, path);
      if (!status.ok) return status;
      const chunk = readNullableString(rec.value, 'chunk', path);
      if (!chunk.ok) return chunk;
      const diagnostics = readArray(rec.value, 'diagnostics', path, decodeAttributedDiagnostic);
      if (!diagnostics.ok) return diagnostics;
      return ok({
        type: 'BuildOutput',
        run_id: runId.value,
        status: status.value,
        chunk: chunk.value,
        diagnostics: diagnostics.value,
      });
    }
    case 'VoiceAnnounce': {
      const utteranceId = readString(rec.value, 'utterance_id', path);
      if (!utteranceId.ok) return utteranceId;
      const nodeId = readBrand(rec.value, 'node_id', path, parseNodeId);
      if (!nodeId.ok) return nodeId;
      const nodeDisplayName = readString(rec.value, 'node_display_name', path);
      if (!nodeDisplayName.ok) return nodeDisplayName;
      const priority = readEnum(
        rec.value,
        'priority',
        ['red', 'approval', 'watched_yellow'] as const,
        path,
      );
      if (!priority.ok) return priority;
      const spokenText = readString(rec.value, 'spoken_text', path);
      if (!spokenText.ok) return spokenText;
      const provider = readEnum(rec.value, 'provider', ['winrt', 'http'] as const, path);
      if (!provider.ok) return provider;
      const state = readEnum(
        rec.value,
        'state',
        ['queued', 'speaking', 'completed', 'skipped'] as const,
        path,
      );
      if (!state.ok) return state;
      return ok({
        type: 'VoiceAnnounce',
        utterance_id: utteranceId.value,
        node_id: nodeId.value,
        node_display_name: nodeDisplayName.value,
        priority: priority.value,
        spoken_text: spokenText.value,
        provider: provider.value,
        state: state.value,
      });
    }
    case 'EmergencyBrakeChanged': {
      const active = readBoolean(rec.value, 'active', path);
      if (!active.ok) return active;
      const reason = readNullableString(rec.value, 'reason', path);
      if (!reason.ok) return reason;
      const scope = readEnum(rec.value, 'scope', ['workspace', 'global'] as const, path);
      if (!scope.ok) return scope;
      return ok({
        type: 'EmergencyBrakeChanged',
        active: active.value,
        reason: reason.value,
        scope: scope.value,
      });
    }
    case 'BranchSwitched': {
      const previousBranch = readString(rec.value, 'previous_branch', path);
      if (!previousBranch.ok) return previousBranch;
      const currentBranch = readString(rec.value, 'current_branch', path);
      if (!currentBranch.ok) return currentBranch;
      const suspendedNodes = readArray(rec.value, 'suspended_nodes', path, decodeNodeIdItem);
      if (!suspendedNodes.ok) return suspendedNodes;
      return ok({
        type: 'BranchSwitched',
        previous_branch: previousBranch.value,
        current_branch: currentBranch.value,
        suspended_nodes: suspendedNodes.value,
      });
    }
    case 'WorkOrderChanged': {
      const order = decodeWorkOrder(rec.value['order'], `${path}.order`);
      if (!order.ok) return order;
      return ok({ type: 'WorkOrderChanged', order: order.value });
    }
    case 'TimelineAppended': {
      const entry = decodeTimelineEntry(rec.value['entry'], `${path}.entry`);
      if (!entry.ok) return entry;
      return ok({ type: 'TimelineAppended', entry: entry.value });
    }
  }
}

export function decodeServerEventEnvelope(
  raw: unknown,
): Result<ServerEventEnvelope | { readonly kind: 'pong'; readonly ts: number }, DecodeError> {
  const rec = asRecord(raw, 'ws');
  if (!rec.ok) return rec;

  if (rec.value['type'] === 'Pong') {
    const ts = readNumber(rec.value, 'ts', 'ws');
    if (!ts.ok) return ts;
    return ok({ kind: 'pong', ts: ts.value });
  }

  const seq = readNumber(rec.value, 'seq', 'ws');
  if (!seq.ok) return seq;
  const timestamp = readBrand(rec.value, 'timestamp', 'ws', parseIsoTimestamp);
  if (!timestamp.ok) return timestamp;
  const workspaceId = readBrand(rec.value, 'workspace_id', 'ws', parseWorkspaceId);
  if (!workspaceId.ok) return workspaceId;
  const event = decodeServerEvent(rec.value['event'], 'ws.event');
  if (!event.ok) return event;

  return ok({
    seq: seq.value,
    timestamp: timestamp.value,
    workspace_id: workspaceId.value,
    event: event.value,
  });
}

export function decodePtyServerControlFrame(
  raw: unknown,
): Result<PtyServerControlFrame, DecodeError> {
  const rec = asRecord(raw, 'pty');
  if (!rec.ok) return rec;
  const type = readEnum(
    rec.value,
    'type',
    ['ReplayBegin', 'ReplayEnd', 'PtyExited', 'PtyError', 'Pong'] as const,
    'pty',
  );
  if (!type.ok) return type;
  switch (type.value) {
    case 'ReplayBegin': {
      const bytes = readNumber(rec.value, 'bytes', 'pty');
      if (!bytes.ok) return bytes;
      const truncated = readBoolean(rec.value, 'truncated', 'pty');
      if (!truncated.ok) return truncated;
      return ok({ type: 'ReplayBegin', bytes: bytes.value, truncated: truncated.value });
    }
    case 'ReplayEnd': {
      const cols = readNumber(rec.value, 'cols', 'pty');
      if (!cols.ok) return cols;
      const rows = readNumber(rec.value, 'rows', 'pty');
      if (!rows.ok) return rows;
      const live = readBoolean(rec.value, 'live', 'pty');
      if (!live.ok) return live;
      return ok({ type: 'ReplayEnd', cols: cols.value, rows: rows.value, live: live.value });
    }
    case 'PtyExited': {
      const exitCode = readNullableNumber(rec.value, 'exit_code', 'pty');
      if (!exitCode.ok) return exitCode;
      const reason = readString(rec.value, 'reason', 'pty');
      if (!reason.ok) return reason;
      return ok({ type: 'PtyExited', exit_code: exitCode.value, reason: reason.value });
    }
    case 'PtyError': {
      const code = readString(rec.value, 'code', 'pty');
      if (!code.ok) return code;
      const message = readString(rec.value, 'message', 'pty');
      if (!message.ok) return message;
      return ok({ type: 'PtyError', code: code.value, message: message.value });
    }
    case 'Pong': {
      const ts = readNumber(rec.value, 'ts', 'pty');
      if (!ts.ok) return ts;
      return ok({ type: 'Pong', ts: ts.value });
    }
  }
}
