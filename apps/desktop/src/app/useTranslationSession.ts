import { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import type { DaemonClient } from '../api/daemonClient';
import { formatApiError } from '../api/httpTransport';
import type { ServerEventEnvelope } from '../domain/events';
import type { IsoTimestamp, NodeId, WorkspaceId } from '../domain/identifiers';
import { err, ok, type Result } from '../domain/result';
import type {
  BossMessageOutcome,
  DocumentRequest,
  TranslationPriority,
} from '../domain/translation';
import type { UnitNode } from '../domain/tree';
import { t } from '../i18n/translate';
import {
  INITIAL_TRANSLATION_STATE,
  applyTranslatedTexts,
  applyTranslationUpdated,
  documentRequestKey,
  markDocumentFailed,
  markDocumentLoading,
  markTextsFailed,
  markTextsPending,
  recordBossExchange,
  selectTextsToTranslate,
  showTranslatedDocument,
  showUnitReplies,
  showWorkspaceDocs,
  upsertUnitReply,
  type TranslationState,
} from '../state/translationState';
import type { TranslationSession } from './workstationSessionTypes';

const RECENT_REPLY_LIMIT = 20;
const MAX_TEXT_BATCH_SIZE = 16;

export const DISABLED_TRANSLATION_SESSION: TranslationSession = {
  enabled: false,
  state: INITIAL_TRANSLATION_STATE,
  translateToEnglish: async () => err('translation disabled'),
  sendNativeMessage: async () => err('translation disabled'),
  loadReplies: () => {},
  loadWorkspaceDocs: () => {},
  requestDocumentTranslation: () => {},
  ensureTextsTranslated: () => {},
};

export interface LiveTranslationController {
  readonly session: TranslationSession;
  readonly handleServerEvent: (envelope: ServerEventEnvelope) => void;
}

export function useLiveTranslationSession(options: {
  readonly enabled: boolean;
  readonly client: DaemonClient | null;
  readonly workspaceId: WorkspaceId | null;
  readonly selectedNodeId: NodeId | null;
  readonly streamEpoch: number;
}): LiveTranslationController {
  const { enabled, client, workspaceId, selectedNodeId, streamEpoch } = options;
  const [state, setState] = useState<TranslationState>(INITIAL_TRANSLATION_STATE);
  /** Always updated synchronously by commitState so same-frame calls and WS bursts never see stale state. */
  const stateRef = useRef<TranslationState>(INITIAL_TRANSLATION_STATE);

  const commitState = useCallback((update: (prev: TranslationState) => TranslationState) => {
    const next = update(stateRef.current);
    if (next === stateRef.current) return next;
    stateRef.current = next;
    setState(next);
    return next;
  }, []);

  const clientRef = useRef(client);
  clientRef.current = client;
  const workspaceIdRef = useRef(workspaceId);
  workspaceIdRef.current = workspaceId;
  const selectedNodeIdRef = useRef(selectedNodeId);
  selectedNodeIdRef.current = selectedNodeId;

  useEffect(() => {
    commitState(() => INITIAL_TRANSLATION_STATE);
  }, [workspaceId, enabled, commitState]);

  const requestDocumentTranslation = useCallback(
    (request: DocumentRequest) => {
      if (!enabled) return;
      const activeClient = clientRef.current;
      const activeWorkspaceId = workspaceIdRef.current;
      if (!activeClient || !activeWorkspaceId) return;

      const key = documentRequestKey(request);
      if (
        !request.refresh &&
        (stateRef.current.loadingDocumentKeys.has(key) ||
          stateRef.current.documentErrorsByKey.has(key))
      ) {
        return;
      }

      commitState((prev) => markDocumentLoading(prev, request, true));
      void activeClient.translateDocument(activeWorkspaceId, request).then((result) => {
        if (workspaceIdRef.current !== activeWorkspaceId) return;
        if (result.ok) {
          commitState((prev) => showTranslatedDocument(prev, request, result.value));
        } else {
          const message = formatApiError(result.error);
          commitState((prev) => markDocumentFailed(prev, request, message));
        }
      });
    },
    [enabled, commitState],
  );

  const loadReplies = useCallback(
    (nodeId: NodeId) => {
      if (!enabled) return;
      const activeClient = clientRef.current;
      const activeWorkspaceId = workspaceIdRef.current;
      if (!activeClient || !activeWorkspaceId) return;

      void activeClient
        .listReplies(activeWorkspaceId, nodeId, RECENT_REPLY_LIMIT, true)
        .then((result) => {
          if (workspaceIdRef.current !== activeWorkspaceId) return;
          if (result.ok) {
            commitState((prev) => showUnitReplies(prev, result.value));
          }
        });
    },
    [enabled, commitState],
  );

  const loadWorkspaceDocs = useCallback(() => {
    if (!enabled) return;
    const activeClient = clientRef.current;
    const activeWorkspaceId = workspaceIdRef.current;
    if (!activeClient || !activeWorkspaceId) return;

    void activeClient.listWorkspaceDocs(activeWorkspaceId).then((result) => {
      if (workspaceIdRef.current !== activeWorkspaceId) return;
      if (result.ok) {
        commitState((prev) => showWorkspaceDocs(prev, result.value));
      }
    });
  }, [enabled, commitState]);

  const ensureTextsTranslated = useCallback(
    (texts: readonly (string | null | undefined)[], priority: TranslationPriority = 'background') => {
      if (!enabled) return;
      const activeClient = clientRef.current;
      const activeWorkspaceId = workspaceIdRef.current;
      if (!activeClient || !activeWorkspaceId) return;

      const batch = selectTextsToTranslate(stateRef.current, texts, MAX_TEXT_BATCH_SIZE);
      if (batch.length === 0) return;

      // Synchronously record pending texts before returning so sibling effects in the same commit dedup cleanly.
      commitState((prev) => markTextsPending(prev, batch));
      void activeClient
        .translateTexts(activeWorkspaceId, {
          direction: 'to_boss',
          texts: batch,
          priority,
        })
        .then((result) => {
          if (workspaceIdRef.current !== activeWorkspaceId) return;
          if (result.ok) {
            commitState((prev) =>
              applyTranslatedTexts(
                prev,
                batch,
                result.value.map((item) => item.translated_text),
              ),
            );
          } else {
            commitState((prev) => markTextsFailed(prev, batch));
          }
        });
    },
    [enabled, commitState],
  );

  const translateToEnglish = useCallback(
    async (text: string, signal?: AbortSignal): Promise<Result<string, string>> => {
      if (!enabled) return err(t('Translation is unavailable in English mode.'));
      const activeClient = clientRef.current;
      const activeWorkspaceId = workspaceIdRef.current;
      if (!activeClient || !activeWorkspaceId) {
        return err(t('No active workspace is connected.'));
      }
      const trimmed = text.trim();
      if (trimmed.length === 0) {
        return err(t('Nothing to translate.'));
      }

      const result = await activeClient.translateTexts(
        activeWorkspaceId,
        {
          direction: 'to_english',
          texts: [trimmed],
          priority: 'interactive',
        },
        signal,
      );
      if (signal?.aborted) {
        return err(t('Translation cancelled.'));
      }
      if (!result.ok) {
        return err(formatApiError(result.error));
      }
      const translated = result.value[0]?.translated_text.trim() ?? '';
      if (translated.length === 0) {
        return err(t('Translation returned empty text.'));
      }
      return ok(translated);
    },
    [enabled],
  );

  const sendNativeMessage = useCallback(
    async (
      node: UnitNode,
      nativeText: string,
      englishText: string,
    ): Promise<Result<BossMessageOutcome, string>> => {
      const activeClient = clientRef.current;
      const activeWorkspaceId = workspaceIdRef.current;
      if (!activeClient || !activeWorkspaceId) {
        return err(t('No active workspace is connected.'));
      }
      const sent = await activeClient.sendBossMessage(activeWorkspaceId, node.id, englishText);
      if (!sent.ok) {
        return err(formatApiError(sent.error));
      }
      const exchangeId = `boss_${Date.now()}_${Math.random().toString(36).slice(2, 8)}`;
      commitState((prev) =>
        recordBossExchange(prev, {
          id: exchangeId,
          node_id: node.id,
          native_text: nativeText,
          english_text: englishText,
          created_at: new Date().toISOString() as IsoTimestamp,
          interrupted_wait: sent.value.interrupted_wait,
        }),
      );
      return ok(sent.value);
    },
    [commitState],
  );

  const handleServerEvent = useCallback(
    (envelope: ServerEventEnvelope) => {
      if (!enabled || envelope.workspace_id !== workspaceIdRef.current) return;
      const { event } = envelope;
      switch (event.type) {
        case 'NodeReplyUpdated':
          commitState((prev) => upsertUnitReply(prev, event.node_id, event.reply));
          break;
        case 'TranslationUpdated': {
          const effect = applyTranslationUpdated(stateRef.current, event.update);
          if (effect.state !== stateRef.current) {
            stateRef.current = effect.state;
            setState(effect.state);
          }
          for (const refetch of effect.refetchDocuments) {
            requestDocumentTranslation(refetch);
          }
          break;
        }
        case 'TreeUpdated': {
          loadWorkspaceDocs();
          const currentSelected = selectedNodeIdRef.current;
          if (currentSelected) {
            const charterKey = documentRequestKey({ kind: 'charter', node_id: currentSelected });
            if (stateRef.current.documentsByKey.has(charterKey)) {
              requestDocumentTranslation({
                kind: 'charter',
                node_id: currentSelected,
                refresh: false,
              });
            }
            const instructionsKey = documentRequestKey({
              kind: 'instructions',
              node_id: currentSelected,
            });
            if (stateRef.current.documentsByKey.has(instructionsKey)) {
              requestDocumentTranslation({
                kind: 'instructions',
                node_id: currentSelected,
                refresh: false,
              });
            }
          }
          break;
        }
        case 'NodeRuntimeChanged':
        case 'MessageSent':
        case 'EmergencyBrakeChanged':
        case 'TicketUpdated':
        case 'TicketCommentAdded':
          break;
      }
    },
    [enabled, commitState, loadWorkspaceDocs, requestDocumentTranslation],
  );

  useEffect(() => {
    if (!enabled || !client || !workspaceId) return;
    loadWorkspaceDocs();
  }, [enabled, client, workspaceId, streamEpoch, loadWorkspaceDocs]);

  useEffect(() => {
    if (!enabled || !client || !workspaceId || !selectedNodeId) return;
    loadReplies(selectedNodeId);
  }, [enabled, client, workspaceId, selectedNodeId, streamEpoch, loadReplies]);

  const session: TranslationSession = useMemo(
    () =>
      enabled
        ? {
            enabled: true,
            state,
            translateToEnglish,
            sendNativeMessage,
            loadReplies,
            loadWorkspaceDocs,
            requestDocumentTranslation,
            ensureTextsTranslated,
          }
        : DISABLED_TRANSLATION_SESSION,
    [
      enabled,
      state,
      translateToEnglish,
      sendNativeMessage,
      loadReplies,
      loadWorkspaceDocs,
      requestDocumentTranslation,
      ensureTextsTranslated,
    ],
  );

  return { session, handleServerEvent };
}
