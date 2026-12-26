import type { EventsFrame, ServerEvent } from '../domain/events';
import { parseNodeId, parseTicketId, parseWorkspaceId } from '../domain/identifiers';
import { ok, type Result } from '../domain/result';
import {
  asRecord,
  readBoolean,
  readBrand,
  readEnum,
  readNullableString,
  type DecodeError,
} from './decodePrimitives';
import { decodeTicket, decodeTicketComment } from './ticketDecoders';
import { decodeTranslationUpdatePayload, decodeUnitReply } from './translationDecoders';
import { decodeUnitMessage, decodeUnitRuntimePatch, decodeUnitTree } from './treeDecoders';

function decodeServerEvent(raw: unknown, path: string): Result<ServerEvent, DecodeError> {
  const rec = asRecord(raw, path);
  if (!rec.ok) return rec;
  const type = readEnum(
    rec.value,
    'type',
    [
      'TreeUpdated',
      'NodeRuntimeChanged',
      'MessageSent',
      'EmergencyBrakeChanged',
      'NodeReplyUpdated',
      'TranslationUpdated',
      'TicketUpdated',
      'TicketCommentAdded',
    ] as const,
    path,
  );
  if (!type.ok) return type;

  switch (type.value) {
    case 'TreeUpdated': {
      const tree = decodeUnitTree(rec.value, path);
      if (!tree.ok) return tree;
      return ok({ type: 'TreeUpdated', tree: tree.value });
    }
    case 'NodeRuntimeChanged': {
      const nodeId = readBrand(rec.value, 'node_id', path, parseNodeId);
      if (!nodeId.ok) return nodeId;
      const patch = decodeUnitRuntimePatch(rec.value, path);
      if (!patch.ok) return patch;
      return ok({ type: 'NodeRuntimeChanged', node_id: nodeId.value, patch: patch.value });
    }
    case 'MessageSent': {
      const message = decodeUnitMessage(rec.value['message'], `${path}.message`);
      if (!message.ok) return message;
      return ok({ type: 'MessageSent', message: message.value });
    }
    case 'EmergencyBrakeChanged': {
      const active = readBoolean(rec.value, 'active', path);
      if (!active.ok) return active;
      const reason = readNullableString(rec.value, 'reason', path);
      if (!reason.ok) return reason;
      return ok({
        type: 'EmergencyBrakeChanged',
        active: active.value,
        reason: reason.value,
      });
    }
    case 'NodeReplyUpdated': {
      const nodeId = readBrand(rec.value, 'node_id', path, parseNodeId);
      if (!nodeId.ok) return nodeId;
      const reply = decodeUnitReply(rec.value['reply'], `${path}.reply`);
      if (!reply.ok) return reply;
      return ok({ type: 'NodeReplyUpdated', node_id: nodeId.value, reply: reply.value });
    }
    case 'TranslationUpdated': {
      const update = decodeTranslationUpdatePayload(rec.value, path);
      if (!update.ok) return update;
      return ok({ type: 'TranslationUpdated', update: update.value });
    }
    case 'TicketUpdated': {
      const ticket = decodeTicket(rec.value['ticket'], `${path}.ticket`);
      if (!ticket.ok) return ticket;
      return ok({ type: 'TicketUpdated', ticket: ticket.value });
    }
    case 'TicketCommentAdded': {
      const ticketId = readBrand(rec.value, 'ticket_id', path, parseTicketId);
      if (!ticketId.ok) return ticketId;
      const comment = decodeTicketComment(rec.value['comment'], `${path}.comment`);
      if (!comment.ok) return comment;
      return ok({
        type: 'TicketCommentAdded',
        ticket_id: ticketId.value,
        comment: comment.value,
      });
    }
  }
}

export function decodeEventsFrame(raw: unknown): Result<EventsFrame, DecodeError> {
  const rec = asRecord(raw, 'ws');
  if (!rec.ok) return rec;
  if (rec.value['type'] === 'Pong') {
    return ok({ kind: 'pong' });
  }
  const workspaceId = readBrand(rec.value, 'workspace_id', 'ws', parseWorkspaceId);
  if (!workspaceId.ok) return workspaceId;
  const event = decodeServerEvent(rec.value['event'], 'ws.event');
  if (!event.ok) return event;
  return ok({ kind: 'event', envelope: { workspace_id: workspaceId.value, event: event.value } });
}
