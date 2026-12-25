import { parseIsoTimestamp, parseNodeId } from '../domain/identifiers';
import { ok, type Result } from '../domain/result';
import {
  TRANSLATION_SCOPES,
  TRANSLATION_STATUSES,
  TRANSLATION_UPDATE_STATUSES,
  type BossMessageOutcome,
  type TranslatedDocument,
  type TranslatedTextItem,
  type TranslationUpdatePayload,
  type UnitRepliesSnapshot,
  type UnitReply,
  type WorkspaceDocFile,
} from '../domain/translation';
import {
  asRecord,
  readArray,
  readBoolean,
  readBrand,
  readEnum,
  readNullableBrand,
  readNullableNumber,
  readNullableString,
  readNumber,
  readString,
  type DecodeError,
  type JsonRecord,
} from './decodePrimitives';

export function decodeTranslatedTextItem(
  raw: unknown,
  path: string,
): Result<TranslatedTextItem, DecodeError> {
  const rec = asRecord(raw, path);
  if (!rec.ok) return rec;
  const sourceHash = readString(rec.value, 'source_hash', path);
  if (!sourceHash.ok) return sourceHash;
  const translatedText = readString(rec.value, 'translated_text', path);
  if (!translatedText.ok) return translatedText;
  const cached = readBoolean(rec.value, 'cached', path);
  if (!cached.ok) return cached;
  return ok({
    source_hash: sourceHash.value,
    translated_text: translatedText.value,
    cached: cached.value,
  });
}

export function decodeUnitReply(raw: unknown, path: string): Result<UnitReply, DecodeError> {
  const rec = asRecord(raw, path);
  if (!rec.ok) return rec;
  const id = readString(rec.value, 'id', path);
  if (!id.ok) return id;
  const createdAt = readBrand(rec.value, 'created_at', path, parseIsoTimestamp);
  if (!createdAt.ok) return createdAt;
  const originalText = readString(rec.value, 'original_text', path);
  if (!originalText.ok) return originalText;
  const translatedText = readNullableString(rec.value, 'translated_text', path);
  if (!translatedText.ok) return translatedText;
  const translationStatus = readEnum(rec.value, 'translation_status', TRANSLATION_STATUSES, path);
  if (!translationStatus.ok) return translationStatus;
  const translationError = readNullableString(rec.value, 'translation_error', path);
  if (!translationError.ok) return translationError;
  return ok({
    id: id.value,
    created_at: createdAt.value,
    original_text: originalText.value,
    translated_text: translatedText.value,
    translation_status: translationStatus.value,
    translation_error: translationError.value,
  });
}

export function decodeUnitRepliesSnapshot(
  raw: unknown,
  path: string,
): Result<UnitRepliesSnapshot, DecodeError> {
  const rec = asRecord(raw, path);
  if (!rec.ok) return rec;
  const nodeId = readBrand(rec.value, 'node_id', path, parseNodeId);
  if (!nodeId.ok) return nodeId;
  const supported = readBoolean(rec.value, 'supported', path);
  if (!supported.ok) return supported;
  const replies = readArray(rec.value, 'replies', path, decodeUnitReply);
  if (!replies.ok) return replies;
  return ok({
    node_id: nodeId.value,
    supported: supported.value,
    replies: replies.value,
  });
}

export function decodeWorkspaceDocFile(
  raw: unknown,
  path: string,
): Result<WorkspaceDocFile, DecodeError> {
  const rec = asRecord(raw, path);
  if (!rec.ok) return rec;
  const relPath = readString(rec.value, 'rel_path', path);
  if (!relPath.ok) return relPath;
  const sizeBytes = readNumber(rec.value, 'size_bytes', path);
  if (!sizeBytes.ok) return sizeBytes;
  return ok({ rel_path: relPath.value, size_bytes: sizeBytes.value });
}

export function decodeTranslatedDocument(
  raw: unknown,
  path: string,
): Result<TranslatedDocument, DecodeError> {
  const rec = asRecord(raw, path);
  if (!rec.ok) return rec;
  const targetKey = readString(rec.value, 'target_key', path);
  if (!targetKey.ok) return targetKey;
  const sourceHash = readString(rec.value, 'source_hash', path);
  if (!sourceHash.ok) return sourceHash;
  const originalMd = readString(rec.value, 'original_md', path);
  if (!originalMd.ok) return originalMd;
  const translatedMd = readNullableString(rec.value, 'translated_md', path);
  if (!translatedMd.ok) return translatedMd;
  const status = readEnum(rec.value, 'status', TRANSLATION_STATUSES, path);
  if (!status.ok) return status;
  const blocksTotal = readNumber(rec.value, 'blocks_total', path);
  if (!blocksTotal.ok) return blocksTotal;
  const blocksReady = readNumber(rec.value, 'blocks_ready', path);
  if (!blocksReady.ok) return blocksReady;
  const error = readNullableString(rec.value, 'error', path);
  if (!error.ok) return error;
  return ok({
    target_key: targetKey.value,
    source_hash: sourceHash.value,
    original_md: originalMd.value,
    translated_md: translatedMd.value,
    status: status.value,
    blocks_total: blocksTotal.value,
    blocks_ready: blocksReady.value,
    error: error.value,
  });
}

export function decodeBossMessageOutcome(
  raw: unknown,
  path: string,
): Result<BossMessageOutcome, DecodeError> {
  if (raw === null || raw === undefined) {
    return ok({ interrupted_wait: false });
  }
  const rec = asRecord(raw, path);
  if (!rec.ok) return rec;
  const flag = rec.value['interrupted_wait'];
  if (flag === undefined || flag === null) {
    return ok({ interrupted_wait: false });
  }
  const interrupted = readBoolean(rec.value, 'interrupted_wait', path);
  if (!interrupted.ok) return interrupted;
  return ok({ interrupted_wait: interrupted.value });
}

export function decodeTranslationUpdatePayload(
  rec: JsonRecord,
  path: string,
): Result<TranslationUpdatePayload, DecodeError> {
  const scope = readEnum(rec, 'scope', TRANSLATION_SCOPES, path);
  if (!scope.ok) return scope;
  const nodeId = readNullableBrand(rec, 'node_id', path, parseNodeId);
  if (!nodeId.ok) return nodeId;
  const targetId = readString(rec, 'target_id', path);
  if (!targetId.ok) return targetId;
  const sourceHash = readString(rec, 'source_hash', path);
  if (!sourceHash.ok) return sourceHash;
  const status = readEnum(rec, 'status', TRANSLATION_UPDATE_STATUSES, path);
  if (!status.ok) return status;
  const translatedText = readNullableString(rec, 'translated_text', path);
  if (!translatedText.ok) return translatedText;
  const blocksReady = readNullableNumber(rec, 'blocks_ready', path);
  if (!blocksReady.ok) return blocksReady;
  const blocksTotal = readNullableNumber(rec, 'blocks_total', path);
  if (!blocksTotal.ok) return blocksTotal;
  const error = readNullableString(rec, 'error', path);
  if (!error.ok) return error;
  return ok({
    scope: scope.value,
    node_id: nodeId.value,
    target_id: targetId.value,
    source_hash: sourceHash.value,
    status: status.value,
    translated_text: translatedText.value,
    blocks_ready: blocksReady.value,
    blocks_total: blocksTotal.value,
    error: error.value,
  });
}
