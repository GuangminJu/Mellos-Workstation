import { describe, expect, it, vi } from 'vitest';
import { createHttpDaemonClient } from '../api/daemonClient';
import { decodeEventsFrame } from '../api/eventDecoders';
import { decodeTicket, decodeTicketDetail } from '../api/ticketDecoders';
import type { ServerEvent } from '../domain/events';
import {
  parseNodeId,
  parseTicketId,
  parseWorkspaceId,
  type IsoTimestamp,
  type NodeId,
  type TicketCommentId,
  type TicketId,
  type WorkspaceId,
} from '../domain/identifiers';
import {
  buildTicketTreeRows,
  collectSubtreeUnitIds,
  countActiveTickets,
  countInReviewTickets,
  type Ticket,
  type TicketComment,
} from '../domain/ticket';
import type { TreeSnapshot, UnitNode } from '../domain/tree';
import {
  INITIAL_WORKSTATION_STATE,
  appendTicketComment,
  projectServerEvent,
  showTicketDetail,
  showTickets,
  showTree,
  upsertTicket,
  type WorkstationState,
} from '../state/workstationState';

const WS = 'ws_1' as WorkspaceId;
const ROOT = '.' as NodeId;
const SOURCE = 'source' as NodeId;
const CORE = 'source/core' as NodeId;

function unit(id: NodeId, parent: NodeId | null, children: readonly NodeId[]): UnitNode {
  return {
    id,
    parent_id: parent,
    children,
    rel_dir: id === ROOT ? '' : id,
    display_name: id,
    role: 'standard',
    listed_in_codex_app: false,
    agent: 'claude',
    model: null,
    runtime_state: 'Dormant',
    status_summary: null,
    status_at: null,
    active_pty_id: null,
    awaiting_boss_key: false,
    queued_terminal_messages: 0,
    session_id: null,
  };
}

const TREE: TreeSnapshot = {
  workspace: {
    id: WS,
    name: 'GTA7',
    repo_root: 'C:/GTA7',
    emergency_brake_active: false,
    emergency_brake_reason: null,
  },
  nodes: [unit(ROOT, null, [SOURCE]), unit(SOURCE, ROOT, [CORE]), unit(CORE, SOURCE, [])],
  unmanaged_dirs: [],
  topology_error: null,
};

function makeTicket(overrides: Partial<Ticket> & Pick<Ticket, 'id' | 'number' | 'title'>): Ticket {
  return {
    workspace_id: WS,
    parent_id: null,
    description: '',
    status: 'open',
    priority: 'normal',
    assignee: SOURCE,
    created_by: { kind: 'boss' },
    created_at: '2026-12-26T08:00:00Z' as IsoTimestamp,
    updated_at: '2026-12-26T08:00:00Z' as IsoTimestamp,
    closed_at: null,
    child_progress: { total: 0, done: 0, in_review: 0, in_progress: 0, open: 0, cancelled: 0 },
    comment_count: 0,
    ...overrides,
  };
}

function makeWireTicket(overrides: Record<string, unknown> = {}) {
  return {
    id: 'tkt_001',
    workspace_id: 'ws_1',
    number: 1,
    parent_id: null,
    title: 'Implement combat slot table',
    description: 'Replace weapon slot special cases.',
    status: 'in_progress',
    priority: 'high',
    assignee: 'source',
    created_by: { kind: 'boss' },
    created_at: '2026-12-26T08:00:00Z',
    updated_at: '2026-12-26T08:30:00Z',
    closed_at: null,
    child_progress: { total: 2, done: 1, in_review: 1, in_progress: 0, open: 0, cancelled: 0 },
    comment_count: 1,
    ...overrides,
  };
}

function makeWireComment(overrides: Record<string, unknown> = {}) {
  return {
    id: 'tcmt_001',
    ticket_id: 'tkt_001',
    author: { kind: 'unit', node_id: 'source/core' },
    body: 'Slot table PR is ready for review.',
    created_at: '2026-12-26T08:35:00Z',
    ...overrides,
  };
}

function openedState(): WorkstationState {
  return showTree({ ...INITIAL_WORKSTATION_STATE, activeWorkspaceId: WS }, TREE, SOURCE);
}

function apply(state: WorkstationState, event: ServerEvent, workspaceId = WS): WorkstationState {
  return projectServerEvent(state, { workspace_id: workspaceId, event });
}

