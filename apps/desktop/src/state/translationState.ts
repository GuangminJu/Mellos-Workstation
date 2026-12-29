import type { NodeId } from '../domain/identifiers';
import type {
  BossExchange,
  DocumentRequest,
  TranslatedDocument,
  TranslationUpdatePayload,
  UnitRepliesSnapshot,
  UnitReply,
  WorkspaceDocFile,
} from '../domain/translation';

export interface TranslationState {
  /** Cached translations from source English text to BOSS language (status summaries & unit messages). */
  readonly textCache: ReadonlyMap<string, string>;
  readonly pendingTexts: ReadonlySet<string>;
  readonly failedTexts: ReadonlySet<string>;
  readonly repliesByNode: ReadonlyMap<NodeId, UnitRepliesSnapshot>;
  readonly bossExchangesByNode: ReadonlyMap<NodeId, readonly BossExchange[]>;
  readonly docs: readonly WorkspaceDocFile[];
  readonly docsLoaded: boolean;
  readonly documentsByKey: ReadonlyMap<string, TranslatedDocument>;
  readonly documentRequestsByKey: ReadonlyMap<string, DocumentRequest>;
  readonly loadingDocumentKeys: ReadonlySet<string>;
  readonly documentErrorsByKey: ReadonlyMap<string, string>;
}

export const INITIAL_TRANSLATION_STATE: TranslationState = {
  textCache: new Map(),
  pendingTexts: new Set(),
  failedTexts: new Set(),
  repliesByNode: new Map(),
  bossExchangesByNode: new Map(),
  docs: [],
  docsLoaded: false,
  documentsByKey: new Map(),
  documentRequestsByKey: new Map(),
  loadingDocumentKeys: new Set(),
  documentErrorsByKey: new Map(),
};

export function documentRequestKey(request: DocumentRequest): string {
  switch (request.kind) {
    case 'charter':
      return `charter:${request.node_id}`;
    case 'instructions':
      return `instructions:${request.node_id}`;
    case 'file':
      return `file:${request.rel_path}`;
  }
}

/** Deduplicated English strings that are not yet cached, in-flight, or failed. */
export function selectTextsToTranslate(
  state: TranslationState,
  candidates: readonly (string | null | undefined)[],
  maxBatchSize: number,
): readonly string[] {
  const unique: string[] = [];
  const seen = new Set<string>();
  for (const raw of candidates) {
    if (!raw) continue;
    const trimmed = raw.trim();
    if (trimmed.length === 0 || seen.has(trimmed)) continue;
    if (
      state.textCache.has(trimmed) ||
      state.pendingTexts.has(trimmed) ||
      state.failedTexts.has(trimmed)
    ) {
      continue;
    }
    seen.add(trimmed);
    unique.push(trimmed);
    if (unique.length >= maxBatchSize) break;
  }
  return unique;
}

export function markTextsPending(
  state: TranslationState,
  texts: readonly string[],
): TranslationState {
  if (texts.length === 0) return state;
  const pendingTexts = new Set(state.pendingTexts);
  const failedTexts = new Set(state.failedTexts);
  for (const text of texts) {
    pendingTexts.add(text);
    failedTexts.delete(text);
  }
  return { ...state, pendingTexts, failedTexts };
}

export function applyTranslatedTexts(
  state: TranslationState,
  sources: readonly string[],
  translations: readonly string[],
): TranslationState {
  if (sources.length === 0) return state;
  const textCache = new Map(state.textCache);
  const pendingTexts = new Set(state.pendingTexts);
  const failedTexts = new Set(state.failedTexts);
  for (let i = 0; i < sources.length; i += 1) {
    const source = sources[i];
    if (source === undefined) continue;
    pendingTexts.delete(source);
    const translated = translations[i];
    if (translated !== undefined && translated.length > 0) {
      textCache.set(source, translated);
      failedTexts.delete(source);
    } else {
      failedTexts.add(source);
    }
  }
  return { ...state, textCache, pendingTexts, failedTexts };
}

