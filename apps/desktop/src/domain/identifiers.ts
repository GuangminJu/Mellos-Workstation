import { err, ok, type Result } from './result';

declare const brandSymbol: unique symbol;

type Brand<T, Name extends string> = T & { readonly [brandSymbol]: Name };

export type WorkspaceId = Brand<string, 'WorkspaceId'>;
export type NodeId = Brand<string, 'NodeId'>;
export type MessageId = Brand<string, 'MessageId'>;
export type TicketId = Brand<string, 'TicketId'>;
export type TicketCommentId = Brand<string, 'TicketCommentId'>;
export type PtyId = Brand<string, 'PtyId'>;
export type IsoTimestamp = Brand<string, 'IsoTimestamp'>;

export interface IdentifierError {
  readonly kind: 'empty_identifier' | 'invalid_control_chars' | 'not_a_timestamp';
  readonly field: string;
}

function parseNonEmptyText(raw: string, field: string): Result<string, IdentifierError> {
  const trimmed = raw.trim();
  if (trimmed.length === 0) {
    return err({ kind: 'empty_identifier', field });
  }
  if (/[\0\r\n]/.test(trimmed)) {
    return err({ kind: 'invalid_control_chars', field });
  }
  return ok(trimmed);
}

function parseBrand<T extends string>(raw: string, field: string): Result<T, IdentifierError> {
  const parsed = parseNonEmptyText(raw, field);
  return parsed.ok ? ok(parsed.value as T) : parsed;
}

export const parseWorkspaceId = (raw: string, field = 'workspace_id') =>
  parseBrand<WorkspaceId>(raw, field);
export const parseNodeId = (raw: string, field = 'node_id') => parseBrand<NodeId>(raw, field);
export const parseMessageId = (raw: string, field = 'id') => parseBrand<MessageId>(raw, field);
export const parseTicketId = (raw: string, field = 'id') => parseBrand<TicketId>(raw, field);
export const parseTicketCommentId = (raw: string, field = 'id') =>
  parseBrand<TicketCommentId>(raw, field);
export const parsePtyId = (raw: string, field = 'pty_id') => parseBrand<PtyId>(raw, field);

export function parseIsoTimestamp(
  raw: string,
  field = 'timestamp',
): Result<IsoTimestamp, IdentifierError> {
  const parsed = parseNonEmptyText(raw, field);
  if (!parsed.ok) return parsed;
  if (Number.isNaN(Date.parse(parsed.value))) {
    return err({ kind: 'not_a_timestamp', field });
  }
  return ok(parsed.value as IsoTimestamp);
}

class Secret {
  readonly #value: string;

  protected constructor(value: string) {
    this.#value = value;
  }

  protected reveal(): string {
    return this.#value;
  }

  public toString(): string {
    return '[REDACTED]';
  }

  public toJSON(): string {
    return '[REDACTED]';
  }
}

export class DaemonKey extends Secret {
  public static parse(raw: string): Result<DaemonKey, IdentifierError> {
    const parsed = parseNonEmptyText(raw, 'daemon_key');
    return parsed.ok ? ok(new DaemonKey(parsed.value)) : parsed;
  }

  public toHeaderValue(): string {
    return this.reveal();
  }
}

export class WsTicket extends Secret {
  public static parse(raw: string): Result<WsTicket, IdentifierError> {
    const parsed = parseNonEmptyText(raw, 'ticket');
    return parsed.ok ? ok(new WsTicket(parsed.value)) : parsed;
  }

  public toQueryValue(): string {
    return this.reveal();
  }
}
