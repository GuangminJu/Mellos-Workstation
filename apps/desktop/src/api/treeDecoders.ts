import {
  parseIsoTimestamp,
  parseMessageId,
  parseNodeId,
  parsePtyId,
  parseWorkspaceId,
  type NodeId,
} from '../domain/identifiers';
import { MESSAGE_DIRECTIONS, type UnitMessage } from '../domain/message';
import { err, ok, type Result } from '../domain/result';
import {
  RUNTIME_STATES,
  UNIT_ROLES,
  type TreeSnapshot,
  type UnitCharter,
  type UnitNode,
  type UnitRole,
  type UnitRuntimePatch,
  type UnitTree,
  type UnmanagedDir,
} from '../domain/tree';
import type { WorkspaceSummary } from '../domain/workspace';
import {
  asRecord,
  readArray,
  readBoolean,
  readBrand,
  readEnum,
  readNullableBrand,
  readNullableString,
  readNumber,
  readString,
  type DecodeError,
  type JsonRecord,
} from './decodePrimitives';

export function decodeNodeId(raw: unknown, path: string): Result<NodeId, DecodeError> {
  const parsed = typeof raw === 'string' ? parseNodeId(raw) : null;
  return parsed?.ok ? ok(parsed.value) : err({ path, expected: 'non-empty NodeId' });
}

export function decodeWorkspaceSummary(
  raw: unknown,
  path: string,
): Result<WorkspaceSummary, DecodeError> {
  const rec = asRecord(raw, path);
  if (!rec.ok) return rec;
  const id = readBrand(rec.value, 'id', path, parseWorkspaceId);
  if (!id.ok) return id;
  const name = readString(rec.value, 'name', path);
  if (!name.ok) return name;
  const repoRoot = readString(rec.value, 'repo_root', path);
  if (!repoRoot.ok) return repoRoot;
  const emergencyBrakeActive = readBoolean(rec.value, 'emergency_brake_active', path);
  if (!emergencyBrakeActive.ok) return emergencyBrakeActive;
  const emergencyBrakeReason = readNullableString(rec.value, 'emergency_brake_reason', path);
  if (!emergencyBrakeReason.ok) return emergencyBrakeReason;

  return ok({
    id: id.value,
    name: name.value,
    repo_root: repoRoot.value,
    emergency_brake_active: emergencyBrakeActive.value,
    emergency_brake_reason: emergencyBrakeReason.value,
  });
}

const RUNTIME_FIELDS = [
  'agent',
  'model',
  'runtime_state',
  'status_summary',
  'status_at',
  'active_pty_id',
  'awaiting_boss_key',
  'queued_terminal_messages',
  'session_id',
] as const satisfies readonly (keyof UnitRuntimePatch)[];

/** Reads the runtime fields `rec` carries and leaves out the ones it does not. */
export function decodeUnitRuntimePatch(
  rec: JsonRecord,
  path: string,
): Result<UnitRuntimePatch, DecodeError> {
  const patch: { -readonly [K in keyof UnitRuntimePatch]: UnitRuntimePatch[K] } = {};
  if ('agent' in rec) {
    const agent = readNullableString(rec, 'agent', path);
    if (!agent.ok) return agent;
    patch.agent = agent.value;
  }
  if ('model' in rec) {
    const model = readNullableString(rec, 'model', path);
    if (!model.ok) return model;
    patch.model = model.value;
  }
  if ('runtime_state' in rec) {
    const runtimeState = readEnum(rec, 'runtime_state', RUNTIME_STATES, path);
    if (!runtimeState.ok) return runtimeState;
    patch.runtime_state = runtimeState.value;
  }
  if ('status_summary' in rec) {
    const statusSummary = readNullableString(rec, 'status_summary', path);
    if (!statusSummary.ok) return statusSummary;
    patch.status_summary = statusSummary.value;
  }
  if ('status_at' in rec) {
    const statusAt = readNullableBrand(rec, 'status_at', path, parseIsoTimestamp);
    if (!statusAt.ok) return statusAt;
    patch.status_at = statusAt.value;
  }
  if ('active_pty_id' in rec) {
    const activePtyId = readNullableBrand(rec, 'active_pty_id', path, parsePtyId);
    if (!activePtyId.ok) return activePtyId;
    patch.active_pty_id = activePtyId.value;
  }
  if ('awaiting_boss_key' in rec) {
    const awaitingBossKey = readBoolean(rec, 'awaiting_boss_key', path);
    if (!awaitingBossKey.ok) return awaitingBossKey;
    patch.awaiting_boss_key = awaitingBossKey.value;
  }
  if ('queued_terminal_messages' in rec) {
    const queued = readNumber(rec, 'queued_terminal_messages', path);
    if (!queued.ok) return queued;
    patch.queued_terminal_messages = queued.value;
  }
  if ('session_id' in rec) {
    const sessionId = readNullableString(rec, 'session_id', path);
    if (!sessionId.ok) return sessionId;
    patch.session_id = sessionId.value;
  }
  return ok(patch);
}

function hasEveryRuntimeField(patch: UnitRuntimePatch): patch is Required<UnitRuntimePatch> {
  return RUNTIME_FIELDS.every((field) => field in patch);
}

