import {
  WsTicket,
  parseNodeId,
  parsePtyId,
  type DaemonKey,
  type NodeId,
  type PtyId,
  type TicketId,
  type WorkspaceId,
} from '../domain/identifiers';
import type { UnitMessage } from '../domain/message';
import { err, ok, type Result } from '../domain/result';
import type {
  CreateTicketInput,
  Ticket,
  TicketComment,
  TicketDetail,
  UpdateTicketInput,
} from '../domain/ticket';
import {
  RUNTIME_STATES,
  type RuntimeState,
  type TreeSnapshot,
  type UnitCharter,
} from '../domain/tree';
import type {
  BossMessageOutcome,
  DocumentRequest,
  TranslatedDocument,
  TranslatedTextItem,
  TranslationDirection,
  TranslationPriority,
  UnitRepliesSnapshot,
  WorkspaceDocFile,
} from '../domain/translation';
import type { WorkspaceSummary } from '../domain/workspace';
import {
  asRecord,
  readArray,
  readBoolean,
  readBrand,
  readEnum,
  readNullableString,
  readNumber,
  readString,
} from './decodePrimitives';
import { createHttpTransport, type ApiError } from './httpTransport';
import { decodeTicket, decodeTicketComment, decodeTicketDetail } from './ticketDecoders';
import {
  decodeBossMessageOutcome,
  decodeTranslatedDocument,
  decodeTranslatedTextItem,
  decodeUnitRepliesSnapshot,
  decodeWorkspaceDocFile,
} from './translationDecoders';
import {
  decodeTreeSnapshot,
  decodeUnitCharter,
  decodeUnitMessage,
  decodeWorkspaceSummary,
} from './treeDecoders';

export interface WakeOutcome {
  readonly pty_id: PtyId;
  readonly runtime_state: RuntimeState;
  readonly session_id: string | null;
}

export interface TerminalReadiness {
  readonly awaiting_boss_key: boolean;
  readonly queued_terminal_messages: number;
}

export interface NewUnitRequest {
  readonly parent_node_id: NodeId;
  /** Relative to the repository root, like a unit's own `rel_dir`. */
  readonly rel_dir: string;
  readonly display_name: string;
  readonly agent: string;
  readonly mission: string;
}

export interface NewAuditorRequest {
  readonly display_name?: string;
  readonly agent: string;
  readonly model?: string | null;
  readonly mission?: string;
}

