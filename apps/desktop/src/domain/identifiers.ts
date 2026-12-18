import { err, ok, type Result } from './result';

declare const brandSymbol: unique symbol;

type Brand<T, Name extends string> = T & { readonly [brandSymbol]: Name };

export type WorkspaceId = Brand<string, 'WorkspaceId'>;
export type NodeId = Brand<string, 'NodeId'>;
export type ThoughtId = Brand<string, 'ThoughtId'>;
export type WorkOrderId = Brand<string, 'WorkOrderId'>;
export type OrderGroupId = Brand<string, 'OrderGroupId'>;
export type WaiverId = Brand<string, 'WaiverId'>;
export type ApprovalId = Brand<string, 'ApprovalId'>;
export type PtyId = Brand<string, 'PtyId'>;
export type BuildRunId = Brand<string, 'BuildRunId'>;
export type AttachmentId = Brand<string, 'AttachmentId'>;
export type IsoTimestamp = Brand<string, 'IsoTimestamp'>;

export interface IdentifierError {
  readonly kind: 'empty_identifier' | 'invalid_control_chars';
  readonly field: string;
}

function parseNonEmptyBrand<T extends string>(
  raw: string,
  field: string,
): Result<T, IdentifierError> {
  const trimmed = raw.trim();
  if (trimmed.length === 0) {
    return err({ kind: 'empty_identifier', field });
  }
  if (/[\0\r\n]/.test(trimmed)) {
    return err({ kind: 'invalid_control_chars', field });
  }
  return ok(trimmed as T);
}

export const parseWorkspaceId = (raw: string, field = 'workspace_id') =>
  parseNonEmptyBrand<WorkspaceId>(raw, field);
export const parseNodeId = (raw: string, field = 'node_id') =>
  parseNonEmptyBrand<NodeId>(raw, field);
export const parseThoughtId = (raw: string, field = 'thought_id') =>
  parseNonEmptyBrand<ThoughtId>(raw, field);
export const parseWorkOrderId = (raw: string, field = 'work_order_id') =>
  parseNonEmptyBrand<WorkOrderId>(raw, field);
export const parseOrderGroupId = (raw: string, field = 'group_id') =>
  parseNonEmptyBrand<OrderGroupId>(raw, field);
export const parseWaiverId = (raw: string, field = 'waiver_id') =>
  parseNonEmptyBrand<WaiverId>(raw, field);
export const parseApprovalId = (raw: string, field = 'approval_id') =>
  parseNonEmptyBrand<ApprovalId>(raw, field);
export const parsePtyId = (raw: string, field = 'pty_id') =>
  parseNonEmptyBrand<PtyId>(raw, field);
export const parseBuildRunId = (raw: string, field = 'run_id') =>
  parseNonEmptyBrand<BuildRunId>(raw, field);
export const parseAttachmentId = (raw: string, field = 'attachment_id') =>
  parseNonEmptyBrand<AttachmentId>(raw, field);
export const parseIsoTimestamp = (raw: string, field = 'timestamp') =>
  parseNonEmptyBrand<IsoTimestamp>(raw, field);

export class DaemonKey {
  readonly #secret: string;

  private constructor(secret: string) {
    this.#secret = secret;
  }

  public static parse(raw: string): Result<DaemonKey, IdentifierError> {
    const trimmed = raw.trim();
    if (trimmed.length === 0) {
      return err({ kind: 'empty_identifier', field: 'daemon_key' });
    }
    if (/[\0\r\n]/.test(trimmed)) {
      return err({ kind: 'invalid_control_chars', field: 'daemon_key' });
    }
    return ok(new DaemonKey(trimmed));
  }

  public toHeaderValue(): string {
    return this.#secret;
  }

  public toString(): string {
    return 'DaemonKey([REDACTED])';
  }

  public toJSON(): string {
    return '[REDACTED]';
  }
}

export class WsTicket {
  readonly #ticket: string;

  private constructor(ticket: string) {
    this.#ticket = ticket;
  }

  public static parse(raw: string): Result<WsTicket, IdentifierError> {
    const trimmed = raw.trim();
    if (trimmed.length === 0) {
      return err({ kind: 'empty_identifier', field: 'ticket' });
    }
    if (/[\0\r\n]/.test(trimmed)) {
      return err({ kind: 'invalid_control_chars', field: 'ticket' });
    }
    return ok(new WsTicket(trimmed));
  }

  public toQueryValue(): string {
    return this.#ticket;
  }

  public toString(): string {
    return 'WsTicket([REDACTED])';
  }

  public toJSON(): string {
    return '[REDACTED]';
  }
}