export function decodeUnitNode(raw: unknown, path: string): Result<UnitNode, DecodeError> {
  const rec = asRecord(raw, path);
  if (!rec.ok) return rec;
  const id = readBrand(rec.value, 'id', path, parseNodeId);
  if (!id.ok) return id;
  const parentId = readNullableBrand(rec.value, 'parent_id', path, parseNodeId);
  if (!parentId.ok) return parentId;
  const children = readArray(rec.value, 'children', path, decodeNodeId);
  if (!children.ok) return children;
  const relDir = readString(rec.value, 'rel_dir', path);
  if (!relDir.ok) return relDir;
  const displayName = readString(rec.value, 'display_name', path);
  if (!displayName.ok) return displayName;
  let role: UnitRole = 'standard';
  if ('role' in rec.value && rec.value['role'] !== undefined) {
    const decodedRole = readEnum(rec.value, 'role', UNIT_ROLES, path);
    if (!decodedRole.ok) return decodedRole;
    role = decodedRole.value;
  }
  const listedInCodexApp = readBoolean(rec.value, 'listed_in_codex_app', path);
  if (!listedInCodexApp.ok) return listedInCodexApp;
  const runtime = decodeUnitRuntimePatch(rec.value, path);
  if (!runtime.ok) return runtime;
  if (!hasEveryRuntimeField(runtime.value)) {
    return err({ path, expected: RUNTIME_FIELDS.join(', ') });
  }

  return ok({
    id: id.value,
    parent_id: parentId.value,
    children: children.value,
    rel_dir: relDir.value,
    display_name: displayName.value,
    role,
    listed_in_codex_app: listedInCodexApp.value,
    ...runtime.value,
  });
}

function decodeUnmanagedDir(raw: unknown, path: string): Result<UnmanagedDir, DecodeError> {
  const rec = asRecord(raw, path);
  if (!rec.ok) return rec;
  const relDir = readString(rec.value, 'rel_dir', path);
  if (!relDir.ok) return relDir;
  const ownerNodeId = readBrand(rec.value, 'owner_node_id', path, parseNodeId);
  if (!ownerNodeId.ok) return ownerNodeId;
  return ok({ rel_dir: relDir.value, owner_node_id: ownerNodeId.value });
}

export function decodeUnitTree(rec: JsonRecord, path: string): Result<UnitTree, DecodeError> {
  const nodes = readArray(rec, 'nodes', path, decodeUnitNode);
  if (!nodes.ok) return nodes;
  const unmanagedDirs = readArray(rec, 'unmanaged_dirs', path, decodeUnmanagedDir);
  if (!unmanagedDirs.ok) return unmanagedDirs;
  const topologyError = readNullableString(rec, 'topology_error', path);
  if (!topologyError.ok) return topologyError;
  return ok({
    nodes: nodes.value,
    unmanaged_dirs: unmanagedDirs.value,
    topology_error: topologyError.value,
  });
}

export function decodeTreeSnapshot(raw: unknown, path: string): Result<TreeSnapshot, DecodeError> {
  const rec = asRecord(raw, path);
  if (!rec.ok) return rec;
  const workspace = decodeWorkspaceSummary(rec.value['workspace'], `${path}.workspace`);
  if (!workspace.ok) return workspace;
  const tree = decodeUnitTree(rec.value, path);
  if (!tree.ok) return tree;
  return ok({ workspace: workspace.value, ...tree.value });
}

export function decodeUnitMessage(raw: unknown, path: string): Result<UnitMessage, DecodeError> {
  const rec = asRecord(raw, path);
  if (!rec.ok) return rec;
  const id = readBrand(rec.value, 'id', path, parseMessageId);
  if (!id.ok) return id;
  const fromNode = readBrand(rec.value, 'from_node', path, parseNodeId);
  if (!fromNode.ok) return fromNode;
  const toNode = readBrand(rec.value, 'to_node', path, parseNodeId);
  if (!toNode.ok) return toNode;
  const direction = readEnum(rec.value, 'direction', MESSAGE_DIRECTIONS, path);
  if (!direction.ok) return direction;
  const body = readString(rec.value, 'body', path);
  if (!body.ok) return body;
  const createdAt = readBrand(rec.value, 'created_at', path, parseIsoTimestamp);
  if (!createdAt.ok) return createdAt;
  return ok({
    id: id.value,
    from_node: fromNode.value,
    to_node: toNode.value,
    direction: direction.value,
    body: body.value,
    created_at: createdAt.value,
  });
}

export function decodeUnitCharter(raw: unknown, path: string): Result<UnitCharter, DecodeError> {
  const rec = asRecord(raw, path);
  if (!rec.ok) return rec;
  const nodeId = readBrand(rec.value, 'node_id', path, parseNodeId);
  if (!nodeId.ok) return nodeId;
  const charterMd = readNullableString(rec.value, 'charter_md', path);
  if (!charterMd.ok) return charterMd;
  const instructionsMd = readNullableString(rec.value, 'instructions_md', path);
  if (!instructionsMd.ok) return instructionsMd;
  return ok({ node_id: nodeId.value, charter_md: charterMd.value, instructions_md: instructionsMd.value });
}
