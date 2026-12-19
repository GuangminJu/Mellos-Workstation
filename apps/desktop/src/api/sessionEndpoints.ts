import type { BossTrigger } from '../domain/governance';
import {
  parseAttachmentId,
  parseNodeId,
  parsePtyId,
  type AttachmentId,
  type NodeId,
  type PtyId,
  type WorkspaceId,
} from '../domain/identifiers';
import { err, ok, type Result } from '../domain/result';
import type { AgentKind, NodeRuntimeState } from '../domain/topology';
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
import type { ApiError, HttpTransport } from './httpTransport';
import { encodeNodeSegment, encodeWorkspaceSegment } from './nodePathEncoding';

export interface WakeNodeResponse {
  readonly node_id: NodeId;
  readonly branch: string;
  readonly pty_id: PtyId;
  readonly session_id: string | null;
  readonly agent: AgentKind;
  readonly runtime_state: NodeRuntimeState;
  readonly cold_start_diff_injected: boolean;
  readonly evicted_node_id: NodeId | null;
}

export interface HandoffResponse {
  readonly node_id: NodeId;
  readonly handoff_path: string;
  readonly handoff_lines: readonly string[];
  readonly new_pty_id: PtyId | null;
  readonly new_session_id: string | null;
}

export interface SwitchAgentResponse {
  readonly node_id: NodeId;
  readonly previous_agent: AgentKind;
  readonly active_agent: AgentKind;
  readonly pty_id: PtyId;
  readonly session_id: string | null;
  readonly handoff_injected: boolean;
}

export interface BossMessageResponse {
  readonly delivered: boolean;
  readonly pty_id: PtyId;
  readonly cc_notified_nodes: readonly NodeId[];
  readonly timeline_entry_id: string;
}

export interface ScreenshotUploadResponse {
  readonly attachment_id: AttachmentId;
  readonly file_path: string;
  readonly mime_type: string;
  readonly size_bytes: number;
}

export interface ConfirmTerminalReadyResponse {
  readonly node_id: NodeId;
  readonly confirmed: boolean;
  readonly awaiting_boss_key: boolean;
  readonly queued_terminal_messages: number;
}

export type WorktreeMergeStatus = 'up_to_date' | 'merged' | 'main_dirty_blocked' | 'conflict';

export interface WorktreeMergeResponse {
  readonly node_id: NodeId;
  readonly main_branch: string;
  readonly worktree_branch: string;
  readonly status: WorktreeMergeStatus;
  readonly strategy: 'fast_forward' | 'cherry_pick' | null;
  readonly new_main_head: string | null;
  readonly merged_commits: readonly string[];
  readonly blocking_paths: readonly string[];
  readonly conflict_paths: readonly string[];
  readonly message: string;
}

