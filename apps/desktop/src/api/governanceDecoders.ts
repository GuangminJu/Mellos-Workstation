import {
  createRejectionPayload,
  type BossTrigger,
  type ConflictContext,
  type DirectoryDeleteApproval,
  type DirectoryDeleteApprovalStatus,
  type OrderState,
  type RejectionPayload,
  type SenderIdentity,
  type SystemEventKind,
  type Thought,
  type ThoughtCategory,
  type ThoughtLevel,
  type ThoughtOption,
  type ThoughtStatus,
  type TimelineEntry,
  type TimelineKind,
  type Waiver,
  type WaiverStatus,
  type WorkOrder,
  type WorkOrderGroupSummary,
} from '../domain/governance';
import {
  parseApprovalId,
  parseIsoTimestamp,
  parseNodeId,
  parseOrderGroupId,
  parseThoughtId,
  parseWaiverId,
  parseWorkOrderId,
  parseWorkspaceId,
  type WorkOrderId,
} from '../domain/identifiers';
import { err, ok, type Result } from '../domain/result';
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
  readStringArray,
  type DecodeError,
} from './decodePrimitives';

const BOSS_TRIGGERS: readonly BossTrigger[] = [
  'direct_terminal',
  'brief_card',
  'conflict_ruling',
  'voice_command',
  'triage_approval',
  'right_click_open',
];

const SYSTEM_EVENT_KINDS: readonly SystemEventKind[] = [
  'cold_start_git_diff',
  'boundary_block',
  'build_failure',
  'scope_gate_result',
  'waiver_expired',
  'boss_override_cc',
  'branch_switched',
  'emergency_brake',
  'handoff_initiated',
];

const THOUGHT_LEVELS: readonly ThoughtLevel[] = ['note', 'yellow', 'red'];

const THOUGHT_CATEGORIES: readonly ThoughtCategory[] = [
  'generality_erosion',
  'hardcode_or_demo_risk',
  'boundary_leak',
  'design_tradeoff',
  'ambiguous_requirement',
  'dependency_conflict',
  'progress_note',
];

const THOUGHT_STATUSES: readonly ThoughtStatus[] = ['open', 'watchlist', 'resolved'];

const ORDER_STATES: readonly OrderState[] = [
  'open',
  'accepted',
  'countered',
  'rejected',
  'escalated',
  'superseded_by_boss',
  'completed',
  'withdrawn',
];

const WAIVER_STATUSES: readonly WaiverStatus[] = ['pending_boss', 'approved', 'rejected', 'expired'];

const DELETE_APPROVAL_STATUSES: readonly DirectoryDeleteApprovalStatus[] = [
  'pending_boss',
  'approved',
  'rejected',
];

const TIMELINE_KINDS: readonly TimelineKind[] = [
  'thought_raised',
  'boss_ruling',
  'conflict_ruled',
  'waiver_decided',
  'directory_approval',
  'order_completed',
  'commit_landed',
];

export function decodeSenderIdentity(
  raw: unknown,
  path: string,
): Result<SenderIdentity, DecodeError> {
  const rec = asRecord(raw, path);
  if (!rec.ok) return rec;
  const role = readEnum(rec.value, 'role', ['boss', 'manager', 'peer', 'system'] as const, path);
  if (!role.ok) return role;
  switch (role.value) {
    case 'boss': {
      const trigger = readEnum(rec.value, 'trigger', BOSS_TRIGGERS, path);
      if (!trigger.ok) return trigger;
      const clickedPath = readNullableString(rec.value, 'clicked_path', path);
      if (!clickedPath.ok) return clickedPath;
      return ok({ role: 'boss', trigger: trigger.value, clicked_path: clickedPath.value });
    }
    case 'manager': {
      const nodeId = readBrand(rec.value, 'node_id', path, parseNodeId);
      if (!nodeId.ok) return nodeId;
      return ok({ role: 'manager', node_id: nodeId.value });
    }
    case 'peer': {
      const nodeId = readBrand(rec.value, 'node_id', path, parseNodeId);
      if (!nodeId.ok) return nodeId;
      return ok({ role: 'peer', node_id: nodeId.value });
    }
    case 'system': {
      const eventKind = readEnum(rec.value, 'event_kind', SYSTEM_EVENT_KINDS, path);
      if (!eventKind.ok) return eventKind;
      return ok({ role: 'system', event_kind: eventKind.value });
    }
  }
}