export interface DaemonClient {
  readonly baseUrl: string;
  readonly wsBaseUrl: string;
  /** The version of the running daemon. */
  getHealth(): Promise<Result<string, ApiError>>;
  issueWsTicket(): Promise<Result<WsTicket, ApiError>>;
  listWorkspaces(): Promise<Result<readonly WorkspaceSummary[], ApiError>>;
  getTree(workspaceId: WorkspaceId): Promise<Result<TreeSnapshot, ApiError>>;
  setEmergencyBrake(
    workspaceId: WorkspaceId,
    active: boolean,
  ): Promise<Result<{ readonly active: boolean; readonly reason: string | null }, ApiError>>;
  createUnit(workspaceId: WorkspaceId, request: NewUnitRequest): Promise<Result<NodeId, ApiError>>;
  createAuditor(workspaceId: WorkspaceId, request: NewAuditorRequest): Promise<Result<NodeId, ApiError>>;
  setUnitAgent(workspaceId: WorkspaceId, nodeId: NodeId, agent: string): Promise<Result<null, ApiError>>;
  setUnitModel(workspaceId: WorkspaceId, nodeId: NodeId, model: string | null): Promise<Result<null, ApiError>>;
  setUnitCodexAppListing(workspaceId: WorkspaceId, nodeId: NodeId, listed: boolean): Promise<Result<null, ApiError>>;
  wakeNode(workspaceId: WorkspaceId, nodeId: NodeId): Promise<Result<WakeOutcome, ApiError>>;
  /** Saves an image and answers with the path of the saved file. */
  saveScreenshot(
    workspaceId: WorkspaceId,
    nodeId: NodeId,
    request: { readonly mime_type: string; readonly data_base64: string },
  ): Promise<Result<string, ApiError>>;
  confirmTerminalReady(
    workspaceId: WorkspaceId,
    nodeId: NodeId,
  ): Promise<Result<TerminalReadiness, ApiError>>;
  getCharter(workspaceId: WorkspaceId, nodeId: NodeId): Promise<Result<UnitCharter, ApiError>>;
  /** Replaces the unit's charter; the daemon tells the running agents that work under it. */
  setCharter(workspaceId: WorkspaceId, nodeId: NodeId, charterMd: string): Promise<Result<UnitCharter, ApiError>>;
  /** Replaces what is asked of the unit itself; the daemon tells that unit's running agent alone. */
  setInstructions(
    workspaceId: WorkspaceId,
    nodeId: NodeId,
    instructionsMd: string,
  ): Promise<Result<UnitCharter, ApiError>>;
  listMessages(
    workspaceId: WorkspaceId,
    nodeId: NodeId,
    limit: number,
  ): Promise<Result<readonly UnitMessage[], ApiError>>;
  sendBossMessage(
    workspaceId: WorkspaceId,
    nodeId: NodeId,
    body: string,
  ): Promise<Result<BossMessageOutcome, ApiError>>;
  translateTexts(
    workspaceId: WorkspaceId,
    request: {
      readonly direction: TranslationDirection;
      readonly texts: readonly string[];
      readonly priority?: TranslationPriority;
    },
    signal?: AbortSignal,
  ): Promise<Result<readonly TranslatedTextItem[], ApiError>>;
  listReplies(
    workspaceId: WorkspaceId,
    nodeId: NodeId,
    limit: number,
    translate: boolean,
  ): Promise<Result<UnitRepliesSnapshot, ApiError>>;
  listWorkspaceDocs(workspaceId: WorkspaceId): Promise<Result<readonly WorkspaceDocFile[], ApiError>>;
  translateDocument(
    workspaceId: WorkspaceId,
    request: DocumentRequest,
  ): Promise<Result<TranslatedDocument, ApiError>>;
  listTickets(workspaceId: WorkspaceId): Promise<Result<readonly Ticket[], ApiError>>;
  getTicketDetail(
    workspaceId: WorkspaceId,
    ticketId: TicketId,
  ): Promise<Result<TicketDetail, ApiError>>;
  createTicket(
    workspaceId: WorkspaceId,
    request: CreateTicketInput,
  ): Promise<Result<Ticket, ApiError>>;
  updateTicket(
    workspaceId: WorkspaceId,
    ticketId: TicketId,
    patch: UpdateTicketInput,
  ): Promise<Result<Ticket, ApiError>>;
  addTicketComment(
    workspaceId: WorkspaceId,
    ticketId: TicketId,
    body: string,
  ): Promise<Result<{ readonly comment: TicketComment; readonly ticket: Ticket }, ApiError>>;
}

/** The root unit's id is `.`, which a URL path segment cannot carry. */
export function encodeNodeSegment(nodeId: NodeId): string {
  return nodeId === '.' ? '~root' : encodeURIComponent(nodeId);
}

