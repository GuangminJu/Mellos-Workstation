import type {
  DirectoryDeleteApproval,
  Thought,
  Waiver,
  WorkOrder,
  WorkOrderGroupSummary,
} from '../domain/governance';
import {
  parseNodeId,
  type ApprovalId,
  type AttachmentId,
  type NodeId,
  type OrderGroupId,
  type ThoughtId,
  type WaiverId,
  type WorkOrderId,
  type WorkspaceId,
} from '../domain/identifiers';
import { err, ok, type Result } from '../domain/result';
import {
  asRecord,
  readArray,
  readBoolean,
  readString,
  type DecodeError,
} from './decodePrimitives';
import {
  decodeDirectoryDeleteApproval,
  decodeThought,
  decodeWaiver,
  decodeWorkOrder,
  decodeWorkOrderGroupSummary,
} from './governanceDecoders';
import type { ApiError, HttpTransport } from './httpTransport';
import { encodeNodeSegment, encodeWorkspaceSegment } from './nodePathEncoding';

export interface RuleConflictRequest {
  readonly ruling: string;
  readonly action: 'override_parent' | 'uphold_parent' | 're_scope' | 'grant_waiver';
  readonly work_order_id: WorkOrderId | null;
  readonly attachment_ids: readonly AttachmentId[];
  readonly waiver_spec: {
    readonly rule: string;
    readonly reason?: string | null;
    readonly expires_at: string;
    readonly scope_files: readonly string[];
  } | null;
}

export interface RuleConflictResponse {
  readonly thought: Thought;
  readonly updated_order: WorkOrder | null;
  readonly created_waiver: Waiver | null;
  readonly notified_nodes: readonly NodeId[];
  readonly timeline_entry_id: string;
}

export interface WorkOrdersResponse {
  readonly orders: readonly WorkOrder[];
  readonly groups: readonly WorkOrderGroupSummary[];
}

export interface GovernanceEndpoints {
  listThoughts(
    workspaceId: WorkspaceId,
    query?: { readonly node_id?: NodeId; readonly limit?: number },
  ): Promise<Result<readonly Thought[], ApiError>>;
  replyThought(
    workspaceId: WorkspaceId,
    thoughtId: ThoughtId,
    request: {
      readonly message: string;
      readonly lift_soft_pause: boolean;
      readonly attachment_ids: readonly AttachmentId[];
      readonly cc_parent: boolean;
    },
  ): Promise<Result<{ readonly thought: Thought; readonly cc_notified_nodes: readonly NodeId[] }, ApiError>>;
  resolveThought(
    workspaceId: WorkspaceId,
    thoughtId: ThoughtId,
    request: { readonly status: 'resolved' | 'watchlist'; readonly resolution: string },
  ): Promise<Result<Thought, ApiError>>;
  ruleConflict(
    workspaceId: WorkspaceId,
    thoughtId: ThoughtId,
    request: RuleConflictRequest,
  ): Promise<Result<RuleConflictResponse, ApiError>>;
  listOrders(
    workspaceId: WorkspaceId,
    query?: { readonly node_id?: NodeId; readonly group_id?: OrderGroupId },
  ): Promise<Result<WorkOrdersResponse, ApiError>>;
  listWaivers(workspaceId: WorkspaceId): Promise<Result<readonly Waiver[], ApiError>>;
  approveWaiver(
    workspaceId: WorkspaceId,
    waiverId: WaiverId,
    request: { readonly expires_at: string; readonly note: string },
  ): Promise<Result<Waiver, ApiError>>;
  rejectWaiver(
    workspaceId: WorkspaceId,
    waiverId: WaiverId,
    request: { readonly reason: string },
  ): Promise<Result<Waiver, ApiError>>;
  listDirectoryDeleteApprovals(
    workspaceId: WorkspaceId,
  ): Promise<Result<readonly DirectoryDeleteApproval[], ApiError>>;
  requestDeleteDirectory(
    workspaceId: WorkspaceId,
    nodeId: NodeId,
    request: {
      readonly target_rel_path: string;
      readonly reason: string;
      readonly allow_immediate_empty?: boolean;
    },
  ): Promise<
    Result<
      { readonly executed_immediately: boolean; readonly approval: DirectoryDeleteApproval | null },
      ApiError
    >
  >;
  approveDirectoryDelete(
    workspaceId: WorkspaceId,
    approvalId: ApprovalId,
    note: string,
  ): Promise<Result<DirectoryDeleteApproval, ApiError>>;
  rejectDirectoryDelete(
    workspaceId: WorkspaceId,
    approvalId: ApprovalId,
    reason: string,
  ): Promise<Result<DirectoryDeleteApproval, ApiError>>;
}

