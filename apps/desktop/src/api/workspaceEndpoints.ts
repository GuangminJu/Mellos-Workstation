import {
  WsTicket,
  parseIsoTimestamp,
  parseNodeId,
  type IsoTimestamp,
  type NodeId,
  type WorkspaceId,
} from '../domain/identifiers';
import { err, ok, type Result } from '../domain/result';
import type {
  AgentKind,
  DirectoryModeConfig,
  NodeCharterBundle,
  NodeDiffGateSnapshot,
  TreeNode,
  TreeSnapshot,
} from '../domain/topology';
import type { WorkspaceSummary } from '../domain/workspace';
import {
  asRecord,
  readArray,
  readBoolean,
  readBrand,
  readNumber,
  readString,
} from './decodePrimitives';
import type { ApiError, HttpTransport } from './httpTransport';
import { encodeNodeSegment, encodeWorkspaceSegment } from './nodePathEncoding';
import {
  decodeNodeCharterBundle,
  decodeNodeDiffGateSnapshot,
  decodeTreeNode,
  decodeTreeSnapshot,
  decodeWorkspaceSummary,
} from './workspaceDecoders';

export interface HealthResponse {
  readonly status: string;
  readonly protocol_version: string;
  readonly daemon_version: string;
}

export interface WsTicketResponse {
  readonly ticket: WsTicket;
  readonly expires_at: IsoTimestamp;
}

export interface WorkspaceEndpoints {
  getHealth(): Promise<Result<HealthResponse, ApiError>>;
  issueWsTicket(): Promise<Result<WsTicketResponse, ApiError>>;
  listWorkspaces(): Promise<Result<readonly WorkspaceSummary[], ApiError>>;
  openWorkspace(request: {
    readonly repo_root: string;
    readonly initialize_if_missing: boolean;
    readonly default_agent: AgentKind;
  }): Promise<Result<{ readonly workspace: WorkspaceSummary; readonly initialized: boolean }, ApiError>>;
  getTree(workspaceId: WorkspaceId): Promise<Result<TreeSnapshot, ApiError>>;
  designateNodeMode(
    workspaceId: WorkspaceId,
    request: {
      readonly rel_dir: string;
      readonly display_name: string;
      readonly mode_config: DirectoryModeConfig;
      readonly agent: AgentKind | null;
      readonly fallback_agents: readonly AgentKind[];
      readonly mission: string | null;
    },
  ): Promise<Result<{ readonly node: TreeNode; readonly reloaded: boolean }, ApiError>>;
  createManagedSubdir(
    workspaceId: WorkspaceId,
    request: {
      readonly parent_node_id: NodeId;
      readonly name: string;
      readonly mode_config: DirectoryModeConfig;
      readonly agent: AgentKind | null;
      readonly mission: string | null;
      readonly non_goals: string | null;
    },
  ): Promise<Result<TreeNode, ApiError>>;
  promoteLeafToManager(
    workspaceId: WorkspaceId,
    nodeId: NodeId,
    request: {
      readonly own_writable_globs: readonly string[];
      readonly child_specs: readonly {
        readonly rel_subdir: string;
        readonly display_name: string;
        readonly agent: AgentKind;
        readonly mission: string;
        readonly allowed_deps: readonly NodeId[];
      }[];
    },
  ): Promise<Result<{ readonly parent: TreeNode; readonly children: readonly TreeNode[] }, ApiError>>;
  setWatchVoice(
    workspaceId: WorkspaceId,
    nodeId: NodeId,
    watchVoice: boolean,
  ): Promise<Result<{ readonly node_id: NodeId; readonly watch_voice: boolean }, ApiError>>;
  reloadTopology(workspaceId: WorkspaceId): Promise<Result<{ readonly node_count: number }, ApiError>>;
  getNodeCharter(
    workspaceId: WorkspaceId,
    nodeId: NodeId,
  ): Promise<Result<NodeCharterBundle, ApiError>>;
  getNodeDiffGate(
    workspaceId: WorkspaceId,
    nodeId: NodeId,
  ): Promise<Result<NodeDiffGateSnapshot, ApiError>>;
}

