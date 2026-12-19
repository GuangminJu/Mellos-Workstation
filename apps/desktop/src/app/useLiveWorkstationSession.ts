import { useCallback, useEffect, useRef, useState } from 'react';
import { createHttpDaemonClient, type DaemonClient } from '../api/daemonClient';
import { DaemonEventsSocket } from '../api/eventsSocket';
import { formatApiError } from '../api/httpTransport';
import {
  resolveDaemonConnection,
  subscribeFocusTargetBridge,
  takeInitialFocusTarget,
} from '../api/tauriBridge';
import {
  parseNodeId,
  parseWorkspaceId,
  type AttachmentId,
  type NodeId,
  type WorkspaceId,
} from '../domain/identifiers';
import { err, ok, type Result } from '../domain/result';
import { t } from '../i18n/translate';
import type { AppLaunchRoute } from '../rules/launchMode';
import type { PastedScreenshotDraft } from '../rules/screenshotClipboard';
import {
  INITIAL_WORKSTATION_STATE,
  enterWorkspace,
  patchUnit,
  projectServerEvent,
  selectUnit,
  setBossFamiliarity,
  setEmergencyBrake,
  showCharter,
  showMessages,
  showTree,
  withNotice,
  type WorkstationState,
} from '../state/workstationState';
import type { WorkstationSession } from './workstationSessionTypes';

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

  const reportError = useCallback((text: string) => {
    setState((prev) => withNotice(prev, 'error', text));
  }, []);

  /** The daemon client and the open workspace, or null while there is nothing to act on. */
  const target = useCallback(() => {
    const client = clientRef.current;
    const workspaceId = stateRef.current.activeWorkspaceId;
    return client && workspaceId ? { client, workspaceId } : null;
  }, []);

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

  const openWorkspace = useCallback(
    async (client: DaemonClient, workspaceId: WorkspaceId, preferred: NodeId | null) => {
      const generation = ++openGenerationRef.current;
      eventsSocketRef.current?.dispose();
      eventsSocketRef.current = null;
      setState((prev) => enterWorkspace(prev, workspaceId));

      const loaded = await loadTree(client, workspaceId, preferred);
      if (!loaded || generation !== openGenerationRef.current) return;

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
        },
        onDecodeError(path, expected) {
          reportError(
            t('Ignored malformed event at {path} (expected {expected})', { path, expected }),
          );
        },
        onReconnected() {
          void loadTree(client, workspaceId, null);
          setStreamEpoch((epoch) => epoch + 1);
        },
      });
      eventsSocketRef.current = socket;
      socket.start();
    },
    [loadTree, reportError],
  );

  useEffect(() => {
    let cancelled = false;
    const goOffline = (detail: string) =>
      setState((prev) => ({ ...prev, connectionPhase: 'offline', connectionDetail: detail }));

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
      setState((prev) => ({ ...prev, workspaces: workspaces.value }));

      const launch = route.kind === 'main' ? await takeInitialFocusTarget() : null;
      if (cancelled) return;
      const launchWorkspace = launch?.workspace ? parseWorkspaceId(launch.workspace) : null;
      const launchNode = launch?.node ? parseNodeId(launch.node) : null;
      const workspaceId =
        route.kind === 'popup'
          ? route.workspaceId
          : (route.initialWorkspaceId ??
            (launchWorkspace?.ok ? launchWorkspace.value : null) ??
            workspaces.value[0]?.id ??
            null);
      const nodeId =
        route.kind === 'popup'
          ? route.nodeId
          : (route.initialNodeId ?? (launchNode?.ok ? launchNode.value : null));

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
      const workspace = focus.workspace ? parseWorkspaceId(focus.workspace) : null;
      const node = focus.node ? parseNodeId(focus.node) : null;
      const nodeId = node?.ok ? node.value : null;
      const client = clientRef.current;
      if (workspace?.ok && workspace.value !== stateRef.current.activeWorkspaceId && client) {
        void openWorkspace(client, workspace.value, nodeId);
      } else if (nodeId) {
        setState((prev) => selectUnit(prev, nodeId));
      }
    }).then((stop) => {
      if (cancelled) stop();
      else unlisten = stop;
    });
    return () => {
      cancelled = true;
      unlisten?.();
    };
  }, [openWorkspace]);

  const { activeWorkspaceId, selectedNodeId } = state;
  useEffect(() => {
    const client = clientRef.current;
    if (!client || !activeWorkspaceId || !selectedNodeId) return;
    void client.getCharter(activeWorkspaceId, selectedNodeId).then((charter) => {
      if (charter.ok) setState((prev) => showCharter(prev, charter.value));
      else reportError(formatApiError(charter.error));
    });
    void client
      .listMessages(activeWorkspaceId, selectedNodeId, RECENT_MESSAGE_LIMIT)
      .then((messages) => {
        if (messages.ok) setState((prev) => showMessages(prev, selectedNodeId, messages.value));
        else reportError(formatApiError(messages.error));
      });
  }, [activeWorkspaceId, selectedNodeId, streamEpoch, reportError]);

  const sendBossMessage: WorkstationSession['sendBossMessage'] = useCallback(
    async (node, message, screenshots, clickedPath) => {
      const at = target();
      if (!at) return false;
      const uploaded = await uploadScreenshots(at.client, at.workspaceId, node.id, screenshots);
      if (!uploaded.ok) {
        reportError(t('{error}; message not sent.', { error: uploaded.error }));
        return false;
      }
      const sent = await at.client.sendBossMessage(at.workspaceId, node.id, {
        message,
        clicked_path: clickedPath ?? (node.rel_dir || null),
        attachment_ids: uploaded.value,
      });
      if (!sent.ok) {
        reportError(formatApiError(sent.error));
        return false;
      }
      if (!sent.value) {
        setState((prev) =>
          withNotice(
            prev,
            'info',
            t('{node} is not ready yet; your message is queued for its terminal.', {
              node: node.display_name,
            }),
          ),
        );
      }
      return true;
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

  return {
    state,
    client: clientRef.current,
    previewTranscripts: null,
    retryConnection: () => setConnectNonce((nonce) => nonce + 1),

    selectWorkspace(workspaceId) {
      if (clientRef.current) void openWorkspace(clientRef.current, workspaceId, null);
    },

    selectNode(nodeId) {
      setState((prev) => selectUnit(prev, nodeId));
    },

    setBossFamiliarity(percent) {
      const at = target();
      if (!at) return;
      void at.client.setBossFamiliarity(at.workspaceId, percent).then((saved) => {
        if (saved.ok) setState((prev) => setBossFamiliarity(prev, at.workspaceId, saved.value));
        else reportError(formatApiError(saved.error));
      });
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

    sendBossMessage,
    createUnit,
    reportError,
    clearNotice: () => setState((prev) => ({ ...prev, lastNotice: null })),
  };
}

async function uploadScreenshots(
  client: DaemonClient,
  workspaceId: WorkspaceId,
  nodeId: NodeId,
  drafts: readonly PastedScreenshotDraft[],
): Promise<Result<readonly AttachmentId[], string>> {
  const ids: AttachmentId[] = [];
  for (const draft of drafts) {
    const uploaded = await client.uploadScreenshot(workspaceId, nodeId, {
      mime_type: draft.mimeType,
      data_base64: draft.base64Body,
    });
    if (!uploaded.ok) {
      return err(
        t('Screenshot {filename} failed to upload ({error})', {
          filename: draft.filename,
          error: formatApiError(uploaded.error),
        }),
      );
    }
    ids.push(uploaded.value);
  }
  return ok(ids);
}