function decodeNodeIdItem(raw: unknown, path: string): Result<NodeId, DecodeError> {
  if (typeof raw !== 'string') {
    return err({ path, expected: 'NodeId' });
  }
  const parsed = parseNodeId(raw);
  if (!parsed.ok) {
    return err({ path, expected: 'non-empty NodeId' });
  }
  return ok(parsed.value);
}

export function createGovernanceEndpoints(transport: HttpTransport): GovernanceEndpoints {
  return {
    listThoughts(workspaceId, query) {
      const params = new URLSearchParams();
      if (query?.node_id) params.set('node_id', query.node_id);
      if (query?.limit) params.set('limit', String(query.limit));
      const suffix = params.toString() ? `?${params.toString()}` : '';
      return transport.requestJson(
        'GET',
        `/api/v1/workspaces/${encodeWorkspaceSegment(workspaceId)}/thoughts${suffix}`,
        undefined,
        (raw) => {
          const rec = asRecord(raw, 'thoughts');
          if (!rec.ok) return rec;
          return readArray(rec.value, 'thoughts', 'thoughts', decodeThought);
        },
      );
    },

    replyThought(workspaceId, thoughtId, request) {
      return transport.requestJson(
        'POST',
        `/api/v1/workspaces/${encodeWorkspaceSegment(workspaceId)}/thoughts/${encodeURIComponent(thoughtId)}/reply`,
        request,
        (raw) => {
          const rec = asRecord(raw, 'reply_thought');
          if (!rec.ok) return rec;
          const thought = decodeThought(rec.value['thought'], 'reply_thought.thought');
          if (!thought.ok) return thought;
          const cc = readArray(rec.value, 'cc_notified_nodes', 'reply_thought', decodeNodeIdItem);
          if (!cc.ok) return cc;
          return ok({ thought: thought.value, cc_notified_nodes: cc.value });
        },
      );
    },

    resolveThought(workspaceId, thoughtId, request) {
      return transport.requestJson(
        'POST',
        `/api/v1/workspaces/${encodeWorkspaceSegment(workspaceId)}/thoughts/${encodeURIComponent(thoughtId)}/resolve`,
        request,
        (raw) => {
          const rec = asRecord(raw, 'resolve_thought');
          if (!rec.ok) return rec;
          return decodeThought(rec.value['thought'], 'resolve_thought.thought');
        },
      );
    },

    ruleConflict(workspaceId, thoughtId, request) {
      return transport.requestJson(
        'POST',
        `/api/v1/workspaces/${encodeWorkspaceSegment(workspaceId)}/thoughts/${encodeURIComponent(thoughtId)}/rule-conflict`,
        request,
        (raw) => {
          const rec = asRecord(raw, 'rule_conflict');
          if (!rec.ok) return rec;
          const thought = decodeThought(rec.value['thought'], 'rule_conflict.thought');
          if (!thought.ok) return thought;
          const rawOrder = rec.value['updated_order'];
          const updatedOrder =
            rawOrder === null || rawOrder === undefined
              ? ok(null)
              : decodeWorkOrder(rawOrder, 'rule_conflict.updated_order');
          if (!updatedOrder.ok) return updatedOrder;
          const rawWaiver = rec.value['created_waiver'];
          const createdWaiver =
            rawWaiver === null || rawWaiver === undefined
              ? ok(null)
              : decodeWaiver(rawWaiver, 'rule_conflict.created_waiver');
          if (!createdWaiver.ok) return createdWaiver;
          const notified = readArray(
            rec.value,
            'notified_nodes',
            'rule_conflict',
            decodeNodeIdItem,
          );
          if (!notified.ok) return notified;
          const timelineId = readString(rec.value, 'timeline_entry_id', 'rule_conflict');
          if (!timelineId.ok) return timelineId;
          return ok({
            thought: thought.value,
            updated_order: updatedOrder.value,
            created_waiver: createdWaiver.value,
            notified_nodes: notified.value,
            timeline_entry_id: timelineId.value,
          });
        },
      );
    },

    listOrders(workspaceId, query) {
      const params = new URLSearchParams();
      if (query?.node_id) params.set('node_id', query.node_id);
      if (query?.group_id) params.set('group_id', query.group_id);
      const suffix = params.toString() ? `?${params.toString()}` : '';
      return transport.requestJson(
        'GET',
        `/api/v1/workspaces/${encodeWorkspaceSegment(workspaceId)}/orders${suffix}`,
        undefined,
        (raw) => {
          const rec = asRecord(raw, 'orders');
          if (!rec.ok) return rec;
          const orders = readArray(rec.value, 'orders', 'orders', decodeWorkOrder);
          if (!orders.ok) return orders;
          const groups = readArray(rec.value, 'groups', 'orders', decodeWorkOrderGroupSummary);
          if (!groups.ok) return groups;
          return ok({ orders: orders.value, groups: groups.value });
        },
      );
    },

    listWaivers(workspaceId) {
      return transport.requestJson(
        'GET',
        `/api/v1/workspaces/${encodeWorkspaceSegment(workspaceId)}/waivers`,
        undefined,
        (raw) => {
          const rec = asRecord(raw, 'waivers');
          if (!rec.ok) return rec;
          return readArray(rec.value, 'waivers', 'waivers', decodeWaiver);
        },
      );
    },

    approveWaiver(workspaceId, waiverId, request) {
      return transport.requestJson(
        'POST',
        `/api/v1/workspaces/${encodeWorkspaceSegment(workspaceId)}/waivers/${encodeURIComponent(waiverId)}/approve`,
        request,
        (raw) => {
          const rec = asRecord(raw, 'approve_waiver');
          if (!rec.ok) return rec;
          return decodeWaiver(rec.value['waiver'], 'approve_waiver.waiver');
        },
      );
    },

    rejectWaiver(workspaceId, waiverId, request) {
      return transport.requestJson(
        'POST',
        `/api/v1/workspaces/${encodeWorkspaceSegment(workspaceId)}/waivers/${encodeURIComponent(waiverId)}/reject`,
        request,
        (raw) => {
          const rec = asRecord(raw, 'reject_waiver');
          if (!rec.ok) return rec;
          return decodeWaiver(rec.value['waiver'], 'reject_waiver.waiver');
        },
      );
    },

    listDirectoryDeleteApprovals(workspaceId) {
      return transport.requestJson(
        'GET',
        `/api/v1/workspaces/${encodeWorkspaceSegment(workspaceId)}/approvals/directory-deletes`,
        undefined,
        (raw) => {
          const rec = asRecord(raw, 'directory_deletes');
          if (!rec.ok) return rec;
          return readArray(rec.value, 'approvals', 'directory_deletes', decodeDirectoryDeleteApproval);
        },
      );
    },

    requestDeleteDirectory(workspaceId, nodeId, request) {
      return transport.requestJson(
        'POST',
        `/api/v1/workspaces/${encodeWorkspaceSegment(workspaceId)}/nodes/${encodeNodeSegment(nodeId)}/delete-request`,
        request,
        (raw) => {
          const rec = asRecord(raw, 'delete_request');
          if (!rec.ok) return rec;
          const executed = readBoolean(rec.value, 'executed_immediately', 'delete_request');
          if (!executed.ok) return executed;
          const rawApproval = rec.value['approval'];
          const approval =
            rawApproval === null || rawApproval === undefined
              ? ok(null)
              : decodeDirectoryDeleteApproval(rawApproval, 'delete_request.approval');
          if (!approval.ok) return approval;
          return ok({ executed_immediately: executed.value, approval: approval.value });
        },
      );
    },

    approveDirectoryDelete(workspaceId, approvalId, note) {
      return transport.requestJson(
        'POST',
        `/api/v1/workspaces/${encodeWorkspaceSegment(workspaceId)}/approvals/directory-deletes/${encodeURIComponent(approvalId)}/approve`,
        { note },
        (raw) => {
          const rec = asRecord(raw, 'approve_delete');
          if (!rec.ok) return rec;
          return decodeDirectoryDeleteApproval(rec.value['approval'], 'approve_delete.approval');
        },
      );
    },

    rejectDirectoryDelete(workspaceId, approvalId, reason) {
      return transport.requestJson(
        'POST',
        `/api/v1/workspaces/${encodeWorkspaceSegment(workspaceId)}/approvals/directory-deletes/${encodeURIComponent(approvalId)}/reject`,
        { reason },
        (raw) => {
          const rec = asRecord(raw, 'reject_delete');
          if (!rec.ok) return rec;
          return decodeDirectoryDeleteApproval(rec.value['approval'], 'reject_delete.approval');
        },
      );
    },
  };
}