export function markTextsFailed(
  state: TranslationState,
  texts: readonly string[],
): TranslationState {
  if (texts.length === 0) return state;
  const pendingTexts = new Set(state.pendingTexts);
  const failedTexts = new Set(state.failedTexts);
  for (const text of texts) {
    pendingTexts.delete(text);
    failedTexts.add(text);
  }
  return { ...state, pendingTexts, failedTexts };
}

function newestFirstReplies(replies: readonly UnitReply[]): readonly UnitReply[] {
  const byId = new Map<string, UnitReply>();
  for (const reply of replies) {
    byId.set(reply.id, reply);
  }
  return [...byId.values()].sort((a, b) => Date.parse(b.created_at) - Date.parse(a.created_at));
}

export function showUnitReplies(
  state: TranslationState,
  snapshot: UnitRepliesSnapshot,
): TranslationState {
  const repliesByNode = new Map(state.repliesByNode);
  const existing = repliesByNode.get(snapshot.node_id);
  const merged = existing
    ? newestFirstReplies([...existing.replies, ...snapshot.replies])
    : newestFirstReplies(snapshot.replies);
  repliesByNode.set(snapshot.node_id, {
    node_id: snapshot.node_id,
    supported: snapshot.supported,
    replies: merged,
  });
  return { ...state, repliesByNode };
}

export function upsertUnitReply(
  state: TranslationState,
  nodeId: NodeId,
  reply: UnitReply,
): TranslationState {
  const repliesByNode = new Map(state.repliesByNode);
  const existing = repliesByNode.get(nodeId);
  const nextReplies = newestFirstReplies([...(existing?.replies ?? []), reply]);
  repliesByNode.set(nodeId, {
    node_id: nodeId,
    supported: existing?.supported ?? true,
    replies: nextReplies,
  });
  return { ...state, repliesByNode };
}

export function recordBossExchange(
  state: TranslationState,
  exchange: BossExchange,
): TranslationState {
  const bossExchangesByNode = new Map(state.bossExchangesByNode);
  const current = bossExchangesByNode.get(exchange.node_id) ?? [];
  bossExchangesByNode.set(exchange.node_id, [exchange, ...current].slice(0, 50));
  return { ...state, bossExchangesByNode };
}

export function showWorkspaceDocs(
  state: TranslationState,
  docs: readonly WorkspaceDocFile[],
): TranslationState {
  return { ...state, docs, docsLoaded: true };
}

export function markDocumentLoading(
  state: TranslationState,
  request: DocumentRequest,
  loading: boolean,
): TranslationState {
  const key = documentRequestKey(request);
  const loadingDocumentKeys = new Set(state.loadingDocumentKeys);
  const documentRequestsByKey = new Map(state.documentRequestsByKey);
  const documentErrorsByKey = new Map(state.documentErrorsByKey);
  documentRequestsByKey.set(key, request);
  if (loading) {
    loadingDocumentKeys.add(key);
    documentErrorsByKey.delete(key);
  } else {
    loadingDocumentKeys.delete(key);
  }
  return { ...state, loadingDocumentKeys, documentRequestsByKey, documentErrorsByKey };
}

export function markDocumentFailed(
  state: TranslationState,
  request: DocumentRequest,
  error: string,
): TranslationState {
  const key = documentRequestKey(request);
  const loadingDocumentKeys = new Set(state.loadingDocumentKeys);
  const documentRequestsByKey = new Map(state.documentRequestsByKey);
  const documentErrorsByKey = new Map(state.documentErrorsByKey);
  loadingDocumentKeys.delete(key);
  documentRequestsByKey.set(key, request);
  documentErrorsByKey.set(key, error);
  return { ...state, loadingDocumentKeys, documentRequestsByKey, documentErrorsByKey };
}

