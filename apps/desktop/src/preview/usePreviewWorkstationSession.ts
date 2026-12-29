import { useMemo, useRef, useState } from 'react';
import { DISABLED_TRANSLATION_SESSION } from '../app/useTranslationSession';
import type { TranslationSession, WorkstationSession } from '../app/workstationSessionTypes';
import type { IsoTimestamp, NodeId, TicketCommentId, TicketId } from '../domain/identifiers';
import { involvesUnit } from '../domain/message';
import { ok } from '../domain/result';
import { isTicketTerminal, type Ticket, type TicketChildProgress, type TicketComment } from '../domain/ticket';
import {
  isTranslationMode,
  type BossExchange,
  type DocumentRequest,
  type TranslatedDocument,
  type UnitRepliesSnapshot,
  type WorkspaceDocFile,
} from '../domain/translation';
import { findUnit } from '../domain/tree';
import { t } from '../i18n/translate';
import type { AppLaunchRoute } from '../rules/launchMode';
import {
  INITIAL_TRANSLATION_STATE,
  documentRequestKey,
  recordBossExchange,
  showTranslatedDocument,
  showUnitReplies,
  showWorkspaceDocs,
  type TranslationState,
} from '../state/translationState';
import {
  INITIAL_WORKSTATION_STATE,
  patchUnit,
  selectUnit,
  setEmergencyBrake,
  showCharter,
  showMessages,
  showTickets,
  showTree,
  withNotice,
  type WorkstationState,
} from '../state/workstationState';
import { createPreviewWorkstationData, type PreviewWorkstationData } from './previewWorkstationData';

const PREVIEW_DOCS: readonly WorkspaceDocFile[] = [
  { rel_path: 'README.md', size_bytes: 2140 },
  { rel_path: 'docs/plans/combat-slot-table.md', size_bytes: 4820 },
];

function createPreviewTranslationState(data: PreviewWorkstationData): TranslationState {
  let next = showWorkspaceDocs(INITIAL_TRANSLATION_STATE, PREVIEW_DOCS);
  const now = new Date().toISOString() as IsoTimestamp;
  const sampleReplies: UnitRepliesSnapshot = {
    node_id: data.initialNodeId,
    supported: true,
    replies: [
      {
        id: 'preview_reply_1',
        created_at: now,
        original_text:
          'Found two weapon-slot special cases in `Inventory/EquipSlot.cpp`. Waiting for Source to decide whether to build the slot table first.',
        translated_text:
          '在 `Inventory/EquipSlot.cpp` 中发现两处武器槽特判逻辑，正在等待 Source 确认是否先重构槽位表。',
        translation_status: 'ready',
        translation_error: null,
      },
    ],
  };
  next = showUnitReplies(next, sampleReplies);
  return next;
}

/** Selects `nodeId` and answers for it what the daemon would: its messages and its charter. */
function selectPreviewUnit(
  state: WorkstationState,
  data: PreviewWorkstationData,
  nodeId: NodeId,
): WorkstationState {
  const selected = selectUnit(state, nodeId);
  const withMessages = showMessages(
    selected,
    nodeId,
    data.messages.filter((message) => involvesUnit(message, nodeId)),
  );
  return showCharter(withMessages, {
    node_id: nodeId,
    charter_md: data.charters.get(nodeId) ?? null,
    instructions_md: data.instructions.get(nodeId) ?? null,
  });
}

