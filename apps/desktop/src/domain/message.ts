import type { IsoTimestamp, MessageId, NodeId } from './identifiers';

export const MESSAGE_DIRECTIONS = ['up', 'down'] as const;

/** `up` is a unit telling its superior, `down` a unit telling one of its subordinates. */
export type MessageDirection = (typeof MESSAGE_DIRECTIONS)[number];

export interface UnitMessage {
  readonly id: MessageId;
  readonly from_node: NodeId;
  readonly to_node: NodeId;
  readonly direction: MessageDirection;
  readonly body: string;
  readonly created_at: IsoTimestamp;
}

export function involvesUnit(message: UnitMessage, nodeId: NodeId): boolean {
  return message.from_node === nodeId || message.to_node === nodeId;
}