export function showTranslatedDocument(
  state: TranslationState,
  request: DocumentRequest,
  document: TranslatedDocument,
): TranslationState {
  const key = documentRequestKey(request);
  const documentsByKey = new Map(state.documentsByKey);
  const documentRequestsByKey = new Map(state.documentRequestsByKey);
  const loadingDocumentKeys = new Set(state.loadingDocumentKeys);
  const documentErrorsByKey = new Map(state.documentErrorsByKey);
  documentsByKey.set(key, document);
  documentRequestsByKey.set(key, request);
  loadingDocumentKeys.delete(key);
  documentErrorsByKey.delete(key);
  return {
    ...state,
    documentsByKey,
    documentRequestsByKey,
    loadingDocumentKeys,
    documentErrorsByKey,
  };
}

export interface TranslationUpdateEffect {
  readonly state: TranslationState;
  /** Document requests that must be re-fetched because the WS event omitted a large payload. */
  readonly refetchDocuments: readonly DocumentRequest[];
}

function matchesDocumentTarget(
  localKey: string,
  document: TranslatedDocument,
  update: TranslationUpdatePayload,
): boolean {
  if (document.target_key === update.target_id || localKey === update.target_id) {
    return true;
  }
  if (update.source_hash.length > 0 && document.source_hash === update.source_hash) {
    return update.node_id === null || localKey.endsWith(`:${update.node_id}`);
  }
  return false;
}

export function applyTranslationUpdated(
  state: TranslationState,
  update: TranslationUpdatePayload,
): TranslationUpdateEffect {
  if (update.scope === 'reply') {
    let changed = false;
    const repliesByNode = new Map(state.repliesByNode);
    const candidateNodes =
      update.node_id !== null ? [update.node_id] : [...repliesByNode.keys()];

    for (const nodeId of candidateNodes) {
      const snapshot = repliesByNode.get(nodeId);
      if (!snapshot) continue;
      const index = snapshot.replies.findIndex((reply) => reply.id === update.target_id);
      if (index < 0) continue;
      const nextReplies = snapshot.replies.map((reply) =>
        reply.id === update.target_id
          ? {
              ...reply,
              translation_status: update.status,
              translated_text:
                update.translated_text !== null ? update.translated_text : reply.translated_text,
              translation_error: update.error,
            }
          : reply,
      );
      repliesByNode.set(nodeId, { ...snapshot, replies: nextReplies });
      changed = true;
    }

    return {
      state: changed ? { ...state, repliesByNode } : state,
      refetchDocuments: [],
    };
  }

  let changed = false;
  const documentsByKey = new Map(state.documentsByKey);
  const refetchDocuments: DocumentRequest[] = [];

  for (const [localKey, document] of documentsByKey.entries()) {
    if (!matchesDocumentTarget(localKey, document, update)) continue;
    const blocksTotal = update.blocks_total ?? document.blocks_total;
    const blocksReady = update.blocks_ready ?? document.blocks_ready;
    const stillInProgress =
      update.status === 'ready' && blocksTotal > 0 && blocksReady < blocksTotal;
    const nextStatus = stillInProgress ? 'pending' : update.status;
    const nextTranslated =
      update.translated_text !== null ? update.translated_text : document.translated_md;

    documentsByKey.set(localKey, {
      ...document,
      source_hash: update.source_hash || document.source_hash,
      status: nextStatus,
      translated_md: nextTranslated,
      blocks_ready: blocksReady,
      blocks_total: blocksTotal,
      error: update.error,
    });
    changed = true;

    if (update.status === 'ready' && update.translated_text === null) {
      const originalRequest = state.documentRequestsByKey.get(localKey);
      if (originalRequest) {
        refetchDocuments.push({ ...originalRequest, refresh: false });
      }
    }
  }

  return {
    state: changed ? { ...state, documentsByKey } : state,
    refetchDocuments,
  };
}