function decodeThoughtOption(raw: unknown, path: string): Result<ThoughtOption, DecodeError> {
  const rec = asRecord(raw, path);
  if (!rec.ok) return rec;
  const id = readString(rec.value, 'id', path);
  if (!id.ok) return id;
  const label = readString(rec.value, 'label', path);
  if (!label.ok) return label;
  const tradeoff = readString(rec.value, 'tradeoff', path);
  if (!tradeoff.ok) return tradeoff;
  return ok({ id: id.value, label: label.value, tradeoff: tradeoff.value });
}

function decodeConflictContext(
  raw: unknown,
  path: string,
): Result<ConflictContext | null, DecodeError> {
  if (raw === null || raw === undefined) {
    return ok(null);
  }
  const rec = asRecord(raw, path);
  if (!rec.ok) return rec;
  const parentNodeId = readBrand(rec.value, 'parent_node_id', path, parseNodeId);
  if (!parentNodeId.ok) return parentNodeId;
  const parentDisplayName = readString(rec.value, 'parent_display_name', path);
  if (!parentDisplayName.ok) return parentDisplayName;
  const workOrderId = readBrand(rec.value, 'work_order_id', path, parseWorkOrderId);
  if (!workOrderId.ok) return workOrderId;
  const workOrderTitle = readString(rec.value, 'work_order_title', path);
  if (!workOrderTitle.ok) return workOrderTitle;
  const parentIntent = readString(rec.value, 'parent_intent', path);
  if (!parentIntent.ok) return parentIntent;
  const parentCriteria = readStringArray(rec.value, 'parent_acceptance_criteria', path);
  if (!parentCriteria.ok) return parentCriteria;
  const childReason = readString(rec.value, 'child_reason', path);
  if (!childReason.ok) return childReason;

  return ok({
    parent_node_id: parentNodeId.value,
    parent_display_name: parentDisplayName.value,
    work_order_id: workOrderId.value,
    work_order_title: workOrderTitle.value,
    parent_intent: parentIntent.value,
    parent_acceptance_criteria: parentCriteria.value,
    child_reason: childReason.value,
  });
}

export function decodeThought(raw: unknown, path: string): Result<Thought, DecodeError> {
  const rec = asRecord(raw, path);
  if (!rec.ok) return rec;
  const id = readBrand(rec.value, 'id', path, parseThoughtId);
  if (!id.ok) return id;
  const workspaceId = readBrand(rec.value, 'workspace_id', path, parseWorkspaceId);
  if (!workspaceId.ok) return workspaceId;
  const branch = readString(rec.value, 'branch', path);
  if (!branch.ok) return branch;
  const nodeId = readBrand(rec.value, 'node_id', path, parseNodeId);
  if (!nodeId.ok) return nodeId;
  const nodeDisplayName = readString(rec.value, 'node_display_name', path);
  if (!nodeDisplayName.ok) return nodeDisplayName;
  const level = readEnum(rec.value, 'level', THOUGHT_LEVELS, path);
  if (!level.ok) return level;
  const category = readEnum(rec.value, 'category', THOUGHT_CATEGORIES, path);
  if (!category.ok) return category;
  const status = readEnum(rec.value, 'status', THOUGHT_STATUSES, path);
  if (!status.ok) return status;
  const summary = readString(rec.value, 'summary', path);
  if (!summary.ok) return summary;
  const evidence = readStringArray(rec.value, 'evidence', path);
  if (!evidence.ok) return evidence;
  const options = readArray(rec.value, 'options', path, decodeThoughtOption);
  if (!options.ok) return options;
  const conflictContext = decodeConflictContext(
    rec.value['conflict_context'],
    `${path}.conflict_context`,
  );
  if (!conflictContext.ok) return conflictContext;
  const bossReply = readNullableString(rec.value, 'boss_reply', path);
  if (!bossReply.ok) return bossReply;
  const resolution = readNullableString(rec.value, 'resolution', path);
  if (!resolution.ok) return resolution;
  const createdAt = readBrand(rec.value, 'created_at', path, parseIsoTimestamp);
  if (!createdAt.ok) return createdAt;
  const updatedAt = readBrand(rec.value, 'updated_at', path, parseIsoTimestamp);
  if (!updatedAt.ok) return updatedAt;

  return ok({
    id: id.value,
    workspace_id: workspaceId.value,
    branch: branch.value,
    node_id: nodeId.value,
    node_display_name: nodeDisplayName.value,
    level: level.value,
    category: category.value,
    status: status.value,
    summary: summary.value,
    evidence: evidence.value,
    options: options.value,
    conflict_context: conflictContext.value,
    boss_reply: bossReply.value,
    resolution: resolution.value,
    created_at: createdAt.value,
    updated_at: updatedAt.value,
  });
}

