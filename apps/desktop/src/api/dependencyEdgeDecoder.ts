import { parseNodeId } from '../domain/identifiers';
import { ok, type Result } from '../domain/result';
import type { DependencyEdge } from '../domain/topology';
import {
  asRecord,
  readBoolean,
  readBrand,
  readNullableString,
  readNumber,
  type DecodeError,
} from './decodePrimitives';

export function decodeDependencyEdge(
  raw: unknown,
  path: string,
): Result<DependencyEdge, DecodeError> {
  const rec = asRecord(raw, path);
  if (!rec.ok) return rec;
  const fromNode = readBrand(rec.value, 'from_node', path, parseNodeId);
  if (!fromNode.ok) return fromNode;
  const toNode = readBrand(rec.value, 'to_node', path, parseNodeId);
  if (!toNode.ok) return toNode;
  const declared = readBoolean(rec.value, 'declared', path);
  if (!declared.ok) return declared;
  const illegal = readBoolean(rec.value, 'illegal', path);
  if (!illegal.ok) return illegal;
  const reason = readNullableString(rec.value, 'reason', path);
  if (!reason.ok) return reason;
  const activeOrderCount = readNumber(rec.value, 'active_order_count', path);
  if (!activeOrderCount.ok) return activeOrderCount;
  return ok({
    from_node: fromNode.value,
    to_node: toNode.value,
    declared: declared.value,
    illegal: illegal.value,
    reason: reason.value,
    active_order_count: activeOrderCount.value,
  });
}
