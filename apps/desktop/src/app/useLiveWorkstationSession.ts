import { useCallback, useEffect, useRef, useState } from 'react';
import { createHttpDaemonClient, type DaemonClient } from '../api/daemonClient';
import { DaemonEventsSocket } from '../api/eventsSocket';
import { formatApiError, type ApiError } from '../api/httpTransport';
import {
  bindPttShortcut,
  resolveDaemonConnection,
  subscribeFocusTargetBridge,
  takeInitialFocusTarget,
  subscribePttBridge,
} from '../api/tauriBridge';
import type { DirectoryDeleteApproval, Thought, Waiver } from '../domain/governance';
import {
  parseNodeId,
  parseWorkspaceId,
  type AttachmentId,
  type NodeId,
  type WorkspaceId,
} from '../domain/identifiers';
import { err, ok, type Result } from '../domain/result';
import type { TreeNode } from '../domain/topology';
import type { ParticipationMode, VoiceAnnouncePolicy } from '../domain/workspace';
import { t } from '../i18n/translate';
import type { AppLaunchRoute } from '../rules/launchMode';
import type { PastedScreenshotDraft } from '../rules/screenshotClipboard';
import {
  createInitialWorkstationState,
  enterWorkspace,
  projectServerEvent,
  type WorkstationState,
} from '../state/workstationState';
import type { WorkstationSession } from './workstationSessionTypes';