function decodeRejectionPayload(
  raw: unknown,
  path: string,
): Result<RejectionPayload | null, DecodeError> {
  if (raw === null || raw === undefined) {
    return ok(null);
  }
  const rec = asRecord(raw, path);
  if (!rec.ok) return rec;
  const violatedRule = readString(rec.value, 'violated_rule', path);
  if (!violatedRule.ok) return violatedRule;
  const alternative = readString(rec.value, 'alternative', path);
  if (!alternative.ok) return alternative;
  const tradeoff = readString(rec.value, 'tradeoff', path);
  if (!tradeoff.ok) return tradeoff;
  const validated = createRejectionPayload(violatedRule.value, alternative.value, tradeoff.value);
  if (!validated.ok) {
    return err({ path, expected: validated.error });
  }
  return ok(validated.value);
}

export function decodeWorkOrder(raw: unknown, path: string): Result<WorkOrder, DecodeError> {
  const rec = asRecord(raw, path);
  if (!rec.ok) return rec;
  const id = readBrand(rec.value, 'id', path, parseWorkOrderId);
  if (!id.ok) return id;
  const workspaceId = readBrand(rec.value, 'workspace_id', path, parseWorkspaceId);
  if (!workspaceId.ok) return workspaceId;
  const branch = readString(rec.value, 'branch', path);
  if (!branch.ok) return branch;
  const groupId = readNullableBrand(rec.value, 'group_id', path, parseOrderGroupId);
  if (!groupId.ok) return groupId;
  const fromNode = readBrand(rec.value, 'from_node', path, parseNodeId);
  if (!fromNode.ok) return fromNode;
  const toNode = readBrand(rec.value, 'to_node', path, parseNodeId);
  if (!toNode.ok) return toNode;
  const senderIdentity = decodeSenderIdentity(
    rec.value['sender_identity'],
    `${path}.sender_identity`,
  );
  if (!senderIdentity.ok) return senderIdentity;
  const title = readString(rec.value, 'title', path);
  if (!title.ok) return title;
  const intent = readString(rec.value, 'intent', path);
  if (!intent.ok) return intent;
  const criteria = readStringArray(rec.value, 'acceptance_criteria', path);
  if (!criteria.ok) return criteria;
  const state = readEnum(rec.value, 'state', ORDER_STATES, path);
  if (!state.ok) return state;
  const round = readNumber(rec.value, 'round', path);
  if (!round.ok) return round;
  const maxRounds = readNumber(rec.value, 'max_rounds', path);
  if (!maxRounds.ok) return maxRounds;
  const rejection = decodeRejectionPayload(rec.value['rejection'], `${path}.rejection`);
  if (!rejection.ok) return rejection;
  const completionSummary = readNullableString(rec.value, 'completion_summary', path);
  if (!completionSummary.ok) return completionSummary;
  const verificationNotes = readNullableString(rec.value, 'verification_notes', path);
  if (!verificationNotes.ok) return verificationNotes;
  const createdAt = readBrand(rec.value, 'created_at', path, parseIsoTimestamp);
  if (!createdAt.ok) return createdAt;
  const updatedAt = readBrand(rec.value, 'updated_at', path, parseIsoTimestamp);
  if (!updatedAt.ok) return updatedAt;

  return ok({
    id: id.value,
    workspace_id: workspaceId.value,
    branch: branch.value,
    group_id: groupId.value,
    from_node: fromNode.value,
    to_node: toNode.value,
    sender_identity: senderIdentity.value,
    title: title.value,
    intent: intent.value,
    acceptance_criteria: criteria.value,
    state: state.value,
    round: round.value,
    max_rounds: maxRounds.value,
    rejection: rejection.value,
    completion_summary: completionSummary.value,
    verification_notes: verificationNotes.value,
    created_at: createdAt.value,
    updated_at: updatedAt.value,
  });
}

