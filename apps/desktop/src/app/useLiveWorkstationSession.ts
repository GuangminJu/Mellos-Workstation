import { useCallback, useEffect, useRef, useState } from 'react';
import { createHttpDaemonClient, type DaemonClient } from '../api/daemonClient';
import { DaemonEventsSocket } from '../api/eventsSocket';
import { formatApiError } from '../api/httpTransport';
import {
  detectTauriRuntime,
  openProjectWindows,
  resolveDaemonConnection,
  revealLauncher,
  subscribeFocusTargetBridge,
} from '../api/tauriBridge';
import {
  parseNodeId,
  type NodeId,
  type WorkspaceId,
} from '../domain/identifiers';
import { isTranslationMode } from '../domain/translation';
import type { WorkspaceSummary } from '../domain/workspace';
import { t } from '../i18n/translate';
import type { AppLaunchRoute } from '../rules/launchMode';
import { readPastedImage, type PastedImage } from '../rules/screenshotClipboard';
import {
  INITIAL_WORKSTATION_STATE,
  appendTicketComment,
  enterWorkspace,
  patchUnit,
  projectServerEvent,
  selectUnit,
  setEmergencyBrake,
  showCharter,
  showMessages,
  showTicketDetail,
  showTickets,
  showTree,
  upsertTicket,
  withNotice,
  type WorkstationState,
} from '../state/workstationState';
import type { WorkstationSession } from './workstationSessionTypes';
import { useLiveTranslationSession } from './useTranslationSession';

const RECENT_MESSAGE_LIMIT = 50;