export function createWorkspaceEndpoints(transport: HttpTransport): WorkspaceEndpoints {
  return {
    getHealth() {
      return transport.requestJson(
        'GET',
        '/api/v1/health',
        undefined,
        (raw) => {
          const rec = asRecord(raw, 'health');
          if (!rec.ok) return rec;
          const status = readString(rec.value, 'status', 'health');
          if (!status.ok) return status;
          const protocolVersion = readString(rec.value, 'protocol_version', 'health');
          if (!protocolVersion.ok) return protocolVersion;
          const daemonVersion = readString(rec.value, 'daemon_version', 'health');
          if (!daemonVersion.ok) return daemonVersion;
          return ok({
            status: status.value,
            protocol_version: protocolVersion.value,
            daemon_version: daemonVersion.value,
          });
        },
        false,
      );
    },

    issueWsTicket() {
      return transport.requestJson('POST', '/api/v1/auth/ws-ticket', {}, (raw) => {
        const rec = asRecord(raw, 'ws_ticket');
        if (!rec.ok) return rec;
        const ticketRaw = readString(rec.value, 'ticket', 'ws_ticket');
        if (!ticketRaw.ok) return ticketRaw;
        const parsedTicket = WsTicket.parse(ticketRaw.value);
        if (!parsedTicket.ok) {
          return err({ path: 'ws_ticket.ticket', expected: 'non-empty ws ticket' });
        }
        const expiresAt = readBrand(rec.value, 'expires_at', 'ws_ticket', parseIsoTimestamp);
        if (!expiresAt.ok) return expiresAt;
        return ok({ ticket: parsedTicket.value, expires_at: expiresAt.value });
      });
    },

    listWorkspaces() {
      return transport.requestJson('GET', '/api/v1/workspaces', undefined, (raw) => {
        const rec = asRecord(raw, 'workspaces');
        if (!rec.ok) return rec;
        return readArray(rec.value, 'workspaces', 'workspaces', decodeWorkspaceSummary);
      });
    },

    openWorkspace(request) {
      return transport.requestJson('POST', '/api/v1/workspaces/open', request, (raw) => {
        const rec = asRecord(raw, 'open_workspace');
        if (!rec.ok) return rec;
        const workspace = decodeWorkspaceSummary(rec.value['workspace'], 'open_workspace.workspace');
        if (!workspace.ok) return workspace;
        const initialized = readBoolean(rec.value, 'initialized', 'open_workspace');
        if (!initialized.ok) return initialized;
        return ok({ workspace: workspace.value, initialized: initialized.value });
      });
    },

    getTree(workspaceId) {
      return transport.requestJson(
        'GET',
        `/api/v1/workspaces/${encodeWorkspaceSegment(workspaceId)}/tree`,
        undefined,
        (raw) => decodeTreeSnapshot(raw, 'tree'),
      );
    },

    designateNodeMode(workspaceId, request) {
      return transport.requestJson(
        'POST',
        `/api/v1/workspaces/${encodeWorkspaceSegment(workspaceId)}/nodes/mode`,
        request,
        (raw) => {
          const rec = asRecord(raw, 'nodes_mode');
          if (!rec.ok) return rec;
          const node = decodeTreeNode(rec.value['node'], 'nodes_mode.node');
          if (!node.ok) return node;
          const reloaded = readBoolean(rec.value, 'reloaded', 'nodes_mode');
          if (!reloaded.ok) return reloaded;
          return ok({ node: node.value, reloaded: reloaded.value });
        },
      );
    },

    createManagedSubdir(workspaceId, request) {
      return transport.requestJson(
        'POST',
        `/api/v1/workspaces/${encodeWorkspaceSegment(workspaceId)}/nodes/create`,
        request,
        (raw) => {
          const rec = asRecord(raw, 'nodes_create');
          if (!rec.ok) return rec;
          return decodeTreeNode(rec.value['node'], 'nodes_create.node');
        },
      );
    },

    promoteLeafToManager(workspaceId, nodeId, request) {
      return transport.requestJson(
        'POST',
        `/api/v1/workspaces/${encodeWorkspaceSegment(workspaceId)}/nodes/${encodeNodeSegment(nodeId)}/promote`,
        request,
        (raw) => {
          const rec = asRecord(raw, 'promote');
          if (!rec.ok) return rec;
          const parent = decodeTreeNode(rec.value['parent'], 'promote.parent');
          if (!parent.ok) return parent;
          const children = readArray(rec.value, 'children', 'promote', decodeTreeNode);
          if (!children.ok) return children;
          return ok({ parent: parent.value, children: children.value });
        },
      );
    },

    setWatchVoice(workspaceId, nodeId, watchVoice) {
      return transport.requestJson(
        'PATCH',
        `/api/v1/workspaces/${encodeWorkspaceSegment(workspaceId)}/nodes/${encodeNodeSegment(nodeId)}/watch-voice`,
        { watch_voice: watchVoice },
        (raw) => {
          const rec = asRecord(raw, 'watch_voice');
          if (!rec.ok) return rec;
          const id = readBrand(rec.value, 'node_id', 'watch_voice', parseNodeId);
          if (!id.ok) return id;
          const enabled = readBoolean(rec.value, 'watch_voice', 'watch_voice');
          if (!enabled.ok) return enabled;
          return ok({ node_id: id.value, watch_voice: enabled.value });
        },
      );
    },

    reloadTopology(workspaceId) {
      return transport.requestJson(
        'POST',
        `/api/v1/workspaces/${encodeWorkspaceSegment(workspaceId)}/reload`,
        {},
        (raw) => {
          const rec = asRecord(raw, 'reload');
          if (!rec.ok) return rec;
          const nodeCount = readNumber(rec.value, 'node_count', 'reload');
          if (!nodeCount.ok) return nodeCount;
          return ok({ node_count: nodeCount.value });
        },
      );
    },

    getNodeCharter(workspaceId, nodeId) {
      return transport.requestJson(
        'GET',
        `/api/v1/workspaces/${encodeWorkspaceSegment(workspaceId)}/nodes/${encodeNodeSegment(nodeId)}/charter`,
        undefined,
        (raw) => decodeNodeCharterBundle(raw, 'charter'),
      );
    },

    getNodeDiffGate(workspaceId, nodeId) {
      return transport.requestJson(
        'GET',
        `/api/v1/workspaces/${encodeWorkspaceSegment(workspaceId)}/nodes/${encodeNodeSegment(nodeId)}/diff-gate`,
        undefined,
        (raw) => decodeNodeDiffGateSnapshot(raw, 'diff_gate'),
      );
    },
  };
}
