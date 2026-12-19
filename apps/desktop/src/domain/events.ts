import type { NodeId, WorkspaceId } from './identifiers';
import type { UnitMessage } from './message';
import type { UnitRuntimePatch, UnitTree } from './tree';

export type ServerEvent =
  | { readonly type: 'TreeUpdated'; readonly tree: UnitTree }
  | { readonly type: 'NodeRuntimeChanged'; readonly node_id: NodeId; readonly patch: UnitRuntimePatch }
  | { readonly type: 'MessageSent'; readonly message: UnitMessage }
  | {
      readonly type: 'EmergencyBrakeChanged';
      readonly active: boolean;
      readonly reason: string | null;
    };

export interface ServerEventEnvelope {
  readonly workspace_id: WorkspaceId;
  readonly event: ServerEvent;
}

/** What the events stream sends: a workspace event, or the answer to this client's own ping. */
export type EventsFrame =
  | { readonly kind: 'event'; readonly envelope: ServerEventEnvelope }
  | { readonly kind: 'pong' };