describe('ticket wire decoding and client requests', () => {
  it('decodes ticket, ticket detail, and live ticket events', () => {
    const decoded = decodeTicket(makeWireTicket(), 'ticket');
    expect(decoded.ok).toBe(true);
    if (!decoded.ok) return;
    expect(decoded.value.number).toBe(1);
    expect(decoded.value.child_progress.done).toBe(1);
    expect(decoded.value.created_by).toEqual({ kind: 'boss' });

    const detail = decodeTicketDetail(
      {
        ticket: makeWireTicket(),
        comments: [makeWireComment()],
        children: [makeWireTicket({ id: 'tkt_002', number: 2, parent_id: 'tkt_001', status: 'done' })],
      },
      'detail',
    );
    expect(detail.ok).toBe(true);
    if (!detail.ok) return;
    expect(detail.value.comments).toHaveLength(1);
    expect(detail.value.children).toHaveLength(1);

    const updatedFrame = decodeEventsFrame({
      seq: 10,
      timestamp: 1_798_270_000_000,
      workspace_id: 'ws_1',
      event: { type: 'TicketUpdated', ticket: makeWireTicket({ status: 'in_review' }) },
    });
    expect(updatedFrame.ok).toBe(true);
    if (!updatedFrame.ok || updatedFrame.value.kind !== 'event') return;
    expect(updatedFrame.value.envelope.event.type).toBe('TicketUpdated');

    const commentFrame = decodeEventsFrame({
      seq: 11,
      timestamp: 1_798_270_001_000,
      workspace_id: 'ws_1',
      event: {
        type: 'TicketCommentAdded',
        ticket_id: 'tkt_001',
        comment: makeWireComment(),
      },
    });
    expect(commentFrame.ok).toBe(true);
    if (!commentFrame.ok || commentFrame.value.kind !== 'event') return;
    expect(commentFrame.value.envelope.event.type).toBe('TicketCommentAdded');
  });

  it('rejects malformed ticket status or actor payloads', () => {
    expect(decodeTicket(makeWireTicket({ status: 'archived' }), 'ticket').ok).toBe(false);
    expect(decodeTicket(makeWireTicket({ created_by: { kind: 'unit' } }), 'ticket').ok).toBe(false);
  });

  it('calls daemon ticket endpoints with expected paths and bodies', async () => {
    const calls: { url: string; method: string; body: unknown }[] = [];
    const fetchImpl = vi.fn(async (url: string | URL | Request, init?: RequestInit) => {
      const urlStr = String(url);
      calls.push({
        url: urlStr,
        method: init?.method ?? 'GET',
        body: typeof init?.body === 'string' ? JSON.parse(init.body) : null,
      });
      if (urlStr.endsWith('/comments')) {
        return new Response(
          JSON.stringify({ comment: makeWireComment(), ticket: makeWireTicket({ comment_count: 2 }) }),
          { status: 200 },
        );
      }
      if (urlStr.includes('/tickets/tkt_001') && (init?.method ?? 'GET') === 'GET') {
        return new Response(
          JSON.stringify({ ticket: makeWireTicket(), comments: [makeWireComment()], children: [] }),
          { status: 200 },
        );
      }
      if (init?.method === 'POST' || init?.method === 'PATCH') {
        return new Response(JSON.stringify({ ticket: makeWireTicket() }), { status: 200 });
      }
      return new Response(JSON.stringify({ tickets: [makeWireTicket()] }), { status: 200 });
    }) as typeof fetch;

    const client = createHttpDaemonClient({
      baseUrl: 'http://daemon',
      wsBaseUrl: 'ws://daemon',
      daemonKey: null,
      fetchImpl,
    });
    const ws = parseWorkspaceId('ws_1');
    const assignee = parseNodeId('source');
    const ticketId = parseTicketId('tkt_001');
    if (!ws.ok || !assignee.ok || !ticketId.ok) throw new Error('ids must parse');

    expect((await client.listTickets(ws.value)).ok).toBe(true);
    expect(
      (
        await client.createTicket(ws.value, {
          title: 'Ship ticket UI',
          assignee: assignee.value,
          priority: 'high',
        })
      ).ok,
    ).toBe(true);
    expect((await client.getTicketDetail(ws.value, ticketId.value)).ok).toBe(true);
    expect((await client.updateTicket(ws.value, ticketId.value, { status: 'done' })).ok).toBe(true);
    expect((await client.addTicketComment(ws.value, ticketId.value, 'Looks great')).ok).toBe(true);

    expect(calls.map((c) => `${c.method} ${c.url}`)).toEqual([
      'GET http://daemon/api/v1/workspaces/ws_1/tickets',
      'POST http://daemon/api/v1/workspaces/ws_1/tickets',
      'GET http://daemon/api/v1/workspaces/ws_1/tickets/tkt_001',
      'PATCH http://daemon/api/v1/workspaces/ws_1/tickets/tkt_001',
      'POST http://daemon/api/v1/workspaces/ws_1/tickets/tkt_001/comments',
    ]);
  });
});