export function usePreviewWorkstationSession(route: AppLaunchRoute): WorkstationSession {
  const dataRef = useRef<PreviewWorkstationData | null>(null);
  dataRef.current ??= createPreviewWorkstationData(Date.now());
  const data = dataRef.current;
  const workspaceId = data.tree.workspace.id;
  const translationEnabled = isTranslationMode();

  const [state, setState] = useState<WorkstationState>(() => {
    const opened = showTree(
      {
        ...INITIAL_WORKSTATION_STATE,
        connectionPhase: 'preview',
        workspaces: [data.tree.workspace],
        activeWorkspaceId: workspaceId,
        ticketCommentsById: new Map(data.ticketComments),
      },
      data.tree,
    );
    const withTickets = showTickets(opened, data.tickets);
    const requested = route.kind === 'popup' ? route.nodeId : route.initialNodeId;
    const initial = findUnit(data.tree, requested)?.id ?? data.initialNodeId;
    return selectPreviewUnit(withTickets, data, initial);
  });

  const [translationState, setTranslationState] = useState<TranslationState>(() =>
    translationEnabled ? createPreviewTranslationState(data) : INITIAL_TRANSLATION_STATE,
  );

  const translation: TranslationSession = useMemo(() => {
    if (!translationEnabled) return DISABLED_TRANSLATION_SESSION;
    return {
      enabled: true,
      state: translationState,
      async translateToEnglish(text) {
        return ok(`[preview EN] ${text.trim()}`);
      },
      async sendNativeMessage(node, nativeText, englishText) {
        const exchange: BossExchange = {
          id: `preview_boss_${Date.now()}`,
          node_id: node.id,
          native_text: nativeText,
          english_text: englishText,
          created_at: new Date().toISOString() as IsoTimestamp,
          interrupted_wait: false,
        };
        setTranslationState((prev) => recordBossExchange(prev, exchange));
        return ok({ interrupted_wait: false });
      },
      loadReplies() {},
      loadWorkspaceDocs() {},
      requestDocumentTranslation(request: DocumentRequest) {
        const key = documentRequestKey(request);
        const original =
          request.kind === 'charter'
            ? (data.charters.get(request.node_id) ?? '')
            : request.kind === 'instructions'
              ? (data.instructions.get(request.node_id) ?? '')
              : `# ${request.rel_path}\n\nPreview English document content.`;
        const doc: TranslatedDocument = {
          target_key: key,
          source_hash: 'preview',
          original_md: original,
          translated_md: original ? `（预览译文）\n\n${original}` : null,
          status: 'ready',
          blocks_total: 1,
          blocks_ready: 1,
          error: null,
        };
        setTranslationState((prev) => showTranslatedDocument(prev, request, doc));
      },
      ensureTextsTranslated() {},
    };
  }, [translationEnabled, translationState, data]);

  return {
    state,
    client: null,
    translation,
    previewTranscripts: data.transcripts,
    retryConnection: () => {},

    selectNode(nodeId) {
      setState((prev) => selectPreviewUnit(prev, data, nodeId));
    },

    toggleEmergencyBrake() {
      setState((prev) =>
        setEmergencyBrake(prev, workspaceId, !prev.tree?.workspace.emergency_brake_active, null),
      );
    },

    wakeNode(nodeId) {
      setState((prev) => patchUnit(prev, nodeId, { runtime_state: 'Working' }));
    },

    confirmTerminalReady(nodeId) {
      setState((prev) =>
        patchUnit(prev, nodeId, { awaiting_boss_key: false, queued_terminal_messages: 0 }),
      );
    },

    async saveScreenshot() {
      setState((prev) => withNotice(prev, 'info', t('This is the preview: nothing is sent to a daemon.')));
      return null;
    },

    async createUnit() {
      setState((prev) => withNotice(prev, 'info', t('This is the preview: nothing is sent to a daemon.')));
      return true;
    },

    async createAuditor() {
      setState((prev) => withNotice(prev, 'info', t('This is the preview: nothing is sent to a daemon.')));
      return true;
    },

    setUnitAgent() {
      setState((prev) => withNotice(prev, 'info', t('This is the preview: nothing is sent to a daemon.')));
    },

    setUnitModel() {
      setState((prev) => withNotice(prev, 'info', t('This is the preview: nothing is sent to a daemon.')));
    },

    setUnitCodexAppListing() {
      setState((prev) => withNotice(prev, 'info', t('This is the preview: nothing is sent to a daemon.')));
    },

    async saveCharter(node, charterMd) {
      setState((prev) =>
        showCharter(prev, {
          node_id: node.id,
          charter_md: charterMd.trim() ? charterMd : null,
          instructions_md: prev.selectedCharter?.instructions_md ?? null,
        }),
      );
      return true;
    },

    async saveInstructions(node, instructionsMd) {
      setState((prev) =>
        showCharter(prev, {
          node_id: node.id,
          charter_md: prev.selectedCharter?.charter_md ?? null,
          instructions_md: instructionsMd.trim() ? instructionsMd : null,
        }),
      );
      return true;
    },

    async loadTicketDetail(ticketId) {
      const ticket = state.tickets.find((item) => item.id === ticketId);
      if (!ticket) return null;
      const comments = state.ticketCommentsById.get(ticketId) ?? [];
      const children = state.tickets.filter((item) => item.parent_id === ticketId);
      return { ticket, comments, children };
    },

    async createTicket(request) {
      const nowIso = new Date().toISOString() as IsoTimestamp;
      const nextNum = state.tickets.reduce((max, item) => Math.max(max, item.number), 0) + 1;
      const created: Ticket = {
        id: `tkt_preview_${Date.now()}_${nextNum}` as TicketId,
        workspace_id: workspaceId,
        number: nextNum,
        parent_id: request.parent_id ?? null,
        title: request.title.trim(),
        description: request.description?.trim() ?? '',
        status: 'open',
        priority: request.priority ?? 'normal',
        assignee: request.assignee,
        created_by: { kind: 'boss' },
        created_at: nowIso,
        updated_at: nowIso,
        closed_at: null,
        child_progress: { total: 0, done: 0, in_review: 0, in_progress: 0, open: 0, cancelled: 0 },
        comment_count: 0,
      };
      setState((prev) => showTickets(prev, recomputePreviewProgress([...prev.tickets, created])));
      return created;
    },

    async updateTicket(ticketId, patch) {
      const nowIso = new Date().toISOString() as IsoTimestamp;
      let updatedTicket: Ticket | null = null;
      setState((prev) => {
        const nextComments = new Map(prev.ticketCommentsById);
        const nextTickets = prev.tickets.map((item) => {
          if (item.id !== ticketId) return item;
          const nextStatus = patch.status ?? item.status;
          let nextCommentCount = item.comment_count;
          if (patch.comment?.trim()) {
            const existingComments = nextComments.get(ticketId) ?? [];
            const comment: TicketComment = {
              id: `tcmt_preview_${Date.now()}` as TicketCommentId,
              ticket_id: ticketId,
              author: { kind: 'boss' },
              body: patch.comment.trim(),
              created_at: nowIso,
            };
            nextComments.set(ticketId, [...existingComments, comment]);
            nextCommentCount += 1;
          }
          updatedTicket = {
            ...item,
            title: patch.title?.trim() ?? item.title,
            description: patch.description !== undefined ? patch.description.trim() : item.description,
            status: nextStatus,
            priority: patch.priority ?? item.priority,
            assignee: patch.assignee ?? item.assignee,
            parent_id:
              patch.parent_id === undefined
                ? item.parent_id
                : patch.parent_id === ''
                  ? null
                  : patch.parent_id,
            updated_at: nowIso,
            closed_at: isTicketTerminal(nextStatus) ? (item.closed_at ?? nowIso) : null,
            comment_count: nextCommentCount,
          };
          return updatedTicket;
        });
        return {
          ...showTickets(prev, recomputePreviewProgress(nextTickets)),
          ticketCommentsById: nextComments,
        };
      });
      return updatedTicket;
    },

    async addTicketComment(ticketId, body) {
      const trimmed = body.trim();
      if (!trimmed) return false;
      const nowIso = new Date().toISOString() as IsoTimestamp;
      setState((prev) => {
        const nextComments = new Map(prev.ticketCommentsById);
        const existing = nextComments.get(ticketId) ?? [];
        const comment: TicketComment = {
          id: `tcmt_preview_${Date.now()}_${existing.length}` as TicketCommentId,
          ticket_id: ticketId,
          author: { kind: 'boss' },
          body: trimmed,
          created_at: nowIso,
        };
        nextComments.set(ticketId, [...existing, comment]);
        const nextTickets = prev.tickets.map((item) =>
          item.id === ticketId
            ? { ...item, updated_at: nowIso, comment_count: item.comment_count + 1 }
            : item,
        );
        return { ...showTickets(prev, nextTickets), ticketCommentsById: nextComments };
      });
      return true;
    },

    reportError: (text) => setState((prev) => withNotice(prev, 'error', text)),
    clearNotice: () => setState((prev) => ({ ...prev, lastNotice: null })),
  };
}

function recomputePreviewProgress(tickets: readonly Ticket[]): readonly Ticket[] {
  const byParent = new Map<TicketId, TicketChildProgress>();
  for (const item of tickets) {
    if (!item.parent_id) continue;
    const prev = byParent.get(item.parent_id) ?? {
      total: 0,
      done: 0,
      in_review: 0,
      in_progress: 0,
      open: 0,
      cancelled: 0,
    };
    byParent.set(item.parent_id, {
      total: prev.total + 1,
      done: prev.done + (item.status === 'done' ? 1 : 0),
      in_review: prev.in_review + (item.status === 'in_review' ? 1 : 0),
      in_progress: prev.in_progress + (item.status === 'in_progress' ? 1 : 0),
      open: prev.open + (item.status === 'open' ? 1 : 0),
      cancelled: prev.cancelled + (item.status === 'cancelled' ? 1 : 0),
    });
  }
  const empty: TicketChildProgress = {
    total: 0,
    done: 0,
    in_review: 0,
    in_progress: 0,
    open: 0,
    cancelled: 0,
  };
  return tickets.map((item) => ({ ...item, child_progress: byParent.get(item.id) ?? empty }));
}