export interface SessionEndpoints {
  wakeNode(
    workspaceId: WorkspaceId,
    nodeId: NodeId,
    request?: {
      readonly clicked_rel_path?: string | null;
      readonly initial_prompt?: string | null;
      readonly attachment_ids?: readonly AttachmentId[];
      readonly force_fresh_session?: boolean;
    },
  ): Promise<Result<WakeNodeResponse, ApiError>>;
  handoffNode(
    workspaceId: WorkspaceId,
    nodeId: NodeId,
    request: {
      readonly summary_lines: readonly string[] | null;
      readonly auto_restart: boolean;
      readonly reason: string;
    },
  ): Promise<Result<HandoffResponse, ApiError>>;
  switchNodeAgent(
    workspaceId: WorkspaceId,
    nodeId: NodeId,
    request: {
      readonly target_agent: AgentKind;
      readonly persist_to_node_toml: boolean;
      readonly reason: string;
    },
  ): Promise<Result<SwitchAgentResponse, ApiError>>;
  sendBossMessage(
    workspaceId: WorkspaceId,
    nodeId: NodeId,
    request: {
      readonly message: string;
      readonly trigger: BossTrigger;
      readonly clicked_path: string | null;
      readonly attachment_ids: readonly AttachmentId[];
      readonly cc_parent: boolean;
    },
  ): Promise<Result<BossMessageResponse, ApiError>>;
  uploadScreenshot(
    workspaceId: WorkspaceId,
    nodeId: NodeId,
    request: {
      readonly mime_type: string;
      readonly data_base64: string;
      readonly filename_hint: string;
    },
  ): Promise<Result<ScreenshotUploadResponse, ApiError>>;
  confirmTerminalReady(
    workspaceId: WorkspaceId,
    nodeId: NodeId,
  ): Promise<Result<ConfirmTerminalReadyResponse, ApiError>>;
  mergeNodeWorktree(
    workspaceId: WorkspaceId,
    nodeId: NodeId,
  ): Promise<Result<WorktreeMergeResponse, ApiError>>;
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

export function createSessionEndpoints(transport: HttpTransport): SessionEndpoints {
  return {
    wakeNode(workspaceId, nodeId, request) {
      return transport.requestJson(
        'POST',
        `/api/v1/workspaces/${encodeWorkspaceSegment(workspaceId)}/nodes/${encodeNodeSegment(nodeId)}/wake`,
        {
          clicked_rel_path: request?.clicked_rel_path ?? null,
          initial_prompt: request?.initial_prompt ?? null,
          attachment_ids: request?.attachment_ids ?? [],
          force_fresh_session: request?.force_fresh_session ?? false,
        },
        (raw) => {
          const rec = asRecord(raw, 'wake');
          if (!rec.ok) return rec;
          const id = readBrand(rec.value, 'node_id', 'wake', parseNodeId);
          if (!id.ok) return id;
          const branch = readString(rec.value, 'branch', 'wake');
          if (!branch.ok) return branch;
          const ptyId = readBrand(rec.value, 'pty_id', 'wake', parsePtyId);
          if (!ptyId.ok) return ptyId;
          const sessionId = readNullableString(rec.value, 'session_id', 'wake');
          if (!sessionId.ok) return sessionId;
          const agent = readString(rec.value, 'agent', 'wake');
          if (!agent.ok) return agent;
          const runtimeState = readEnum(
            rec.value,
            'runtime_state',
            ['Dormant', 'Working', 'NeedsApproval', 'PausedForBoss', 'Crashed'] as const,
            'wake',
          );
          if (!runtimeState.ok) return runtimeState;
          const coldStart = readBoolean(rec.value, 'cold_start_diff_injected', 'wake');
          if (!coldStart.ok) return coldStart;
          const evicted = readNullableBrand(rec.value, 'evicted_node_id', 'wake', parseNodeId);
          if (!evicted.ok) return evicted;
          return ok({
            node_id: id.value,
            branch: branch.value,
            pty_id: ptyId.value,
            session_id: sessionId.value,
            agent: agent.value,
            runtime_state: runtimeState.value,
            cold_start_diff_injected: coldStart.value,
            evicted_node_id: evicted.value,
          });
        },
      );
    },

    handoffNode(workspaceId, nodeId, request) {
      return transport.requestJson(
        'POST',
        `/api/v1/workspaces/${encodeWorkspaceSegment(workspaceId)}/nodes/${encodeNodeSegment(nodeId)}/handoff`,
        request,
        (raw) => {
          const rec = asRecord(raw, 'handoff');
          if (!rec.ok) return rec;
          const id = readBrand(rec.value, 'node_id', 'handoff', parseNodeId);
          if (!id.ok) return id;
          const handoffPath = readString(rec.value, 'handoff_path', 'handoff');
          if (!handoffPath.ok) return handoffPath;
          const lines = readStringArray(rec.value, 'handoff_lines', 'handoff');
          if (!lines.ok) return lines;
          const newPtyId = readNullableBrand(rec.value, 'new_pty_id', 'handoff', parsePtyId);
          if (!newPtyId.ok) return newPtyId;
          const newSessionId = readNullableString(rec.value, 'new_session_id', 'handoff');
          if (!newSessionId.ok) return newSessionId;
          return ok({
            node_id: id.value,
            handoff_path: handoffPath.value,
            handoff_lines: lines.value,
            new_pty_id: newPtyId.value,
            new_session_id: newSessionId.value,
          });
        },
      );
    },

    switchNodeAgent(workspaceId, nodeId, request) {
      return transport.requestJson(
        'POST',
        `/api/v1/workspaces/${encodeWorkspaceSegment(workspaceId)}/nodes/${encodeNodeSegment(nodeId)}/switch-agent`,
        request,
        (raw) => {
          const rec = asRecord(raw, 'switch_agent');
          if (!rec.ok) return rec;
          const id = readBrand(rec.value, 'node_id', 'switch_agent', parseNodeId);
          if (!id.ok) return id;
          const previousAgent = readString(rec.value, 'previous_agent', 'switch_agent');
          if (!previousAgent.ok) return previousAgent;
          const activeAgent = readString(rec.value, 'active_agent', 'switch_agent');
          if (!activeAgent.ok) return activeAgent;
          const ptyId = readBrand(rec.value, 'pty_id', 'switch_agent', parsePtyId);
          if (!ptyId.ok) return ptyId;
          const sessionId = readNullableString(rec.value, 'session_id', 'switch_agent');
          if (!sessionId.ok) return sessionId;
          const handoffInjected = readBoolean(rec.value, 'handoff_injected', 'switch_agent');
          if (!handoffInjected.ok) return handoffInjected;
          return ok({
            node_id: id.value,
            previous_agent: previousAgent.value,
            active_agent: activeAgent.value,
            pty_id: ptyId.value,
            session_id: sessionId.value,
            handoff_injected: handoffInjected.value,
          });
        },
      );
    },

    sendBossMessage(workspaceId, nodeId, request) {
      return transport.requestJson(
        'POST',
        `/api/v1/workspaces/${encodeWorkspaceSegment(workspaceId)}/nodes/${encodeNodeSegment(nodeId)}/boss-message`,
        request,
        (raw) => {
          const rec = asRecord(raw, 'boss_message');
          if (!rec.ok) return rec;
          const delivered = readBoolean(rec.value, 'delivered', 'boss_message');
          if (!delivered.ok) return delivered;
          const ptyId = readBrand(rec.value, 'pty_id', 'boss_message', parsePtyId);
          if (!ptyId.ok) return ptyId;
          const ccNodes = readArray(
            rec.value,
            'cc_notified_nodes',
            'boss_message',
            decodeNodeIdItem,
          );
          if (!ccNodes.ok) return ccNodes;
          const timelineId = readString(rec.value, 'timeline_entry_id', 'boss_message');
          if (!timelineId.ok) return timelineId;
          return ok({
            delivered: delivered.value,
            pty_id: ptyId.value,
            cc_notified_nodes: ccNodes.value,
            timeline_entry_id: timelineId.value,
          });
        },
      );
    },

    uploadScreenshot(workspaceId, nodeId, request) {
      return transport.requestJson(
        'POST',
        `/api/v1/workspaces/${encodeWorkspaceSegment(workspaceId)}/nodes/${encodeNodeSegment(nodeId)}/screenshot`,
        request,
        (raw) => {
          const rec = asRecord(raw, 'screenshot');
          if (!rec.ok) return rec;
          const attachmentId = readBrand(rec.value, 'attachment_id', 'screenshot', parseAttachmentId);
          if (!attachmentId.ok) return attachmentId;
          const filePath = readString(rec.value, 'file_path', 'screenshot');
          if (!filePath.ok) return filePath;
          const mimeType = readString(rec.value, 'mime_type', 'screenshot');
          if (!mimeType.ok) return mimeType;
          const sizeBytes = readNumber(rec.value, 'size_bytes', 'screenshot');
          if (!sizeBytes.ok) return sizeBytes;
          return ok({
            attachment_id: attachmentId.value,
            file_path: filePath.value,
            mime_type: mimeType.value,
            size_bytes: sizeBytes.value,
          });
        },
      );
    },

    confirmTerminalReady(workspaceId, nodeId) {
      return transport.requestJson(
        'POST',
        `/api/v1/workspaces/${encodeWorkspaceSegment(workspaceId)}/nodes/${encodeNodeSegment(nodeId)}/confirm-terminal-ready`,
        {},
        (raw) => {
          const rec = asRecord(raw, 'confirm_terminal_ready');
          if (!rec.ok) return rec;
          const id = readBrand(rec.value, 'node_id', 'confirm_terminal_ready', parseNodeId);
          if (!id.ok) return id;
          const confirmed = readBoolean(rec.value, 'confirmed', 'confirm_terminal_ready');
          if (!confirmed.ok) return confirmed;
          const awaiting = readBoolean(rec.value, 'awaiting_boss_key', 'confirm_terminal_ready');
          if (!awaiting.ok) return awaiting;
          const queued = readNumber(
            rec.value,
            'queued_terminal_messages',
            'confirm_terminal_ready',
          );
          if (!queued.ok) return queued;
          return ok({
            node_id: id.value,
            confirmed: confirmed.value,
            awaiting_boss_key: awaiting.value,
            queued_terminal_messages: queued.value,
          });
        },
      );
    },

    mergeNodeWorktree(workspaceId, nodeId) {
      return transport.requestJson(
        'POST',
        `/api/v1/workspaces/${encodeWorkspaceSegment(workspaceId)}/nodes/${encodeNodeSegment(nodeId)}/merge-worktree`,
        {},
        (raw) => {
          const rec = asRecord(raw, 'merge_worktree');
          if (!rec.ok) return rec;
          const id = readBrand(rec.value, 'node_id', 'merge_worktree', parseNodeId);
          if (!id.ok) return id;
          const mainBranch = readString(rec.value, 'main_branch', 'merge_worktree');
          if (!mainBranch.ok) return mainBranch;
          const wtBranch = readString(rec.value, 'worktree_branch', 'merge_worktree');
          if (!wtBranch.ok) return wtBranch;
          const status = readEnum(
            rec.value,
            'status',
            ['up_to_date', 'merged', 'main_dirty_blocked', 'conflict'] as const,
            'merge_worktree',
          );
          if (!status.ok) return status;
          const rawStrat = readNullableString(rec.value, 'strategy', 'merge_worktree');
          if (!rawStrat.ok) return rawStrat;
          const strategy =
            rawStrat.value === 'fast_forward' || rawStrat.value === 'cherry_pick'
              ? rawStrat.value
              : null;
          const newMainHead = readNullableString(rec.value, 'new_main_head', 'merge_worktree');
          if (!newMainHead.ok) return newMainHead;
          const mergedCommits = readStringArray(rec.value, 'merged_commits', 'merge_worktree');
          if (!mergedCommits.ok) return mergedCommits;
          const blockingPaths = readStringArray(rec.value, 'blocking_paths', 'merge_worktree');
          if (!blockingPaths.ok) return blockingPaths;
          const conflictPaths = readStringArray(rec.value, 'conflict_paths', 'merge_worktree');
          if (!conflictPaths.ok) return conflictPaths;
          const message = readString(rec.value, 'message', 'merge_worktree');
          if (!message.ok) return message;
          return ok({
            node_id: id.value,
            main_branch: mainBranch.value,
            worktree_branch: wtBranch.value,
            status: status.value,
            strategy,
            new_main_head: newMainHead.value,
            merged_commits: mergedCommits.value,
            blocking_paths: blockingPaths.value,
            conflict_paths: conflictPaths.value,
            message: message.value,
          });
        },
      );
    },
  };
}
