import type { NodeId, TicketId, WorkspaceId } from './identifiers';
import type { UnitMessage } from './message';
import type { Ticket, TicketComment } from './ticket';
import type { TranslationUpdatePayload, UnitReply } from './translation';
import type { UnitRuntimePatch, UnitTree } from './tree';

export type ServerEvent =
  | { readonly type: 'TreeUpdated'; readonly tree: UnitTree }
  | { readonly type: 'NodeRuntimeChanged'; readonly node_id: NodeId; readonly patch: UnitRuntimePatch }
  | { readonly type: 'MessageSent'; readonly message: UnitMessage }
  | {
      readonly type: 'EmergencyBrakeChanged';
      readonly active: boolean;
      readonly reason: string | null;
    }
  | { readonly type: 'NodeReplyUpdated'; readonly node_id: NodeId; readonly reply: UnitReply }
  | { readonly type: 'TranslationUpdated'; readonly update: TranslationUpdatePayload }
  | { readonly type: 'TicketUpdated'; readonly ticket: Ticket }
  | { readonly type: 'TicketCommentAdded'; readonly ticket_id: TicketId; readonly comment: TicketComment };

export interface ServerEventEnvelope {
  readonly workspace_id: WorkspaceId;
  readonly event: ServerEvent;
}

/** What the events stream sends: a workspace event, or the answer to this client's own ping. */
export type EventsFrame =
  | { readonly kind: 'event'; readonly envelope: ServerEventEnvelope }
  | { readonly kind: 'pong' };