export function useLiveWorkstationSession(route: AppLaunchRoute): WorkstationSession {
  const clientRef = useRef<DaemonClient | null>(null);
  const eventsSocketRef = useRef<DaemonEventsSocket | null>(null);
  const openGenerationRef = useRef(0);
  const [connectNonce, setConnectNonce] = useState(0);
  /** Events sent while the stream was down are not replayed, so each reconnect reads the daemon again. */
  const [streamEpoch, setStreamEpoch] = useState(0);
  const [state, setState] = useState<WorkstationState>(INITIAL_WORKSTATION_STATE);
  const stateRef = useRef(state);
  stateRef.current = state;

  const translationEnabled = isTranslationMode();
  const translationController = useLiveTranslationSession({
    enabled: translationEnabled,
    client: clientRef.current,
    workspaceId: state.activeWorkspaceId,
    selectedNodeId: state.selectedNodeId,
    streamEpoch,
  });
  const handleTranslationEventRef = useRef(translationController.handleServerEvent);
  handleTranslationEventRef.current = translationController.handleServerEvent;

  const reportError = useCallback((text: string) => {
    setState((prev) => withNotice(prev, 'error', text));
  }, []);

  /** The daemon client and the open workspace, or null while there is nothing to act on. */
  const target = useCallback(() => {
    const client = clientRef.current;
    const workspaceId = stateRef.current.activeWorkspaceId;
    return client && workspaceId ? { client, workspaceId } : null;
  }, []);

  const loadCharter = useCallback(
    (client: DaemonClient, workspaceId: WorkspaceId, nodeId: NodeId) => {
      void client.getCharter(workspaceId, nodeId).then((charter) => {
        if (charter.ok) setState((prev) => showCharter(prev, charter.value));
        else reportError(formatApiError(charter.error));
      });
    },
    [reportError],
  );

  /** Returns whether the tree loaded. */
  const loadTree = useCallback(
    async (client: DaemonClient, workspaceId: WorkspaceId, preferred: NodeId | null) => {
      const tree = await client.getTree(workspaceId);
      setState((prev) => {
        if (prev.activeWorkspaceId !== workspaceId) return prev;
        if (!tree.ok) {
          return {
            ...prev,
            connectionPhase: 'offline',
            connectionDetail: t('Workspace {workspace} tree failed to load: {error}', {
              workspace: workspaceId,
              error: formatApiError(tree.error),
            }),
          };
        }
        return {
          ...showTree(prev, tree.value, preferred),
          connectionPhase: 'connected',
          connectionDetail: null,
        };
      });
      return tree.ok;
    },
    [],
  );

  const loadTickets = useCallback(
    async (client: DaemonClient, workspaceId: WorkspaceId) => {
      const listed = await client.listTickets(workspaceId);
      if (listed.ok) {
        setState((prev) =>
          prev.activeWorkspaceId === workspaceId ? showTickets(prev, listed.value) : prev,
        );
      }
    },
    [],
  );

  const openWorkspace = useCallback(
    async (client: DaemonClient, workspaceId: WorkspaceId, preferred: NodeId | null) => {
      const generation = ++openGenerationRef.current;
      eventsSocketRef.current?.dispose();
      eventsSocketRef.current = null;
      setState((prev) => enterWorkspace(prev, workspaceId));

      const loaded = await loadTree(client, workspaceId, preferred);
      if (!loaded || generation !== openGenerationRef.current) return;
      void loadTickets(client, workspaceId);

      const socket = new DaemonEventsSocket(client, workspaceId, {
        onStatusChanged(status, detail) {
          setState((prev) =>
            prev.connectionPhase === 'offline'
              ? prev
              : {
                  ...prev,
                  connectionPhase: status === 'connected' ? 'connected' : 'connecting',
                  connectionDetail: status === 'connected' ? null : detail,
                },
          );
        },
        onEnvelope(envelope) {
          setState((prev) => projectServerEvent(prev, envelope));
          handleTranslationEventRef.current(envelope);
          // A tree update follows every change to the unit files, a charter edited on disk included.
          const shown = stateRef.current.selectedNodeId;
          if (envelope.event.type === 'TreeUpdated' && shown) loadCharter(client, workspaceId, shown);
        },
        onDecodeError(path, expected) {
          reportError(
            t('Ignored malformed event at {path} (expected {expected})', { path, expected }),
          );
        },
        onReconnected() {
          void loadTree(client, workspaceId, null);
          void loadTickets(client, workspaceId);
          setStreamEpoch((epoch) => epoch + 1);
        },
      });
      eventsSocketRef.current = socket;
      socket.start();
    },
    [loadCharter, loadTickets, loadTree, reportError],
  );

  useEffect(() => {
    let cancelled = false;
    const isLauncher =
      route.kind === 'main' && route.initialWorkspaceId === null && detectTauriRuntime();
    // The launcher is made hidden and shows itself only when it has no project to hand over to.
    const goOffline = (detail: string) => {
      setState((prev) => ({ ...prev, connectionPhase: 'offline', connectionDetail: detail }));
      if (isLauncher) void revealLauncher();
    };

    async function bootstrap() {
      setState((prev) => ({
        ...prev,
        connectionPhase: 'connecting',
        connectionDetail: t('Connecting to mellosd…'),
      }));
      const resolved = await resolveDaemonConnection();
      if (cancelled) return;
      if (!resolved.ok) return goOffline(resolved.error);

      const client = createHttpDaemonClient(resolved.value);
      clientRef.current = client;

      const health = await client.getHealth();
      if (cancelled) return;
      if (!health.ok) {
        return goOffline(
          t('mellosd unreachable at {url} — start mellosd or open ?preview=1 to look at the interface.', {
            url: client.baseUrl,
          }),
        );
      }

      const workspaces = await client.listWorkspaces();
      if (cancelled) return;
      if (!workspaces.ok) return goOffline(formatApiError(workspaces.error));
      setState((prev) => ({ ...prev, daemonVersion: health.value, workspaces: workspaces.value }));

      if (isLauncher) {
        const activeWorkspaceIds = await findWorkspacesWithRunningUnits(client, workspaces.value);
        if (cancelled) return;
        const opened = await openProjectWindows(
          workspaces.value.map((workspace) => workspace.id),
          activeWorkspaceIds,
        );
        if (cancelled) return;
        if (!opened.ok) return goOffline(opened.error);
      }
      const workspaceId =
        route.kind === 'popup'
          ? route.workspaceId
          : (route.initialWorkspaceId ?? (isLauncher ? null : (workspaces.value[0]?.id ?? null)));
      const nodeId = route.kind === 'popup' ? route.nodeId : route.initialNodeId;

      if (workspaceId) {
        await openWorkspace(client, workspaceId, nodeId);
      } else {
        setState((prev) => ({ ...prev, connectionPhase: 'connected', connectionDetail: null }));
      }
    }

    void bootstrap();
    return () => {
      cancelled = true;
      eventsSocketRef.current?.dispose();
      eventsSocketRef.current = null;
    };
  }, [connectNonce, openWorkspace, route]);

  useEffect(() => {
    let unlisten: (() => void) | null = null;
    let cancelled = false;
    void subscribeFocusTargetBridge((focus) => {
      const node = focus.node ? parseNodeId(focus.node) : null;
      if (node?.ok) setState((prev) => selectUnit(prev, node.value));
    }).then((stop) => {
      if (cancelled) stop();
      else unlisten = stop;
    });
    return () => {
      cancelled = true;
      unlisten?.();
    };
  }, []);

  const { activeWorkspaceId, selectedNodeId } = state;
  useEffect(() => {
    const client = clientRef.current;
    if (!client || !activeWorkspaceId || !selectedNodeId) return;
    loadCharter(client, activeWorkspaceId, selectedNodeId);
    void client
      .listMessages(activeWorkspaceId, selectedNodeId, RECENT_MESSAGE_LIMIT)
      .then((messages) => {
        if (messages.ok) setState((prev) => showMessages(prev, selectedNodeId, messages.value));
        else reportError(formatApiError(messages.error));
      });
  }, [activeWorkspaceId, selectedNodeId, streamEpoch, loadCharter, reportError]);

  const saveScreenshot: WorkstationSession['saveScreenshot'] = useCallback(
    async (node, image) => {
      const at = target();
      if (!at) return null;
      let pasted: PastedImage;
      try {
        pasted = await readPastedImage(image);
      } catch (error) {
        reportError(
          t('Pasted screenshot is unreadable: {error}', {
            error: error instanceof Error ? error.message : String(error),
          }),
        );
        return null;
      }
      const saved = await at.client.saveScreenshot(at.workspaceId, node.id, {
        mime_type: pasted.mimeType,
        data_base64: pasted.base64Body,
      });
      if (!saved.ok) {
        reportError(t('The pasted screenshot was not saved: {error}', { error: formatApiError(saved.error) }));
        return null;
      }
      return saved.value;
    },
    [reportError, target],
  );

  const createUnit: WorkstationSession['createUnit'] = useCallback(
    async (request) => {
      const at = target();
      if (!at) return false;
      const created = await at.client.createUnit(at.workspaceId, request);
      if (!created.ok) {
        reportError(formatApiError(created.error));
        return false;
      }
      await loadTree(at.client, at.workspaceId, created.value);
      return true;
    },
    [loadTree, reportError, target],
  );

  const createAuditor: WorkstationSession['createAuditor'] = useCallback(
    async (request) => {
      const at = target();
      if (!at) return false;
      const created = await at.client.createAuditor(at.workspaceId, request);
      if (!created.ok) {
        reportError(formatApiError(created.error));
        return false;
      }
      await loadTree(at.client, at.workspaceId, created.value);
      return true;
    },
    [loadTree, reportError, target],
  );

  const loadTicketDetail: WorkstationSession['loadTicketDetail'] = useCallback(
    async (ticketId) => {
      const at = target();
      if (!at) return null;
      const fetched = await at.client.getTicketDetail(at.workspaceId, ticketId);
      if (!fetched.ok) {
        reportError(formatApiError(fetched.error));
        return null;
      }
      setState((prev) => showTicketDetail(prev, fetched.value));
      return fetched.value;
    },
    [reportError, target],
  );

  return {
    state,
    client: clientRef.current,
    translation: translationController.session,
    previewTranscripts: null,
    retryConnection: () => setConnectNonce((nonce) => nonce + 1),

    selectNode(nodeId) {
      setState((prev) => selectUnit(prev, nodeId));
    },

    toggleEmergencyBrake() {
      const at = target();
      if (!at) return;
      const engage = !(state.tree?.workspace.emergency_brake_active ?? false);
      void at.client.setEmergencyBrake(at.workspaceId, engage).then((brake) => {
        if (brake.ok) {
          setState((prev) =>
            setEmergencyBrake(prev, at.workspaceId, brake.value.active, brake.value.reason),
          );
        } else {
          reportError(formatApiError(brake.error));
        }
      });
    },

    wakeNode(nodeId) {
      const at = target();
      if (!at) return;
      void at.client.wakeNode(at.workspaceId, nodeId).then((woken) => {
        if (woken.ok) {
          setState((prev) =>
            prev.activeWorkspaceId === at.workspaceId
              ? patchUnit(prev, nodeId, {
                  active_pty_id: woken.value.pty_id,
                  runtime_state: woken.value.runtime_state,
                  session_id: woken.value.session_id,
                })
              : prev,
          );
        } else {
          reportError(formatApiError(woken.error));
        }
      });
    },

    confirmTerminalReady(nodeId) {
      const at = target();
      if (!at) return;
      void at.client.confirmTerminalReady(at.workspaceId, nodeId).then((readiness) => {
        if (readiness.ok) {
          setState((prev) =>
            prev.activeWorkspaceId === at.workspaceId
              ? patchUnit(prev, nodeId, readiness.value)
              : prev,
          );
        } else {
          reportError(formatApiError(readiness.error));
        }
      });
    },

    saveScreenshot,
    createUnit,
    createAuditor,

    setUnitAgent(node, agent) {
      const at = target();
      if (!at) return;
      void at.client.setUnitAgent(at.workspaceId, node.id, agent).then((saved) => {
        if (saved.ok) void loadTree(at.client, at.workspaceId, node.id);
        else reportError(formatApiError(saved.error));
      });
    },

    setUnitModel(node, model) {
      const at = target();
      if (!at) return;
      void at.client.setUnitModel(at.workspaceId, node.id, model).then((saved) => {
        if (saved.ok) void loadTree(at.client, at.workspaceId, node.id);
        else reportError(formatApiError(saved.error));
      });
    },

    setUnitCodexAppListing(node, listed) {
      const at = target();
      if (!at) return;
      void at.client.setUnitCodexAppListing(at.workspaceId, node.id, listed).then((saved) => {
        if (saved.ok) void loadTree(at.client, at.workspaceId, node.id);
        else reportError(formatApiError(saved.error));
      });
    },

    async saveCharter(node, charterMd) {
      const at = target();
      if (!at) return false;
      const saved = await at.client.setCharter(at.workspaceId, node.id, charterMd);
      if (saved.ok) {
        setState((prev) => showCharter(prev, saved.value));
        if (translationEnabled) {
          translationController.session.requestDocumentTranslation({
            kind: 'charter',
            node_id: node.id,
            refresh: true,
          });
        }
      } else {
        reportError(formatApiError(saved.error));
      }
      return saved.ok;
    },

    async saveInstructions(node, instructionsMd) {
      const at = target();
      if (!at) return false;
      const saved = await at.client.setInstructions(at.workspaceId, node.id, instructionsMd);
      if (saved.ok) {
        setState((prev) => showCharter(prev, saved.value));
        if (translationEnabled) {
          translationController.session.requestDocumentTranslation({
            kind: 'instructions',
            node_id: node.id,
            refresh: true,
          });
        }
      } else {
        reportError(formatApiError(saved.error));
      }
      return saved.ok;
    },

    loadTicketDetail,

    async createTicket(request) {
      const at = target();
      if (!at) return null;
      const created = await at.client.createTicket(at.workspaceId, request);
      if (!created.ok) {
        reportError(formatApiError(created.error));
        return null;
      }
      setState((prev) => upsertTicket(prev, created.value));
      void loadTickets(at.client, at.workspaceId);
      return created.value;
    },

    async updateTicket(ticketId, patch) {
      const at = target();
      if (!at) return null;
      const updated = await at.client.updateTicket(at.workspaceId, ticketId, patch);
      if (!updated.ok) {
        reportError(formatApiError(updated.error));
        return null;
      }
      setState((prev) => upsertTicket(prev, updated.value));
      void loadTickets(at.client, at.workspaceId);
      return updated.value;
    },

    async addTicketComment(ticketId, body) {
      const at = target();
      if (!at) return false;
      const posted = await at.client.addTicketComment(at.workspaceId, ticketId, body);
      if (!posted.ok) {
        reportError(formatApiError(posted.error));
        return false;
      }
      setState((prev) =>
        appendTicketComment(upsertTicket(prev, posted.value.ticket), ticketId, posted.value.comment),
      );
      return true;
    },

    reportError,
    clearNotice: () => setState((prev) => ({ ...prev, lastNotice: null })),
  };
}

/**
 * Used only as a first-run fallback when `open-windows.json` does not exist yet: identifies which
 * workspaces currently have running agent units so active projects reopen without opening dormant ones.
 */
async function findWorkspacesWithRunningUnits(
  client: DaemonClient,
  workspaces: readonly WorkspaceSummary[],
): Promise<readonly WorkspaceId[]> {
  const checked = await Promise.all(
    workspaces.map(async (workspace) => {
      const tree = await client.getTree(workspace.id);
      if (!tree.ok) return null;
      const hasRunning = tree.value.nodes.some(
        (node) =>
          node.active_pty_id !== null ||
          node.runtime_state === 'Working' ||
          node.runtime_state === 'Waiting' ||
          node.runtime_state === 'Blocked',
      );
      return hasRunning ? workspace.id : null;
    }),
  );
  return checked.filter((id): id is WorkspaceId => id !== null);
}
