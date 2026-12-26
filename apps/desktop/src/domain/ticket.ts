import type {
  IsoTimestamp,
  NodeId,
  TicketCommentId,
  TicketId,
  WorkspaceId,
} from './identifiers';
import type { UnitTree } from './tree';

export const TICKET_STATUSES = ['open', 'in_progress', 'in_review', 'done', 'cancelled'] as const;
export type TicketStatus = (typeof TICKET_STATUSES)[number];

export const TICKET_PRIORITIES = ['urgent', 'high', 'normal', 'low'] as const;
export type TicketPriority = (typeof TICKET_PRIORITIES)[number];

export type TicketActor =
  | { readonly kind: 'boss' }
  | { readonly kind: 'unit'; readonly node_id: NodeId };

export interface TicketChildProgress {
  readonly total: number;
  readonly done: number;
  readonly in_review: number;
  readonly in_progress: number;
  readonly open: number;
  readonly cancelled: number;
}

export interface Ticket {
  readonly id: TicketId;
  readonly workspace_id: WorkspaceId;
  readonly number: number;
  readonly parent_id: TicketId | null;
  readonly title: string;
  readonly description: string;
  readonly status: TicketStatus;
  readonly priority: TicketPriority;
  readonly assignee: NodeId;
  readonly created_by: TicketActor;
  readonly created_at: IsoTimestamp;
  readonly updated_at: IsoTimestamp;
  readonly closed_at: IsoTimestamp | null;
  readonly child_progress: TicketChildProgress;
  readonly comment_count: number;
}

export interface TicketComment {
  readonly id: TicketCommentId;
  readonly ticket_id: TicketId;
  readonly author: TicketActor;
  readonly body: string;
  readonly created_at: IsoTimestamp;
}

export interface TicketDetail {
  readonly ticket: Ticket;
  readonly comments: readonly TicketComment[];
  readonly children: readonly Ticket[];
}

export interface CreateTicketInput {
  readonly title: string;
  readonly description?: string;
  readonly assignee: NodeId;
  readonly priority?: TicketPriority;
  readonly parent_id?: TicketId | null;
}

export interface UpdateTicketInput {
  readonly title?: string;
  readonly description?: string;
  readonly status?: TicketStatus;
  readonly priority?: TicketPriority;
  readonly assignee?: NodeId;
  readonly parent_id?: TicketId | '';
  readonly comment?: string;
}

export interface TicketTreeRow {
  readonly ticket: Ticket;
  readonly depth: number;
}

export function isTicketTerminal(status: TicketStatus): boolean {
  return status === 'done' || status === 'cancelled';
}

export function isTicketActive(status: TicketStatus): boolean {
  return !isTicketTerminal(status);
}

export function countActiveTickets(tickets: readonly Ticket[]): number {
  return tickets.filter((ticket) => isTicketActive(ticket.status)).length;
}

export function countInReviewTickets(tickets: readonly Ticket[]): number {
  return tickets.filter((ticket) => ticket.status === 'in_review').length;
}

const PRIORITY_RANK: Record<TicketPriority, number> = {
  urgent: 3,
  high: 2,
  normal: 1,
  low: 0,
};

const STATUS_SORT_RANK: Record<TicketStatus, number> = {
  in_review: 0,
  in_progress: 1,
  open: 2,
  done: 3,
  cancelled: 4,
};

export function compareTickets(a: Ticket, b: Ticket): number {
  const statusDiff = STATUS_SORT_RANK[a.status] - STATUS_SORT_RANK[b.status];
  if (statusDiff !== 0) return statusDiff;
  const priorityDiff = PRIORITY_RANK[b.priority] - PRIORITY_RANK[a.priority];
  if (priorityDiff !== 0) return priorityDiff;
  const timeDiff = Date.parse(b.updated_at) - Date.parse(a.updated_at);
  if (timeDiff !== 0) return timeDiff;
  return b.number - a.number;
}

/** Collects `rootNodeId` and every descendant unit id in `tree`. */
export function collectSubtreeUnitIds(tree: UnitTree, rootNodeId: NodeId): ReadonlySet<NodeId> {
  const visited = new Set<NodeId>();
  const stack: NodeId[] = [rootNodeId];
  while (stack.length > 0) {
    const current = stack.pop();
    if (!current || visited.has(current)) continue;
    visited.add(current);
    const node = tree.nodes.find((candidate) => candidate.id === current);
    if (node) {
      for (const child of node.children) {
        stack.push(child);
      }
    }
  }
  return visited;
}

/**
 * Arranges tickets as a flattened hierarchy so child tickets render directly indented under their
 * parent whenever that parent is also present in `tickets`.
 */
export function buildTicketTreeRows(tickets: readonly Ticket[]): readonly TicketTreeRow[] {
  const byId = new Map(tickets.map((ticket) => [ticket.id, ticket]));
  const childrenByParent = new Map<TicketId, Ticket[]>();
  const roots: Ticket[] = [];

  for (const ticket of tickets) {
    if (ticket.parent_id && byId.has(ticket.parent_id)) {
      const siblings = childrenByParent.get(ticket.parent_id) ?? [];
      siblings.push(ticket);
      childrenByParent.set(ticket.parent_id, siblings);
    } else {
      roots.push(ticket);
    }
  }

  roots.sort(compareTickets);
  for (const children of childrenByParent.values()) {
    children.sort(compareTickets);
  }

  const rows: TicketTreeRow[] = [];
  const visited = new Set<TicketId>();

  function visit(ticket: Ticket, depth: number) {
    if (visited.has(ticket.id)) return;
    visited.add(ticket.id);
    rows.push({ ticket, depth });
    const children = childrenByParent.get(ticket.id) ?? [];
    for (const child of children) {
      visit(child, depth + 1);
    }
  }

  for (const root of roots) {
    visit(root, 0);
  }
  return rows;
}