export function createHttpDaemonClient(options: {
  readonly baseUrl: string;
  readonly wsBaseUrl: string;
  readonly daemonKey: DaemonKey | null;
  readonly fetchImpl?: typeof fetch;
}): DaemonClient {
  const transport = createHttpTransport(options);
  const workspacePath = (workspaceId: WorkspaceId) =>
    `/api/v1/workspaces/${encodeURIComponent(workspaceId)}`;
  const nodePath = (workspaceId: WorkspaceId, nodeId: NodeId) =>
    `${workspacePath(workspaceId)}/nodes/${encodeNodeSegment(nodeId)}`;

  return {
    baseUrl: options.baseUrl,
    wsBaseUrl: options.wsBaseUrl,

    getHealth() {
      return transport.requestJson(
        'GET',
        '/api/v1/health',
        undefined,
        (raw) => {
          const rec = asRecord(raw, 'health');
          return rec.ok ? readString(rec.value, 'daemon_version', 'health') : rec;
        },
        false,
      );
    },

    issueWsTicket() {
      return transport.requestJson('POST', '/api/v1/auth/ws-ticket', {}, (raw) => {
        const rec = asRecord(raw, 'ws_ticket');
        if (!rec.ok) return rec;
        const ticket = readString(rec.value, 'ticket', 'ws_ticket');
        if (!ticket.ok) return ticket;
        const parsed = WsTicket.parse(ticket.value);
        return parsed.ok ? parsed : err({ path: 'ws_ticket.ticket', expected: 'non-empty ws ticket' });
      });
    },

    listWorkspaces() {
      return transport.requestJson('GET', '/api/v1/workspaces', undefined, (raw) => {
        const rec = asRecord(raw, 'workspaces');
        if (!rec.ok) return rec;
        return readArray(rec.value, 'workspaces', 'workspaces', decodeWorkspaceSummary);
      });
    },

    getTree(workspaceId) {
      return transport.requestJson('GET', `${workspacePath(workspaceId)}/tree`, undefined, (raw) =>
        decodeTreeSnapshot(raw, 'tree'),
      );
    },

    setEmergencyBrake(workspaceId, active) {
      return transport.requestJson(
        'PUT',
        `${workspacePath(workspaceId)}/emergency-brake`,
        { active, reason: null },
        (raw) => {
          const rec = asRecord(raw, 'emergency_brake');
          if (!rec.ok) return rec;
          const nowActive = readBoolean(rec.value, 'active', 'emergency_brake');
          if (!nowActive.ok) return nowActive;
          const nowReason = readNullableString(rec.value, 'reason', 'emergency_brake');
          if (!nowReason.ok) return nowReason;
          return ok({ active: nowActive.value, reason: nowReason.value });
        },
      );
    },

    createUnit(workspaceId, request) {
      return transport.requestJson(
        'POST',
        `${workspacePath(workspaceId)}/nodes/create`,
        request,
        (raw) => {
          const rec = asRecord(raw, 'nodes_create');
          if (!rec.ok) return rec;
          return readBrand(rec.value, 'node_id', 'nodes_create', parseNodeId);
        },
      );
    },

    createAuditor(workspaceId, request) {
      return transport.requestJson(
        'POST',
        `${workspacePath(workspaceId)}/auditor`,
        request,
        (raw) => {
          const rec = asRecord(raw, 'auditor_create');
          if (!rec.ok) return rec;
          return readBrand(rec.value, 'node_id', 'auditor_create', parseNodeId);
        },
      );
    },

    setUnitAgent(workspaceId, nodeId, agent) {
      return transport.requestJson('PUT', `${nodePath(workspaceId, nodeId)}/agent`, { agent }, () => ok(null));
    },

    setUnitModel(workspaceId, nodeId, model) {
      return transport.requestJson('PUT', `${nodePath(workspaceId, nodeId)}/model`, { model }, () => ok(null));
    },

    setUnitCodexAppListing(workspaceId, nodeId, listed) {
      return transport.requestJson('PUT', `${nodePath(workspaceId, nodeId)}/codex-app-listing`, { listed }, () => ok(null));
    },

    wakeNode(workspaceId, nodeId) {
      return transport.requestJson('POST', `${nodePath(workspaceId, nodeId)}/wake`, {}, (raw) => {
        const rec = asRecord(raw, 'wake');
        if (!rec.ok) return rec;
        const ptyId = readBrand(rec.value, 'pty_id', 'wake', parsePtyId);
        if (!ptyId.ok) return ptyId;
        const runtimeState = readEnum(rec.value, 'runtime_state', RUNTIME_STATES, 'wake');
        if (!runtimeState.ok) return runtimeState;
        const sessionId = readNullableString(rec.value, 'session_id', 'wake');
        if (!sessionId.ok) return sessionId;
        return ok({
          pty_id: ptyId.value,
          runtime_state: runtimeState.value,
          session_id: sessionId.value,
        });
      });
    },

    saveScreenshot(workspaceId, nodeId, request) {
      return transport.requestJson(
        'POST',
        `${nodePath(workspaceId, nodeId)}/screenshot`,
        request,
        (raw) => {
          const rec = asRecord(raw, 'screenshot');
          return rec.ok ? readString(rec.value, 'file_path', 'screenshot') : rec;
        },
      );
    },

    confirmTerminalReady(workspaceId, nodeId) {
      return transport.requestJson(
        'POST',
        `${nodePath(workspaceId, nodeId)}/confirm-terminal-ready`,
        {},
        (raw) => {
          const rec = asRecord(raw, 'confirm_terminal_ready');
          if (!rec.ok) return rec;
          const awaiting = readBoolean(rec.value, 'awaiting_boss_key', 'confirm_terminal_ready');
          if (!awaiting.ok) return awaiting;
          const queued = readNumber(rec.value, 'queued_terminal_messages', 'confirm_terminal_ready');
          if (!queued.ok) return queued;
          return ok({ awaiting_boss_key: awaiting.value, queued_terminal_messages: queued.value });
        },
      );
    },

    getCharter(workspaceId, nodeId) {
      return transport.requestJson(
        'GET',
        `${nodePath(workspaceId, nodeId)}/charter`,
        undefined,
        (raw) => decodeUnitCharter(raw, 'charter'),
      );
    },

    setCharter(workspaceId, nodeId, charterMd) {
      return transport.requestJson(
        'PUT',
        `${nodePath(workspaceId, nodeId)}/charter`,
        { charter_md: charterMd },
        (raw) => decodeUnitCharter(raw, 'charter'),
      );
    },

    setInstructions(workspaceId, nodeId, instructionsMd) {
      return transport.requestJson(
        'PUT',
        `${nodePath(workspaceId, nodeId)}/instructions`,
        { instructions_md: instructionsMd },
        (raw) => decodeUnitCharter(raw, 'instructions'),
      );
    },

    listMessages(workspaceId, nodeId, limit) {
      const query = new URLSearchParams({ node: nodeId, limit: String(limit) });
      return transport.requestJson(
        'GET',
        `${workspacePath(workspaceId)}/messages?${query.toString()}`,
        undefined,
        (raw) => {
          const rec = asRecord(raw, 'messages');
          if (!rec.ok) return rec;
          return readArray(rec.value, 'messages', 'messages', decodeUnitMessage);
        },
      );
    },

    sendBossMessage(workspaceId, nodeId, message) {
      return transport.requestJson(
        'POST',
        `${nodePath(workspaceId, nodeId)}/boss-message`,
        { message },
        (raw) => decodeBossMessageOutcome(raw, 'boss_message'),
      );
    },

    translateTexts(workspaceId, request, signal) {
      return transport.requestJson(
        'POST',
        `${workspacePath(workspaceId)}/translate`,
        request,
        (raw) => {
          const rec = asRecord(raw, 'translate');
          if (!rec.ok) return rec;
          return readArray(rec.value, 'items', 'translate', decodeTranslatedTextItem);
        },
        true,
        signal,
      );
    },

    listReplies(workspaceId, nodeId, limit, translate) {
      const query = new URLSearchParams({
        limit: String(limit),
        translate: translate ? 'true' : 'false',
      });
      return transport.requestJson(
        'GET',
        `${nodePath(workspaceId, nodeId)}/replies?${query.toString()}`,
        undefined,
        (raw) => decodeUnitRepliesSnapshot(raw, 'replies'),
      );
    },

    listWorkspaceDocs(workspaceId) {
      return transport.requestJson(
        'GET',
        `${workspacePath(workspaceId)}/docs`,
        undefined,
        (raw) => {
          const rec = asRecord(raw, 'docs');
          if (!rec.ok) return rec;
          return readArray(rec.value, 'files', 'docs', decodeWorkspaceDocFile);
        },
      );
    },

    translateDocument(workspaceId, request) {
      return transport.requestJson(
        'POST',
        `${workspacePath(workspaceId)}/translate-document`,
        request,
        (raw) => decodeTranslatedDocument(raw, 'translate_document'),
      );
    },

    listTickets(workspaceId) {
      return transport.requestJson(
        'GET',
        `${workspacePath(workspaceId)}/tickets`,
        undefined,
        (raw) => {
          const rec = asRecord(raw, 'tickets');
          if (!rec.ok) return rec;
          return readArray(rec.value, 'tickets', 'tickets', decodeTicket);
        },
      );
    },

    getTicketDetail(workspaceId, ticketId) {
      return transport.requestJson(
        'GET',
        `${workspacePath(workspaceId)}/tickets/${encodeURIComponent(ticketId)}`,
        undefined,
        (raw) => decodeTicketDetail(raw, 'ticket_detail'),
      );
    },

    createTicket(workspaceId, request) {
      return transport.requestJson(
        'POST',
        `${workspacePath(workspaceId)}/tickets`,
        request,
        (raw) => {
          const rec = asRecord(raw, 'ticket_create');
          if (!rec.ok) return rec;
          return decodeTicket(rec.value['ticket'], 'ticket_create.ticket');
        },
      );
    },

    updateTicket(workspaceId, ticketId, patch) {
      return transport.requestJson(
        'PATCH',
        `${workspacePath(workspaceId)}/tickets/${encodeURIComponent(ticketId)}`,
        patch,
        (raw) => {
          const rec = asRecord(raw, 'ticket_update');
          if (!rec.ok) return rec;
          return decodeTicket(rec.value['ticket'], 'ticket_update.ticket');
        },
      );
    },

    addTicketComment(workspaceId, ticketId, body) {
      return transport.requestJson(
        'POST',
        `${workspacePath(workspaceId)}/tickets/${encodeURIComponent(ticketId)}/comments`,
        { body },
        (raw) => {
          const rec = asRecord(raw, 'ticket_comment');
          if (!rec.ok) return rec;
          const comment = decodeTicketComment(rec.value['comment'], 'ticket_comment.comment');
          if (!comment.ok) return comment;
          const ticket = decodeTicket(rec.value['ticket'], 'ticket_comment.ticket');
          if (!ticket.ok) return ticket;
          return ok({ comment: comment.value, ticket: ticket.value });
        },
      );
    },
  };
}