function decodeOrderIdItem(raw: unknown, path: string): Result<WorkOrderId, DecodeError> {
  if (typeof raw !== 'string') {
    return err({ path, expected: 'WorkOrderId string' });
  }
  const parsed = parseWorkOrderId(raw);
  if (!parsed.ok) {
    return err({ path, expected: 'non-empty WorkOrderId' });
  }
  return ok(parsed.value);
}

export function decodeWorkOrderGroupSummary(
  raw: unknown,
  path: string,
): Result<WorkOrderGroupSummary, DecodeError> {
  const rec = asRecord(raw, path);
  if (!rec.ok) return rec;
  const groupId = readBrand(rec.value, 'group_id', path, parseOrderGroupId);
  if (!groupId.ok) return groupId;
  const total = readNumber(rec.value, 'total', path);
  if (!total.ok) return total;
  const completed = readNumber(rec.value, 'completed', path);
  if (!completed.ok) return completed;
  const blocked = readNumber(rec.value, 'blocked', path);
  if (!blocked.ok) return blocked;
  const orderIds = readArray(rec.value, 'order_ids', path, decodeOrderIdItem);
  if (!orderIds.ok) return orderIds;
  return ok({
    group_id: groupId.value,
    total: total.value,
    completed: completed.value,
    blocked: blocked.value,
    order_ids: orderIds.value,
  });
}

export function decodeWaiver(raw: unknown, path: string): Result<Waiver, DecodeError> {
  const rec = asRecord(raw, path);
  if (!rec.ok) return rec;
  const id = readBrand(rec.value, 'id', path, parseWaiverId);
  if (!id.ok) return id;
  const workspaceId = readBrand(rec.value, 'workspace_id', path, parseWorkspaceId);
  if (!workspaceId.ok) return workspaceId;
  const nodeId = readBrand(rec.value, 'node_id', path, parseNodeId);
  if (!nodeId.ok) return nodeId;
  const rule = readString(rec.value, 'rule', path);
  if (!rule.ok) return rule;
  const reason = readString(rec.value, 'reason', path);
  if (!reason.ok) return reason;
  const scopeFiles = readStringArray(rec.value, 'scope_files', path);
  if (!scopeFiles.ok) return scopeFiles;
  const status = readEnum(rec.value, 'status', WAIVER_STATUSES, path);
  if (!status.ok) return status;
  const expiresAt = readBrand(rec.value, 'expires_at', path, parseIsoTimestamp);
  if (!expiresAt.ok) return expiresAt;
  const approvedByBossAt = readNullableBrand(
    rec.value,
    'approved_by_boss_at',
    path,
    parseIsoTimestamp,
  );
  if (!approvedByBossAt.ok) return approvedByBossAt;
  const createdAt = readBrand(rec.value, 'created_at', path, parseIsoTimestamp);
  if (!createdAt.ok) return createdAt;

  return ok({
    id: id.value,
    workspace_id: workspaceId.value,
    node_id: nodeId.value,
    rule: rule.value,
    reason: reason.value,
    scope_files: scopeFiles.value,
    status: status.value,
    expires_at: expiresAt.value,
    approved_by_boss_at: approvedByBossAt.value,
    created_at: createdAt.value,
  });
}