export function useLiveWorkstationSession(route: AppLaunchRoute): WorkstationSession {
  const clientRef = useRef<DaemonClient | null>(null);
  const eventsSocketRef = useRef<DaemonEventsSocket | null>(null);
  const activeWorkspaceIdRef = useRef<WorkspaceId | null>(null);
  const selectedNodeIdRef = useRef<NodeId | null>(null);
  const openGenerationRef = useRef(0);
  const [connectNonce, setConnectNonce] = useState(0);
  const [state, setState] = useState<WorkstationState>(() => createInitialWorkstationState(false));

  activeWorkspaceIdRef.current = state.activeWorkspaceId;
  selectedNodeIdRef.current = state.selectedNodeId;

  const refreshNodeTelemetry = useCallback(
    async (client: DaemonClient, workspaceId: WorkspaceId, nodeId: NodeId) => {
      const [charterRes, diffGateRes] = await Promise.all([
        client.getNodeCharter(workspaceId, nodeId),
        client.getNodeDiffGate(workspaceId, nodeId),
      ]);
      setState((prev) => {
        const nextCharter = new Map(prev.charterByNode);
        if (charterRes.ok) {
          nextCharter.set(nodeId, charterRes.value);
        }
        const nextDiffGate = new Map(prev.diffGateByNode);
        if (diffGateRes.ok) {
          nextDiffGate.set(nodeId, diffGateRes.value);
        }
        return {
          ...prev,
          charterByNode: nextCharter,
          diffGateByNode: nextDiffGate,
        };
      });
    },
    [],
  );

  /** Returns whether the workspace tree loaded. */
  const loadWorkspaceSnapshot = useCallback(
    async (
      client: DaemonClient,
      workspaceId: WorkspaceId,
      preferredNodeId: NodeId | null,
    ): Promise<boolean> => {
      const [treeRes, thoughtsRes, ordersRes, waiversRes, deletesRes, timelineRes, metricsRes] =
        await Promise.all([
          client.getTree(workspaceId),
          client.listThoughts(workspaceId, { limit: 100 }),
          client.listOrders(workspaceId),
          client.listWaivers(workspaceId),
          client.listDirectoryDeleteApprovals(workspaceId),
          client.getTimeline(workspaceId, { limit: 60 }),
          client.getMetrics(workspaceId),
        ]);

      if (!treeRes.ok) {
        setState((prev) =>
          prev.activeWorkspaceId !== workspaceId
            ? prev
            : {
                ...enterWorkspace(prev, workspaceId),
                connectionPhase: 'offline',
                connectionDetail: t('Workspace {workspace} tree failed to load: {error}', {
                  workspace: workspaceId,
                  error: formatApiError(treeRes.error),
                }),
              },
        );
        return false;
      }

      const failures: string[] = [];
      function settle<T>(label: string, res: Result<T, ApiError>, empty: T): T {
        if (res.ok) return res.value;
        failures.push(`${label} (${formatApiError(res.error)})`);
        return empty;
      }
      const thoughts = settle(t('thoughts'), thoughtsRes, []);
      const orders = settle(t('orders'), ordersRes, { orders: [], groups: [] });
      const waivers = settle(t('waivers'), waiversRes, []);
      const deleteApprovals = settle(t('delete approvals'), deletesRes, []);
      const timeline = settle(t('timeline'), timelineRes, []);
      const metrics = settle(t('metrics'), metricsRes, null);

      const tree = treeRes.value;
      const chosenNode =
        (preferredNodeId && tree.nodes.some((n) => n.id === preferredNodeId)
          ? preferredNodeId
          : tree.nodes.find((n) => n.own_pulse === 'red')?.id ??
            tree.nodes.find((n) => n.own_pulse === 'yellow')?.id ??
            tree.root_node_id) ?? null;

      setState((prev) =>
        prev.activeWorkspaceId !== workspaceId
          ? prev
          : {
              ...prev,
              connectionPhase: 'connected',
              connectionDetail: null,
              tree,
              selectedNodeId: chosenNode,
              thoughts,
              orders: orders.orders,
              orderGroups: orders.groups,
              waivers,
              deleteApprovals,
              timeline,
              metrics,
              lastNotice:
                failures.length > 0
                  ? {
                      kind: 'error',
                      text: t('Workspace {workspace} failed to load: {failures}', {
                        workspace: workspaceId,
                        failures: failures.join('; '),
                      }),
                    }
                  : prev.lastNotice,
            },
      );

      if (chosenNode) {
        void refreshNodeTelemetry(client, workspaceId, chosenNode);
      }
      return true;
    },
    [refreshNodeTelemetry],
  );

  const openWorkspace = useCallback(
    async (
      client: DaemonClient,
      workspaceId: WorkspaceId,
      preferredNodeId: NodeId | null,
    ): Promise<void> => {
      const generation = ++openGenerationRef.current;
      eventsSocketRef.current?.dispose();
      eventsSocketRef.current = null;
      setState((prev) => enterWorkspace(prev, workspaceId));

      const loaded = await loadWorkspaceSnapshot(client, workspaceId, preferredNodeId);
      if (!loaded || generation !== openGenerationRef.current) return;

      const ws = new DaemonEventsSocket(client, workspaceId, {
        onStatusChanged(wsStatus, detail) {
          setState((prev) => ({
            ...prev,
            wsStatus,
            connectionPhase:
              wsStatus === 'connected'
                ? 'connected'
                : prev.connectionPhase === 'offline'
                  ? 'offline'
                  : 'connecting',
            connectionDetail: detail ?? prev.connectionDetail,
          }));
        },
        onEnvelope(envelope) {
          setState((prev) => projectServerEvent(prev, envelope));
        },
        onDecodeError(path, expected) {
          setState((prev) => ({
            ...prev,
            lastNotice: {
              kind: 'error',
              text: t('Ignored malformed event at {path} (expected {expected})', {
                path,
                expected,
              }),
            },
          }));
        },
        onReconnected() {
          void loadWorkspaceSnapshot(client, workspaceId, selectedNodeIdRef.current);
        },
      });
      eventsSocketRef.current = ws;
      ws.start();
    },
    [loadWorkspaceSnapshot],
  );

  useEffect(() => {
    let cancelled = false;
    async function bootstrap() {
      setState((prev) => ({
        ...prev,
        connectionPhase: 'connecting',
        connectionDetail: t('Connecting to local mellosd control plane (127.0.0.1)…'),
      }));
      const resolved = await resolveDaemonConnection();
      if (cancelled) return;
      if (!resolved.ok) {
        setState((prev) => ({
          ...prev,
          connectionPhase: 'offline',
          connectionDetail: resolved.error,
        }));
        return;
      }
      const config = resolved.value;

      const client = createHttpDaemonClient({
        baseUrl: config.baseUrl,
        wsBaseUrl: config.wsBaseUrl,
        daemonKey: config.daemonKey,
      });
      clientRef.current = client;

      const health = await client.getHealth();
      if (cancelled) return;
      if (!health.ok) {
        setState((prev) => ({
          ...prev,
          connectionPhase: 'offline',
          connectionDetail: t(
            'mellosd unreachable at {url} — start mellosd or open ?preview=1 for UI inspection.',
            { url: config.baseUrl },
          ),
        }));
        return;
      }

      const workspacesRes = await client.listWorkspaces();
      if (cancelled) return;
      if (!workspacesRes.ok) {
        setState((prev) => ({
          ...prev,
          connectionPhase: 'offline',
          connectionDetail: formatApiError(workspacesRes.error),
        }));
        return;
      }

      const workspaces = workspacesRes.value;
      setState((prev) => ({ ...prev, workspaces }));

      const launch = route.kind === 'main' ? await takeInitialFocusTarget() : null;
      if (cancelled) return;
      const launchWorkspace = launch?.workspace ? parseWorkspaceId(launch.workspace) : null;
      const launchNode = launch?.node ? parseNodeId(launch.node) : null;
      const targetWorkspaceId =
        route.kind === 'popup'
          ? route.workspaceId
          : route.initialWorkspaceId ??
            (launchWorkspace?.ok ? launchWorkspace.value : null) ??
            workspaces[0]?.id ??
            null;
      const targetNodeId =
        route.kind === 'popup'
          ? route.nodeId
          : route.initialNodeId ?? (launchNode?.ok ? launchNode.value : null);

      if (targetWorkspaceId) {
        await openWorkspace(client, targetWorkspaceId, targetNodeId);
      } else {
        setState((prev) => ({
          ...prev,
          connectionPhase: 'connected',
          connectionDetail: null,
        }));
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
    let cleanupPtt: (() => void) | null = null;
    let cleanupFocus: (() => void) | null = null;

    void subscribePttBridge((signal) => {
      setState((prev) => ({
        ...prev,
        pttActive: signal.pressed,
        pttShortcut: signal.shortcut,
      }));
    }).then((unlisten) => {
      cleanupPtt = unlisten;
    });

    void subscribeFocusTargetBridge((target) => {
      const parsedWorkspace = target.workspace ? parseWorkspaceId(target.workspace) : null;
      const parsedNode = target.node ? parseNodeId(target.node) : null;
      const targetWsId = parsedWorkspace?.ok ? parsedWorkspace.value : null;
      const targetNodeId = parsedNode?.ok ? parsedNode.value : null;

      if (targetWsId && targetWsId !== activeWorkspaceIdRef.current && clientRef.current) {
        void openWorkspace(clientRef.current, targetWsId, targetNodeId);
        return;
      }
      if (targetNodeId) {
        setState((prev) => ({ ...prev, selectedNodeId: targetNodeId }));
        if (clientRef.current && activeWorkspaceIdRef.current) {
          void refreshNodeTelemetry(clientRef.current, activeWorkspaceIdRef.current, targetNodeId);
        }
      }
    }).then((unlisten) => {
      cleanupFocus = unlisten;
    });

    return () => {
      cleanupPtt?.();
      cleanupFocus?.();
    };
  }, [openWorkspace, refreshNodeTelemetry]);

  const pttHotkey = state.tree?.workspace.voice_config.ptt_hotkey ?? null;
  useEffect(() => {
    if (route.kind !== 'main' || pttHotkey === null) return;
    let cancelled = false;
    void bindPttShortcut(pttHotkey).then((bound) => {
      if (cancelled) return;
      setState((prev) =>
        bound.ok
          ? { ...prev, pttShortcut: bound.value?.shortcut ?? null }
          : { ...prev, pttShortcut: null, lastNotice: { kind: 'error', text: bound.error } },
      );
    });
    return () => {
      cancelled = true;
    };
  }, [route.kind, pttHotkey]);

  const selectWorkspace = useCallback(
    async (workspaceId: WorkspaceId) => {
      if (clientRef.current) {
        await openWorkspace(clientRef.current, workspaceId, null);
      }
    },
    [openWorkspace],
  );

  const selectNode = useCallback(
    (nodeId: NodeId) => {
      setState((prev) => {
        const node = prev.tree?.nodes.find((n) => n.id === nodeId);
        const parentId = node?.parent_id ?? prev.splitSecondaryNodeId;
        return {
          ...prev,
          selectedNodeId: nodeId,
          splitSecondaryNodeId: parentId && parentId !== nodeId ? parentId : prev.splitSecondaryNodeId,
        };
      });
      if (clientRef.current && activeWorkspaceIdRef.current) {
        void refreshNodeTelemetry(clientRef.current, activeWorkspaceIdRef.current, nodeId);
      }
    },
    [refreshNodeTelemetry],
  );

  const toggleSplitTerminal = useCallback(() => {
    setState((prev) => {
      if (prev.splitSecondaryNodeId) {
        return { ...prev, splitSecondaryNodeId: null };
      }
      const selected = prev.tree?.nodes.find((n) => n.id === prev.selectedNodeId);
      const fallback =
        selected?.parent_id ??
        prev.tree?.nodes.find((n) => n.id !== prev.selectedNodeId)?.id ??
        null;
      return { ...prev, splitSecondaryNodeId: fallback };
    });
  }, []);

  const setBossFamiliarity = useCallback(async (percent: number | null) => {
    const wsId = activeWorkspaceIdRef.current;
    const client = clientRef.current;
    if (!wsId || !client) return;
    const res = await client.setBossFamiliarity(wsId, percent);
    if (res.ok) {
      setState((prev) => ({
        ...prev,
        workspaces: prev.workspaces.map((w) =>
          w.id === wsId ? { ...w, boss_familiarity: res.value } : w,
        ),
        tree: prev.tree
          ? { ...prev.tree, workspace: { ...prev.tree.workspace, boss_familiarity: res.value } }
          : null,
      }));
    } else {
      setState((prev) => ({ ...prev, lastNotice: { kind: 'error', text: formatApiError(res.error) } }));
    }
  }, []);

  const setParticipationMode = useCallback(async (mode: ParticipationMode) => {
    const wsId = activeWorkspaceIdRef.current;
    const client = clientRef.current;
    if (!wsId || !client) return;
    const res = await client.setParticipationMode(wsId, mode);
    if (res.ok) {
      setState((prev) => ({
        ...prev,
        workspaces: prev.workspaces.map((w) =>
          w.id === wsId ? { ...w, participation_mode: res.value.participation_mode } : w,
        ),
        tree: prev.tree
          ? {
              ...prev.tree,
              workspace: { ...prev.tree.workspace, participation_mode: res.value.participation_mode },
            }
          : null,
      }));
    } else {
      setState((prev) => ({ ...prev, lastNotice: { kind: 'error', text: formatApiError(res.error) } }));
    }
  }, []);

  const setVoicePolicy = useCallback(
    async (policy: VoiceAnnouncePolicy) => {
      const wsId = activeWorkspaceIdRef.current;
      const client = clientRef.current;
      const currentConfig = state.tree?.workspace.voice_config;
      if (!wsId || !client || !currentConfig) return;
      const updated = { ...currentConfig, enabled: policy !== 'muted', announce_policy: policy };
      const res = await client.updateVoiceConfig(wsId, updated);
      if (res.ok) {
        setState((prev) => ({
          ...prev,
          tree: prev.tree
            ? { ...prev.tree, workspace: { ...prev.tree.workspace, voice_config: res.value } }
            : null,
        }));
      } else {
        setState((prev) => ({ ...prev, lastNotice: { kind: 'error', text: formatApiError(res.error) } }));
      }
    },
    [state.tree?.workspace.voice_config],
  );

  const toggleEmergencyBrake = useCallback(async () => {
    const wsId = activeWorkspaceIdRef.current;
    const client = clientRef.current;
    if (!wsId || !client) return;
    const nextActive = !(state.tree?.workspace.emergency_brake_active ?? false);
    const reason = nextActive ? t('Engaged by BOSS from Top Command Bar') : null;
    const res = await client.setEmergencyBrake(wsId, {
      active: nextActive,
      reason,
      scope: 'workspace',
    });
    if (res.ok) {
      setState((prev) => ({
        ...prev,
        tree: prev.tree
          ? {
              ...prev.tree,
              workspace: {
                ...prev.tree.workspace,
                emergency_brake_active: res.value.active,
                emergency_brake_reason: res.value.reason,
              },
            }
          : null,
      }));
    } else {
      setState((prev) => ({ ...prev, lastNotice: { kind: 'error', text: formatApiError(res.error) } }));
    }
  }, [state.tree?.workspace.emergency_brake_active]);

  const applyDiskGovernance = useCallback(async () => {
    const wsId = activeWorkspaceIdRef.current;
    const client = clientRef.current;
    if (!wsId || !client) return;
    const res = await client.reloadTopology(wsId);
    if (!res.ok) {
      setState((prev) => ({ ...prev, lastNotice: { kind: 'error', text: formatApiError(res.error) } }));
    }
  }, []);

  const wakeNode = useCallback(async (nodeId: NodeId) => {
    const wsId = activeWorkspaceIdRef.current;
    const client = clientRef.current;
    if (!wsId || !client) return;
    const res = await client.wakeNode(wsId, nodeId);
    if (res.ok) {
      setState((prev) => ({
        ...prev,
        tree: prev.tree
          ? {
              ...prev.tree,
              nodes: prev.tree.nodes.map((node) =>
                node.id === nodeId
                  ? {
                      ...node,
                      runtime_state: res.value.runtime_state,
                      active_pty_id: res.value.pty_id,
                      session_id: res.value.session_id,
                    }
                  : node,
              ),
            }
          : null,
      }));
    } else {
      setState((prev) => ({ ...prev, lastNotice: { kind: 'error', text: formatApiError(res.error) } }));
    }
  }, []);

  const ruleConflictAndNotifyBoth = useCallback(
    async (
      thought: Thought,
      rulingText: string,
      screenshots: readonly PastedScreenshotDraft[],
    ) => {
      const wsId = activeWorkspaceIdRef.current;
      const client = clientRef.current;
      if (!wsId || !client) return false;
      const uploaded = await uploadDraftScreenshots(client, wsId, thought.node_id, screenshots);
      if (!uploaded.ok) {
        setState((prev) => ({
          ...prev,
          lastNotice: { kind: 'error', text: t('{error}; ruling not sent.', { error: uploaded.error }) },
        }));
        return false;
      }
      const attachmentIds = uploaded.value;
      if (thought.conflict_context) {
        const res = await client.ruleConflict(wsId, thought.id, {
          ruling: rulingText,
          action: 'override_parent',
          work_order_id: thought.conflict_context.work_order_id,
          attachment_ids: attachmentIds,
          waiver_spec: null,
        });
        if (res.ok) {
          setState((prev) => ({
            ...prev,
            thoughts: prev.thoughts.map((t) => (t.id === thought.id ? res.value.thought : t)),
            lastNotice: {
              kind: 'info',
              text: t('Conflict ruled & synced to {nodes}.', {
                nodes: res.value.notified_nodes.join(', '),
              }),
            },
          }));
        } else {
          setState((prev) => ({ ...prev, lastNotice: { kind: 'error', text: formatApiError(res.error) } }));
        }
        return res.ok;
      }
      const res = await client.replyThought(wsId, thought.id, {
        message: rulingText,
        lift_soft_pause: true,
        attachment_ids: attachmentIds,
        cc_parent: true,
      });
      if (res.ok) {
        setState((prev) => ({
          ...prev,
          thoughts: prev.thoughts.map((t) => (t.id === thought.id ? res.value.thought : t)),
          lastNotice: { kind: 'info', text: t('BOSS reply delivered and Soft-Pause lifted.') },
        }));
      } else {
        setState((prev) => ({ ...prev, lastNotice: { kind: 'error', text: formatApiError(res.error) } }));
      }
      return res.ok;
    },
    [],
  );

  const approveWaiverFromConflict = useCallback(
    async (
      thought: Thought,
      rulingText: string,
      screenshots: readonly PastedScreenshotDraft[],
    ) => {
      const wsId = activeWorkspaceIdRef.current;
      const client = clientRef.current;
      if (!wsId || !client) return false;
      const expiresAt = new Date(Date.now() + 7 * 86_400_000).toISOString();
      const uploaded = await uploadDraftScreenshots(client, wsId, thought.node_id, screenshots);
      if (!uploaded.ok) {
        setState((prev) => ({
          ...prev,
          lastNotice: { kind: 'error', text: t('{error}; waiver not sent.', { error: uploaded.error }) },
        }));
        return false;
      }
      const attachmentIds = uploaded.value;
      const res = await client.ruleConflict(wsId, thought.id, {
        ruling: rulingText,
        action: 'grant_waiver',
        work_order_id: thought.conflict_context?.work_order_id ?? null,
        attachment_ids: attachmentIds,
        waiver_spec: {
          rule: thought.category,
          reason: rulingText,
          expires_at: expiresAt,
          scope_files: thought.evidence.length > 0 ? thought.evidence : ['*'],
        },
      });
      if (res.ok) {
        setState((prev) => ({
          ...prev,
          thoughts: prev.thoughts.map((t) => (t.id === thought.id ? res.value.thought : t)),
          waivers: res.value.created_waiver
            ? [res.value.created_waiver, ...prev.waivers]
            : prev.waivers,
          lastNotice: { kind: 'info', text: t('BOSS waiver approved and persisted.') },
        }));
      } else {
        setState((prev) => ({ ...prev, lastNotice: { kind: 'error', text: formatApiError(res.error) } }));
      }
      return res.ok;
    },
    [],
  );

  const trackInWatchlist = useCallback(async (thought: Thought, note: string) => {
    const wsId = activeWorkspaceIdRef.current;
    const client = clientRef.current;
    if (!wsId || !client) return;
    const res = await client.resolveThought(wsId, thought.id, {
      status: 'watchlist',
      resolution: note,
    });
    if (res.ok) {
      setState((prev) => ({
        ...prev,
        thoughts: prev.thoughts.map((t) => (t.id === thought.id ? res.value : t)),
      }));
    } else {
      setState((prev) => ({ ...prev, lastNotice: { kind: 'error', text: formatApiError(res.error) } }));
    }
  }, []);

  const sendBossMessage = useCallback(
    async (
      node: TreeNode,
      message: string,
      screenshots: readonly PastedScreenshotDraft[],
      clickedPath: string | null = null,
    ) => {
      const wsId = activeWorkspaceIdRef.current;
      const client = clientRef.current;
      if (!wsId || !client) return false;
      const uploaded = await uploadDraftScreenshots(client, wsId, node.id, screenshots);
      if (!uploaded.ok) {
        setState((prev) => ({
          ...prev,
          lastNotice: { kind: 'error', text: t('{error}; message not sent.', { error: uploaded.error }) },
        }));
        return false;
      }
      const attachmentIds = uploaded.value;
      const res = await client.sendBossMessage(wsId, node.id, {
        message,
        trigger: 'direct_terminal',
        clicked_path: clickedPath ?? (node.rel_dir || null),
        attachment_ids: attachmentIds,
        cc_parent: true,
      });
      if (res.ok) {
        setState((prev) => ({
          ...prev,
          lastNotice: {
            kind: 'info',
            text: t('Delivered [WHO: BOSS] to {node} (CC: {cc}).', {
              node: node.display_name,
              cc: res.value.cc_notified_nodes.join(', ') || t('none'),
            }),
          },
        }));
      } else {
        setState((prev) => ({ ...prev, lastNotice: { kind: 'error', text: formatApiError(res.error) } }));
      }
      return res.ok;
    },
    [],
  );

  const createSubdir: WorkstationSession['createSubdir'] = useCallback(
    async (payload) => {
      const wsId = activeWorkspaceIdRef.current;
      const client = clientRef.current;
      if (!wsId || !client) return;
      const res = await client.createManagedSubdir(wsId, {
        parent_node_id: payload.parentNodeId,
        name: payload.name,
        mode_config: payload.modeConfig,
        agent: payload.agent,
        mission: payload.mission,
        non_goals: payload.nonGoals,
      });
      if (res.ok) {
        await loadWorkspaceSnapshot(client, wsId, res.value.id);
      } else {
        setState((prev) => ({ ...prev, lastNotice: { kind: 'error', text: formatApiError(res.error) } }));
      }
    },
    [loadWorkspaceSnapshot],
  );

  const designateMode: WorkstationSession['designateMode'] = useCallback(
    async (payload) => {
      const wsId = activeWorkspaceIdRef.current;
      const client = clientRef.current;
      if (!wsId || !client) return;
      const res = await client.designateNodeMode(wsId, {
        rel_dir: payload.relDir,
        display_name: payload.displayName,
        mode_config: payload.modeConfig,
        agent: payload.agent,
        fallback_agents: [],
        mission: payload.mission,
      });
      if (res.ok) {
        await loadWorkspaceSnapshot(client, wsId, res.value.node.id);
      } else {
        setState((prev) => ({ ...prev, lastNotice: { kind: 'error', text: formatApiError(res.error) } }));
      }
    },
    [loadWorkspaceSnapshot],
  );

  const promoteLeaf: WorkstationSession['promoteLeaf'] = useCallback(
    async (payload) => {
      const wsId = activeWorkspaceIdRef.current;
      const client = clientRef.current;
      if (!wsId || !client) return;
      const res = await client.promoteLeafToManager(wsId, payload.nodeId, {
        child_specs: [
          {
            rel_subdir: payload.childSubdir,
            display_name: payload.childDisplayName,
            agent: payload.childAgent,
            mission: payload.childMission,
            allowed_deps: [],
          },
        ],
      });
      if (res.ok) {
        await loadWorkspaceSnapshot(client, wsId, res.value.parent.id);
      } else {
        setState((prev) => ({ ...prev, lastNotice: { kind: 'error', text: formatApiError(res.error) } }));
      }
    },
    [loadWorkspaceSnapshot],
  );

  const switchAgent: WorkstationSession['switchAgent'] = useCallback(async (payload) => {
    const wsId = activeWorkspaceIdRef.current;
    const client = clientRef.current;
    if (!wsId || !client) return;
    const res = await client.switchNodeAgent(wsId, payload.nodeId, {
      target_agent: payload.targetAgent,
      persist_to_node_toml: payload.persistToNodeToml,
      reason: payload.reason,
    });
    if (res.ok) {
      setState((prev) => ({
        ...prev,
        tree: prev.tree
          ? {
              ...prev.tree,
              nodes: prev.tree.nodes.map((node) =>
                node.id === payload.nodeId
                  ? {
                      ...node,
                      agent: res.value.active_agent,
                      active_pty_id: res.value.pty_id,
                      session_id: res.value.session_id,
                    }
                  : node,
              ),
            }
          : null,
      }));
    } else {
      setState((prev) => ({ ...prev, lastNotice: { kind: 'error', text: formatApiError(res.error) } }));
    }
  }, []);

  const handoffNode: WorkstationSession['handoffNode'] = useCallback(async (payload) => {
    const wsId = activeWorkspaceIdRef.current;
    const client = clientRef.current;
    if (!wsId || !client) return;
    const res = await client.handoffNode(wsId, payload.nodeId, {
      summary_lines: payload.summaryLines,
      auto_restart: payload.autoRestart,
      reason: payload.reason,
    });
    if (res.ok) {
      setState((prev) => ({
        ...prev,
        lastNotice: {
          kind: 'info',
          text: t('Wrote {path} ({count} lines).', {
            path: res.value.handoff_path,
            count: res.value.handoff_lines.length,
          }),
        },
      }));
    } else {
      setState((prev) => ({ ...prev, lastNotice: { kind: 'error', text: formatApiError(res.error) } }));
    }
  }, []);

  const toggleWatchVoice = useCallback(async (node: TreeNode) => {
    const wsId = activeWorkspaceIdRef.current;
    const client = clientRef.current;
    if (!wsId || !client) return;
    const res = await client.setWatchVoice(wsId, node.id, !node.watch_voice);
    if (res.ok) {
      setState((prev) => ({
        ...prev,
        tree: prev.tree
          ? {
              ...prev.tree,
              nodes: prev.tree.nodes.map((n) =>
                n.id === node.id ? { ...n, watch_voice: res.value.watch_voice } : n,
              ),
            }
          : null,
      }));
    }
  }, []);

  const requestDelete: WorkstationSession['requestDelete'] = useCallback(async (payload) => {
    const wsId = activeWorkspaceIdRef.current;
    const client = clientRef.current;
    if (!wsId || !client) return;
    const res = await client.requestDeleteDirectory(wsId, payload.nodeId, {
      target_rel_path: payload.targetRelPath,
      reason: payload.reason,
      allow_immediate_empty: false,
    });
    if (res.ok) {
      const createdApproval = res.value.approval;
      if (createdApproval) {
        setState((prev) => ({
          ...prev,
          deleteApprovals: [createdApproval, ...prev.deleteApprovals],
          lastNotice: { kind: 'info', text: t('Directory deletion requires BOSS approval in War Room.') },
        }));
      }
    } else {
      setState((prev) => ({ ...prev, lastNotice: { kind: 'error', text: formatApiError(res.error) } }));
    }
  }, []);

  const approveDelete = useCallback(async (approval: DirectoryDeleteApproval, note: string) => {
    const wsId = activeWorkspaceIdRef.current;
    const client = clientRef.current;
    if (!wsId || !client) return;
    const res = await client.approveDirectoryDelete(wsId, approval.id, note);
    if (res.ok) {
      setState((prev) => ({
        ...prev,
        deleteApprovals: prev.deleteApprovals.map((a) => (a.id === approval.id ? res.value : a)),
      }));
    }
  }, []);

  const rejectDelete = useCallback(async (approval: DirectoryDeleteApproval, reason: string) => {
    const wsId = activeWorkspaceIdRef.current;
    const client = clientRef.current;
    if (!wsId || !client) return;
    const res = await client.rejectDirectoryDelete(wsId, approval.id, reason);
    if (res.ok) {
      setState((prev) => ({
        ...prev,
        deleteApprovals: prev.deleteApprovals.map((a) => (a.id === approval.id ? res.value : a)),
      }));
    }
  }, []);

  const approveWaiver = useCallback(async (waiver: Waiver, note: string) => {
    const wsId = activeWorkspaceIdRef.current;
    const client = clientRef.current;
    if (!wsId || !client) return;
    const res = await client.approveWaiver(wsId, waiver.id, {
      expires_at: waiver.expires_at,
      note,
    });
    if (res.ok) {
      setState((prev) => ({
        ...prev,
        waivers: prev.waivers.map((w) => (w.id === waiver.id ? res.value : w)),
      }));
    }
  }, []);

  const rejectWaiver = useCallback(async (waiver: Waiver, reason: string) => {
    const wsId = activeWorkspaceIdRef.current;
    const client = clientRef.current;
    if (!wsId || !client) return;
    const res = await client.rejectWaiver(wsId, waiver.id, { reason });
    if (res.ok) {
      setState((prev) => ({
        ...prev,
        waivers: prev.waivers.map((w) => (w.id === waiver.id ? res.value : w)),
      }));
    }
  }, []);

  const runBuildTest = useCallback(async (nodeId: NodeId) => {
    const wsId = activeWorkspaceIdRef.current;
    const client = clientRef.current;
    if (!wsId || !client) return;
    const res = await client.submitBuildTest(wsId, {
      kind: 'build_and_test',
      requested_by_node: nodeId,
      command_override: null,
    });
    if (res.ok) {
      setState((prev) => ({
        ...prev,
        lastNotice: {
          kind: 'info',
          text: res.value.coalesced
            ? t('Coalesced onto active build run {run}.', { run: res.value.run_id })
            : t('Submitted build run {run} (queue #{position}).', {
                run: res.value.run_id,
                position: res.value.queue_position,
              }),
        },
      }));
    }
  }, []);

  const confirmTerminalReady = useCallback(async (nodeId: NodeId) => {
    const wsId = activeWorkspaceIdRef.current;
    const client = clientRef.current;
    if (!wsId || !client) return;
    const res = await client.confirmTerminalReady(wsId, nodeId);
    if (!res.ok) {
      setState((prev) => ({
        ...prev,
        lastNotice: { kind: 'error', text: formatApiError(res.error) },
      }));
      return;
    }
    setState((prev) => ({
      ...prev,
      tree: prev.tree
        ? {
            ...prev.tree,
            nodes: prev.tree.nodes.map((node) =>
              node.id === nodeId
                ? {
                    ...node,
                    awaiting_boss_key: res.value.awaiting_boss_key,
                    queued_terminal_messages: res.value.queued_terminal_messages,
                  }
                : node,
            ),
          }
        : null,
      lastNotice: {
        kind: 'info',
        text: t('Terminal confirmed ready for {node}; queued brief/messages will deliver now.', {
          node: nodeId,
        }),
      },
    }));
  }, []);

  const mergeNodeWorktree = useCallback(
    async (nodeId: NodeId) => {
      const wsId = activeWorkspaceIdRef.current;
      const client = clientRef.current;
      if (!wsId || !client) return;
      const res = await client.mergeNodeWorktree(wsId, nodeId);
      if (!res.ok) {
        setState((prev) => ({
          ...prev,
          lastNotice: { kind: 'error', text: formatApiError(res.error) },
        }));
        return;
      }
      const outcome = res.value;
      const isProblem =
        outcome.status === 'main_dirty_blocked' || outcome.status === 'conflict';
      const detail =
        outcome.status === 'main_dirty_blocked' && outcome.blocking_paths.length > 0
          ? `${outcome.message} (${outcome.blocking_paths.join(', ')})`
          : outcome.status === 'conflict' && outcome.conflict_paths.length > 0
            ? `${outcome.message} (${outcome.conflict_paths.join(', ')})`
            : outcome.message;
      setState((prev) => ({
        ...prev,
        lastNotice: { kind: isProblem ? 'error' : 'info', text: detail },
      }));
      await refreshNodeTelemetry(client, wsId, nodeId);
    },
    [refreshNodeTelemetry],
  );

  const sendPttTranscript = useCallback(
    async (transcript: string) => {
      const wsId = activeWorkspaceIdRef.current;
      const client = clientRef.current;
      if (!wsId || !client) return;
      const res = await client.sendPttTranscript(wsId, {
        transcript,
        focused_node_id: state.selectedNodeId,
        last_announced_node_id: state.activeUtterance?.nodeId ?? null,
        confirm_immediately: true,
      });
      if (res.ok) {
        setState((prev) => ({
          ...prev,
          lastNotice: { kind: 'info', text: res.value.envelope_preview },
        }));
      } else {
        setState((prev) => ({ ...prev, lastNotice: { kind: 'error', text: formatApiError(res.error) } }));
      }
    },
    [state.activeUtterance?.nodeId, state.selectedNodeId],
  );

  return {
    state,
    client: clientRef.current,
    previewTranscripts: null,
    retryConnection: () => setConnectNonce((n) => n + 1),
    selectWorkspace,
    selectNode,
    toggleSplitTerminal,
    setParticipationMode,
    setBossFamiliarity,
    setVoicePolicy,
    toggleEmergencyBrake,
    applyDiskGovernance,
    wakeNode,
    confirmTerminalReady,
    mergeNodeWorktree,
    ruleConflictAndNotifyBoth,
    approveWaiverFromConflict,
    trackInWatchlist,
    sendBossMessage,
    createSubdir,
    designateMode,
    promoteLeaf,
    switchAgent,
    handoffNode,
    toggleWatchVoice,
    requestDelete,
    approveDelete,
    rejectDelete,
    approveWaiver,
    rejectWaiver,
    runBuildTest,
    sendPttTranscript,
    reportError: (text) => setState((prev) => ({ ...prev, lastNotice: { kind: 'error', text } })),
    clearNotice: () => setState((prev) => ({ ...prev, lastNotice: null })),
  };
}

async function uploadDraftScreenshots(
  client: DaemonClient,
  workspaceId: WorkspaceId,
  nodeId: NodeId,
  drafts: readonly PastedScreenshotDraft[],
): Promise<Result<readonly AttachmentId[], string>> {
  const ids: AttachmentId[] = [];
  for (const draft of drafts) {
    if (draft.uploadedAttachmentId) {
      ids.push(draft.uploadedAttachmentId);
      continue;
    }
    const res = await client.uploadScreenshot(workspaceId, nodeId, {
      mime_type: draft.mimeType,
      data_base64: draft.base64Body,
      filename_hint: draft.filename,
    });
    if (!res.ok) {
      return err(
        t('Screenshot {filename} failed to upload ({error})', {
          filename: draft.filename,
          error: formatApiError(res.error),
        }),
      );
    }
    ids.push(res.value.attachment_id);
  }
  return ok(ids);
}
