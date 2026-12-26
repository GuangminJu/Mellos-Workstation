import type { ServerEventEnvelope } from '../domain/events';
import type { NodeId, TicketId, WorkspaceId } from '../domain/identifiers';
import { involvesUnit, type UnitMessage } from '../domain/message';
import { compareTickets, type Ticket, type TicketComment, type TicketDetail } from '../domain/ticket';
import {
  findUnit,
  rootUnit,
  type TreeSnapshot,
  type UnitCharter,
  type UnitRuntimePatch,
} from '../domain/tree';
import type { WorkspaceSummary } from '../domain/workspace';

export interface Notice {
  readonly kind: 'info' | 'error';
  readonly text: string;
}

export interface WorkstationState {
  readonly connectionPhase: 'connecting' | 'connected' | 'offline' | 'preview';
  readonly connectionDetail: string | null;
  readonly daemonVersion: string | null;
  readonly workspaces: readonly WorkspaceSummary[];
  readonly activeWorkspaceId: WorkspaceId | null;
  readonly tree: TreeSnapshot | null;
  readonly selectedNodeId: NodeId | null;
  /** Messages from or to the selected unit, newest first. */
  readonly selectedMessages: readonly UnitMessage[];
  readonly selectedCharter: UnitCharter | null;
  readonly tickets: readonly Ticket[];
  readonly ticketCommentsById: ReadonlyMap<TicketId, readonly TicketComment[]>;
  readonly lastNotice: Notice | null;
}

export const INITIAL_WORKSTATION_STATE: WorkstationState = {
  connectionPhase: 'connecting',
  connectionDetail: null,
  daemonVersion: null,
  workspaces: [],
  activeWorkspaceId: null,
  tree: null,
  selectedNodeId: null,
  selectedMessages: [],
  selectedCharter: null,
  tickets: [],
  ticketCommentsById: new Map(),
  lastNotice: null,
};

export function withNotice(state: WorkstationState, kind: Notice['kind'], text: string): WorkstationState {
  return { ...state, lastNotice: { kind, text } };
}

export function enterWorkspace(state: WorkstationState, workspaceId: WorkspaceId): WorkstationState {
  return {
    ...state,
    activeWorkspaceId: workspaceId,
    tree: null,
    selectedNodeId: null,
    selectedMessages: [],
    selectedCharter: null,
    tickets: [],
    ticketCommentsById: new Map(),
  };
}

export function selectUnit(state: WorkstationState, nodeId: NodeId | null): WorkstationState {
  if (nodeId === state.selectedNodeId) return state;
  return { ...state, selectedNodeId: nodeId, selectedMessages: [], selectedCharter: null };
}

/** Shows `tree`, keeping the selection when that unit still exists and choosing `preferred` or the root otherwise. */
export function showTree(
  state: WorkstationState,
  tree: TreeSnapshot,
  preferred: NodeId | null = null,
): WorkstationState {
  const chosen =
    findUnit(tree, preferred) ?? findUnit(tree, state.selectedNodeId) ?? rootUnit(tree);
  return selectUnit({ ...state, tree }, chosen?.id ?? null);
}

export function patchUnit(
  state: WorkstationState,
  nodeId: NodeId,
  patch: UnitRuntimePatch,
): WorkstationState {
  if (!state.tree) return state;
  return {
    ...state,
    tree: {
      ...state.tree,
      nodes: state.tree.nodes.map((node) => (node.id === nodeId ? { ...node, ...patch } : node)),
    },
  };
}

function newestFirst(messages: readonly UnitMessage[]): readonly UnitMessage[] {
  const byId = new Map(messages.map((message) => [message.id, message]));
  return [...byId.values()].sort((a, b) => Date.parse(b.created_at) - Date.parse(a.created_at));
}

/** Adds what the daemon holds for `nodeId`; a message that arrived live while it was being fetched stays. */
export function showMessages(
  state: WorkstationState,
  nodeId: NodeId,
  messages: readonly UnitMessage[],
): WorkstationState {
  if (state.selectedNodeId !== nodeId) return state;
  return { ...state, selectedMessages: newestFirst([...state.selectedMessages, ...messages]) };
}

export function showCharter(state: WorkstationState, charter: UnitCharter): WorkstationState {
  if (state.selectedNodeId !== charter.node_id) return state;
  return { ...state, selectedCharter: charter };
}

export function showTickets(state: WorkstationState, tickets: readonly Ticket[]): WorkstationState {
  const byId = new Map(tickets.map((ticket) => [ticket.id, ticket]));
  return { ...state, tickets: [...byId.values()].sort(compareTickets) };
}

export function upsertTicket(state: WorkstationState, ticket: Ticket): WorkstationState {
  const byId = new Map(state.tickets.map((item) => [item.id, item]));
  byId.set(ticket.id, ticket);
  return { ...state, tickets: [...byId.values()].sort(compareTickets) };
}

export function showTicketDetail(state: WorkstationState, detail: TicketDetail): WorkstationState {
  const byId = new Map(state.tickets.map((item) => [item.id, item]));
  byId.set(detail.ticket.id, detail.ticket);
  for (const child of detail.children) {
    byId.set(child.id, child);
  }
  const commentsById = new Map(state.ticketCommentsById);
  commentsById.set(detail.ticket.id, detail.comments);
  return {
    ...state,
    tickets: [...byId.values()].sort(compareTickets),
    ticketCommentsById: commentsById,
  };
}

export function appendTicketComment(
  state: WorkstationState,
  ticketId: TicketId,
  comment: TicketComment,
): WorkstationState {
  const existing = state.ticketCommentsById.get(ticketId);
  if (!existing) return state;
  if (existing.some((item) => item.id === comment.id)) return state;
  const commentsById = new Map(state.ticketCommentsById);
  commentsById.set(ticketId, [...existing, comment]);
  return { ...state, ticketCommentsById: commentsById };
}

export function setEmergencyBrake(
  state: WorkstationState,
  workspaceId: WorkspaceId,
  active: boolean,
  reason: string | null,
): WorkstationState {
  return mapWorkspace(state, (workspace) =>
    workspace.id === workspaceId
      ? { ...workspace, emergency_brake_active: active, emergency_brake_reason: reason }
      : workspace,
  );
}

function mapWorkspace(
  state: WorkstationState,
  change: (workspace: WorkspaceSummary) => WorkspaceSummary,
): WorkstationState {
  return {
    ...state,
    workspaces: state.workspaces.map(change),
    tree: state.tree ? { ...state.tree, workspace: change(state.tree.workspace) } : null,
  };
}

export function projectServerEvent(
  state: WorkstationState,
  envelope: ServerEventEnvelope,
): WorkstationState {
  const event = envelope.event;
  if (event.type === 'EmergencyBrakeChanged') {
    return setEmergencyBrake(
      state,
      envelope.workspace_id,
      event.active,
      event.reason,
    );
  }
  if (envelope.workspace_id !== state.activeWorkspaceId) return state;

  switch (event.type) {
    case 'TreeUpdated':
      return state.tree ? showTree(state, { ...state.tree, ...event.tree }) : state;
    case 'NodeRuntimeChanged':
      return patchUnit(state, event.node_id, event.patch);
    case 'MessageSent':
      return state.selectedNodeId && involvesUnit(event.message, state.selectedNodeId)
        ? showMessages(state, state.selectedNodeId, [event.message])
        : state;
    case 'NodeReplyUpdated':
    case 'TranslationUpdated':
      return state;
    case 'TicketUpdated':
      return upsertTicket(state, event.ticket);
    case 'TicketCommentAdded':
      return appendTicketComment(state, event.ticket_id, event.comment);
  }
}
