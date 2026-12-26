import {
  parseIsoTimestamp,
  parseNodeId,
  parseTicketCommentId,
  parseTicketId,
  parseWorkspaceId,
} from '../domain/identifiers';
import { err, ok, type Result } from '../domain/result';
import {
  TICKET_PRIORITIES,
  TICKET_STATUSES,
  type Ticket,
  type TicketActor,
  type TicketChildProgress,
  type TicketComment,
  type TicketDetail,
} from '../domain/ticket';
import {
  asRecord,
  readArray,
  readBrand,
  readEnum,
  readNullableBrand,
  readNumber,
  readString,
  type DecodeError,
} from './decodePrimitives';

function decodeTicketActor(raw: unknown, path: string): Result<TicketActor, DecodeError> {
  const rec = asRecord(raw, path);
  if (!rec.ok) return rec;
  const kind = readEnum(rec.value, 'kind', ['boss', 'unit'] as const, path);
  if (!kind.ok) return kind;
  if (kind.value === 'boss') {
    return ok({ kind: 'boss' });
  }
  const nodeId = readBrand(rec.value, 'node_id', path, parseNodeId);
  if (!nodeId.ok) return nodeId;
  return ok({ kind: 'unit', node_id: nodeId.value });
}

function decodeChildProgress(raw: unknown, path: string): Result<TicketChildProgress, DecodeError> {
  const rec = asRecord(raw, path);
  if (!rec.ok) return rec;
  const total = readNumber(rec.value, 'total', path);
  if (!total.ok) return total;
  const done = readNumber(rec.value, 'done', path);
  if (!done.ok) return done;
  const inReview = readNumber(rec.value, 'in_review', path);
  if (!inReview.ok) return inReview;
  const inProgress = readNumber(rec.value, 'in_progress', path);
  if (!inProgress.ok) return inProgress;
  const open = readNumber(rec.value, 'open', path);
  if (!open.ok) return open;
  const cancelled = readNumber(rec.value, 'cancelled', path);
  if (!cancelled.ok) return cancelled;
  return ok({
    total: total.value,
    done: done.value,
    in_review: inReview.value,
    in_progress: inProgress.value,
    open: open.value,
    cancelled: cancelled.value,
  });
}

export function decodeTicket(raw: unknown, path: string): Result<Ticket, DecodeError> {
  const rec = asRecord(raw, path);
  if (!rec.ok) return rec;
  const id = readBrand(rec.value, 'id', path, parseTicketId);
  if (!id.ok) return id;
  const workspaceId = readBrand(rec.value, 'workspace_id', path, parseWorkspaceId);
  if (!workspaceId.ok) return workspaceId;
  const number = readNumber(rec.value, 'number', path);
  if (!number.ok) return number;
  if (!Number.isInteger(number.value) || number.value < 1) {
    return err({ path: `${path}.number`, expected: 'positive integer ticket number' });
  }
  const parentId = readNullableBrand(rec.value, 'parent_id', path, parseTicketId);
  if (!parentId.ok) return parentId;
  const title = readString(rec.value, 'title', path);
  if (!title.ok) return title;
  const description = readString(rec.value, 'description', path);
  if (!description.ok) return description;
  const status = readEnum(rec.value, 'status', TICKET_STATUSES, path);
  if (!status.ok) return status;
  const priority = readEnum(rec.value, 'priority', TICKET_PRIORITIES, path);
  if (!priority.ok) return priority;
  const assignee = readBrand(rec.value, 'assignee', path, parseNodeId);
  if (!assignee.ok) return assignee;
  const createdBy = decodeTicketActor(rec.value['created_by'], `${path}.created_by`);
  if (!createdBy.ok) return createdBy;
  const createdAt = readBrand(rec.value, 'created_at', path, parseIsoTimestamp);
  if (!createdAt.ok) return createdAt;
  const updatedAt = readBrand(rec.value, 'updated_at', path, parseIsoTimestamp);
  if (!updatedAt.ok) return updatedAt;
  const closedAt = readNullableBrand(rec.value, 'closed_at', path, parseIsoTimestamp);
  if (!closedAt.ok) return closedAt;
  const childProgress = decodeChildProgress(rec.value['child_progress'], `${path}.child_progress`);
  if (!childProgress.ok) return childProgress;
  const commentCount = readNumber(rec.value, 'comment_count', path);
  if (!commentCount.ok) return commentCount;

  return ok({
    id: id.value,
    workspace_id: workspaceId.value,
    number: number.value,
    parent_id: parentId.value,
    title: title.value,
    description: description.value,
    status: status.value,
    priority: priority.value,
    assignee: assignee.value,
    created_by: createdBy.value,
    created_at: createdAt.value,
    updated_at: updatedAt.value,
    closed_at: closedAt.value,
    child_progress: childProgress.value,
    comment_count: commentCount.value,
  });
}

export function decodeTicketComment(
  raw: unknown,
  path: string,
): Result<TicketComment, DecodeError> {
  const rec = asRecord(raw, path);
  if (!rec.ok) return rec;
  const id = readBrand(rec.value, 'id', path, parseTicketCommentId);
  if (!id.ok) return id;
  const ticketId = readBrand(rec.value, 'ticket_id', path, parseTicketId);
  if (!ticketId.ok) return ticketId;
  const author = decodeTicketActor(rec.value['author'], `${path}.author`);
  if (!author.ok) return author;
  const body = readString(rec.value, 'body', path);
  if (!body.ok) return body;
  const createdAt = readBrand(rec.value, 'created_at', path, parseIsoTimestamp);
  if (!createdAt.ok) return createdAt;

  return ok({
    id: id.value,
    ticket_id: ticketId.value,
    author: author.value,
    body: body.value,
    created_at: createdAt.value,
  });
}

export function decodeTicketDetail(raw: unknown, path: string): Result<TicketDetail, DecodeError> {
  const rec = asRecord(raw, path);
  if (!rec.ok) return rec;
  const ticket = decodeTicket(rec.value['ticket'], `${path}.ticket`);
  if (!ticket.ok) return ticket;
  const comments = readArray(rec.value, 'comments', path, decodeTicketComment);
  if (!comments.ok) return comments;
  const children = readArray(rec.value, 'children', path, decodeTicket);
  if (!children.ok) return children;
  return ok({
    ticket: ticket.value,
    comments: comments.value,
    children: children.value,
  });
}
