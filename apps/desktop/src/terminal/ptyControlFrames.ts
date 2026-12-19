import {
  asRecord,
  readBoolean,
  readEnum,
  readNullableNumber,
  readNumber,
  readString,
  type DecodeError,
} from '../api/decodePrimitives';
import { ok, type Result } from '../domain/result';

export type PtyServerControlFrame =
  | { readonly type: 'ReplayBegin'; readonly bytes: number; readonly truncated: boolean }
  | { readonly type: 'ReplayEnd'; readonly cols: number; readonly rows: number; readonly live: boolean }
  | { readonly type: 'PtyExited'; readonly exit_code: number | null; readonly reason: string }
  | { readonly type: 'PtyError'; readonly code: string; readonly message: string }
  | { readonly type: 'Pong'; readonly ts: number };

export type PtyClientControlFrame =
  | { readonly type: 'Resize'; readonly cols: number; readonly rows: number }
  | { readonly type: 'RequestReplay' };

export function decodePtyServerControlFrame(
  raw: unknown,
): Result<PtyServerControlFrame, DecodeError> {
  const rec = asRecord(raw, 'pty');
  if (!rec.ok) return rec;
  const type = readEnum(
    rec.value,
    'type',
    ['ReplayBegin', 'ReplayEnd', 'PtyExited', 'PtyError', 'Pong'] as const,
    'pty',
  );
  if (!type.ok) return type;
  switch (type.value) {
    case 'ReplayBegin': {
      const bytes = readNumber(rec.value, 'bytes', 'pty');
      if (!bytes.ok) return bytes;
      const truncated = readBoolean(rec.value, 'truncated', 'pty');
      if (!truncated.ok) return truncated;
      return ok({ type: 'ReplayBegin', bytes: bytes.value, truncated: truncated.value });
    }
    case 'ReplayEnd': {
      const cols = readNumber(rec.value, 'cols', 'pty');
      if (!cols.ok) return cols;
      const rows = readNumber(rec.value, 'rows', 'pty');
      if (!rows.ok) return rows;
      const live = readBoolean(rec.value, 'live', 'pty');
      if (!live.ok) return live;
      return ok({ type: 'ReplayEnd', cols: cols.value, rows: rows.value, live: live.value });
    }
    case 'PtyExited': {
      const exitCode = readNullableNumber(rec.value, 'exit_code', 'pty');
      if (!exitCode.ok) return exitCode;
      const reason = readString(rec.value, 'reason', 'pty');
      if (!reason.ok) return reason;
      return ok({ type: 'PtyExited', exit_code: exitCode.value, reason: reason.value });
    }
    case 'PtyError': {
      const code = readString(rec.value, 'code', 'pty');
      if (!code.ok) return code;
      const message = readString(rec.value, 'message', 'pty');
      if (!message.ok) return message;
      return ok({ type: 'PtyError', code: code.value, message: message.value });
    }
    case 'Pong': {
      const ts = readNumber(rec.value, 'ts', 'pty');
      if (!ts.ok) return ts;
      return ok({ type: 'Pong', ts: ts.value });
    }
  }
}