export function decodeDirectoryDeleteApproval(
  raw: unknown,
  path: string,
): Result<DirectoryDeleteApproval, DecodeError> {
  const rec = asRecord(raw, path);
  if (!rec.ok) return rec;
  const id = readBrand(rec.value, 'id', path, parseApprovalId);
  if (!id.ok) return id;
  const workspaceId = readBrand(rec.value, 'workspace_id', path, parseWorkspaceId);
  if (!workspaceId.ok) return workspaceId;
  const requestedByNode = readBrand(rec.value, 'requested_by_node', path, parseNodeId);
  if (!requestedByNode.ok) return requestedByNode;
  const targetRelPath = readString(rec.value, 'target_rel_path', path);
  if (!targetRelPath.ok) return targetRelPath;
  const targetNodeId = readNullableBrand(rec.value, 'target_node_id', path, parseNodeId);
  if (!targetNodeId.ok) return targetNodeId;
  const isNonEmpty = readBoolean(rec.value, 'is_non_empty', path);
  if (!isNonEmpty.ok) return isNonEmpty;
  const isManaged = readBoolean(rec.value, 'is_managed', path);
  if (!isManaged.ok) return isManaged;
  const fileCount = readNumber(rec.value, 'file_count', path);
  if (!fileCount.ok) return fileCount;
  const reason = readString(rec.value, 'reason', path);
  if (!reason.ok) return reason;
  const status = readEnum(rec.value, 'status', DELETE_APPROVAL_STATUSES, path);
  if (!status.ok) return status;
  const decidedAt = readNullableBrand(rec.value, 'decided_at', path, parseIsoTimestamp);
  if (!decidedAt.ok) return decidedAt;
  const createdAt = readBrand(rec.value, 'created_at', path, parseIsoTimestamp);
  if (!createdAt.ok) return createdAt;

  return ok({
    id: id.value,
    workspace_id: workspaceId.value,
    requested_by_node: requestedByNode.value,
    target_rel_path: targetRelPath.value,
    target_node_id: targetNodeId.value,
    is_non_empty: isNonEmpty.value,
    is_managed: isManaged.value,
    file_count: fileCount.value,
    reason: reason.value,
    status: status.value,
    decided_at: decidedAt.value,
    created_at: createdAt.value,
  });
}

export function decodeTimelineEntry(raw: unknown, path: string): Result<TimelineEntry, DecodeError> {
  const rec = asRecord(raw, path);
  if (!rec.ok) return rec;
  const id = readString(rec.value, 'id', path);
  if (!id.ok) return id;
  const workspaceId = readBrand(rec.value, 'workspace_id', path, parseWorkspaceId);
  if (!workspaceId.ok) return workspaceId;
  const branch = readString(rec.value, 'branch', path);
  if (!branch.ok) return branch;
  const nodeId = readBrand(rec.value, 'node_id', path, parseNodeId);
  if (!nodeId.ok) return nodeId;
  const kind = readEnum(rec.value, 'kind', TIMELINE_KINDS, path);
  if (!kind.ok) return kind;
  const summary = readString(rec.value, 'summary', path);
  if (!summary.ok) return summary;
  const thoughtId = readNullableBrand(rec.value, 'thought_id', path, parseThoughtId);
  if (!thoughtId.ok) return thoughtId;
  const workOrderId = readNullableBrand(rec.value, 'work_order_id', path, parseWorkOrderId);
  if (!workOrderId.ok) return workOrderId;
  const groupId = readNullableBrand(rec.value, 'group_id', path, parseOrderGroupId);
  if (!groupId.ok) return groupId;
  const waiverId = readNullableBrand(rec.value, 'waiver_id', path, parseWaiverId);
  if (!waiverId.ok) return waiverId;
  const commitHash = readNullableString(rec.value, 'commit_hash', path);
  if (!commitHash.ok) return commitHash;
  const actor = decodeSenderIdentity(rec.value['actor'], `${path}.actor`);
  if (!actor.ok) return actor;
  const createdAt = readBrand(rec.value, 'created_at', path, parseIsoTimestamp);
  if (!createdAt.ok) return createdAt;

  return ok({
    id: id.value,
    workspace_id: workspaceId.value,
    branch: branch.value,
    node_id: nodeId.value,
    kind: kind.value,
    summary: summary.value,
    thought_id: thoughtId.value,
    work_order_id: workOrderId.value,
    group_id: groupId.value,
    waiver_id: waiverId.value,
    commit_hash: commitHash.value,
    actor: actor.value,
    created_at: createdAt.value,
  });
}