describe('ticket tree ordering and workstation state projection', () => {
  it('groups children under their parent and orders by workflow stage then priority', () => {
    const parent = makeTicket({
      id: 'tkt_1' as TicketId,
      number: 1,
      title: 'Parent epic',
      status: 'in_progress',
      priority: 'normal',
    });
    const childDone = makeTicket({
      id: 'tkt_2' as TicketId,
      number: 2,
      parent_id: parent.id,
      title: 'Done subtask',
      status: 'done',
      priority: 'normal',
    });
    const childReview = makeTicket({
      id: 'tkt_3' as TicketId,
      number: 3,
      parent_id: parent.id,
      title: 'Review subtask',
      status: 'in_review',
      priority: 'high',
    });
    const openNormal = makeTicket({
      id: 'tkt_4' as TicketId,
      number: 4,
      title: 'Normal backlog',
      status: 'open',
      priority: 'normal',
    });
    const openUrgent = makeTicket({
      id: 'tkt_5' as TicketId,
      number: 5,
      title: 'Urgent bugfix',
      status: 'open',
      priority: 'urgent',
    });

    const rows = buildTicketTreeRows([childDone, openNormal, parent, openUrgent, childReview]);
    expect(rows.map((r) => `${r.depth}:#${r.ticket.number}`)).toEqual([
      '0:#1',
      '1:#3',
      '1:#2',
      '0:#5',
      '0:#4',
    ]);
    expect(countActiveTickets([parent, childDone, childReview, openNormal, openUrgent])).toBe(4);
    expect(countInReviewTickets([parent, childDone, childReview, openNormal, openUrgent])).toBe(1);
    expect([...collectSubtreeUnitIds(TREE, SOURCE)]).toEqual([SOURCE, CORE]);
  });

  it('upserts tickets and deduplicates comments across fetch and WebSocket events', () => {
    const t1 = makeTicket({
      id: 'tkt_1' as TicketId,
      number: 1,
      title: 'Initial',
      status: 'open',
      comment_count: 0,
    });
    const c1: TicketComment = {
      id: 'tcmt_1' as TicketCommentId,
      ticket_id: t1.id,
      author: { kind: 'boss' },
      body: 'Start today',
      created_at: '2026-12-26T08:10:00Z' as IsoTimestamp,
    };

    let state = showTickets(openedState(), [t1]);
    state = showTicketDetail(state, { ticket: t1, comments: [c1], children: [] });
    state = apply(state, {
      type: 'TicketUpdated',
      ticket: { ...t1, status: 'in_review', comment_count: 1 },
    });
    expect(state.tickets[0]?.status).toBe('in_review');

    // Duplicate comment is ignored, new comment is appended and count stays consistent.
    state = appendTicketComment(state, t1.id, c1);
    expect(state.ticketCommentsById.get(t1.id)).toHaveLength(1);

    const c2: TicketComment = {
      id: 'tcmt_2' as TicketCommentId,
      ticket_id: t1.id,
      author: { kind: 'unit', node_id: SOURCE },
      body: 'Ready for review',
      created_at: '2026-12-26T08:20:00Z' as IsoTimestamp,
    };
    state = apply(state, { type: 'TicketCommentAdded', ticket_id: t1.id, comment: c2 });
    expect(state.ticketCommentsById.get(t1.id)?.map((c) => c.id)).toEqual(['tcmt_1', 'tcmt_2']);

    // Event from another workspace is ignored.
    const otherWs = apply(
      state,
      { type: 'TicketUpdated', ticket: { ...t1, status: 'cancelled' } },
      'ws_other' as WorkspaceId,
    );
    expect(otherWs.tickets[0]?.status).toBe('in_review');

    // Direct upsert appends a brand-new ticket cleanly.
    const t2 = makeTicket({ id: 'tkt_2' as TicketId, number: 2, title: 'Follow-up' });
    state = upsertTicket(state, t2);
    expect(state.tickets.map((item) => item.id)).toEqual(['tkt_1', 'tkt_2']);
  });
});
