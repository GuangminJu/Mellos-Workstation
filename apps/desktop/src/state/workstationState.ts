import type { ServerEventEnvelope } from '../domain/events';
import type {
  DirectoryDeleteApproval,
  Thought,
  TimelineEntry,
  Waiver,
  WorkOrder,
  WorkOrderGroupSummary,
} from '../domain/governance';
import { parseNodeId, type NodeId, type WorkspaceId } from '../domain/identifiers';
import type { BuildRunResult, MetricsBundle } from '../domain/telemetry';
import type {
  NodeCharterBundle,
  NodeDiffGateSnapshot,
  TreeSnapshot,
} from '../domain/topology';
import type { WorkspaceSummary } from '../domain/workspace';
import type { EventsSocketStatus } from '../api/eventsSocket';

export interface ActiveVoiceUtterance {
  readonly utteranceId: string;
  readonly nodeId: NodeId;
  readonly nodeDisplayName: string;
  readonly priority: 'red' | 'approval' | 'watched_yellow';
  readonly spokenText: string;
  readonly state: 'queued' | 'speaking' | 'completed' | 'skipped';
}

export interface WorkstationState {
  readonly connectionPhase: 'connecting' | 'connected' | 'offline' | 'preview';
  readonly connectionDetail: string | null;
  readonly wsStatus: EventsSocketStatus;
  readonly workspaces: readonly WorkspaceSummary[];
  readonly activeWorkspaceId: WorkspaceId | null;
  readonly tree: TreeSnapshot | null;
  readonly selectedNodeId: NodeId | null;
  readonly splitSecondaryNodeId: NodeId | null;
  readonly thoughts: readonly Thought[];
  readonly orders: readonly WorkOrder[];
  readonly orderGroups: readonly WorkOrderGroupSummary[];
  readonly waivers: readonly Waiver[];
  readonly deleteApprovals: readonly DirectoryDeleteApproval[];
  readonly timeline: readonly TimelineEntry[];
  readonly metrics: MetricsBundle | null;
  readonly charterByNode: ReadonlyMap<NodeId, NodeCharterBundle>;
  readonly diffGateByNode: ReadonlyMap<NodeId, NodeDiffGateSnapshot>;
  readonly latestBuildRun: BuildRunResult | null;
  readonly buildLogTail: string;
  readonly activeUtterance: ActiveVoiceUtterance | null;
  readonly pttActive: boolean;
  readonly pttShortcut: string | null;
  readonly lastNotice: { readonly kind: 'info' | 'error'; readonly text: string } | null;
}

export function createInitialWorkstationState(isPreview: boolean): WorkstationState {
  return {
    connectionPhase: isPreview ? 'preview' : 'connecting',
    connectionDetail: isPreview ? 'Isolated Visual Preview Harness (?preview=1)' : null,
    wsStatus: isPreview ? 'disconnected' : 'connecting',
    workspaces: [],
    activeWorkspaceId: null,
    tree: null,
    selectedNodeId: null,
    splitSecondaryNodeId: null,
    thoughts: [],
    orders: [],
    orderGroups: [],
    waivers: [],
    deleteApprovals: [],
    timeline: [],
    metrics: null,
    charterByNode: new Map(),
    diffGateByNode: new Map(),
    latestBuildRun: null,
    buildLogTail: '',
    activeUtterance: null,
    pttActive: false,
    pttShortcut: null,
    lastNotice: null,
  };
}

export function enterWorkspace(state: WorkstationState, workspaceId: WorkspaceId): WorkstationState {
  return {
    ...state,
    activeWorkspaceId: workspaceId,
    tree: null,
    selectedNodeId: null,
    splitSecondaryNodeId: null,
    thoughts: [],
    orders: [],
    orderGroups: [],
    waivers: [],
    deleteApprovals: [],
    timeline: [],
    metrics: null,
    charterByNode: new Map(),
    diffGateByNode: new Map(),
    latestBuildRun: null,
    buildLogTail: '',
    activeUtterance: null,
  };
}

function upsertById<T extends { readonly id: string }>(
  list: readonly T[],
  item: T,
  prepend = true,
): readonly T[] {
  const idx = list.findIndex((existing) => existing.id === item.id);
  if (idx === -1) {
    return prepend ? [item, ...list] : [...list, item];
  }
  const copy = list.slice();
  copy[idx] = item;
  return copy;
}

export function projectServerEvent(
  state: WorkstationState,
  envelope: ServerEventEnvelope,
): WorkstationState {
  if (state.activeWorkspaceId && envelope.workspace_id !== state.activeWorkspaceId) {
    if (envelope.event.type === 'EmergencyBrakeChanged' && envelope.event.scope === 'global') {
      return applyEmergencyBrake(state, envelope.event.active, envelope.event.reason);
    }
    return state;
  }

  const event = envelope.event;
  switch (event.type) {
    case 'TreeUpdated': {
      if (!state.tree) return state;
      return {
        ...state,
        tree: {
          ...state.tree,
          root_node_id: event.root_node_id,
          nodes: event.nodes,
          unmanaged_dirs: event.unmanaged_dirs,
          dependency_edges: event.dependency_edges,
          topology_error: event.topology_error,
          disk_config_pending: event.disk_config_pending,
        },
      };
    }

    case 'PulseChanged': {
      if (!state.tree) return state;
      const ancestorMap = new Map(event.affected_ancestors.map((a) => [a.node_id, a]));
      const updatedNodes = state.tree.nodes.map((node) => {
        if (node.id === event.node_id) {
          return {
            ...node,
            own_pulse: event.own_pulse,
            effective_pulse: event.effective_pulse,
          };
        }
        const ancestor = ancestorMap.get(node.id);
        if (ancestor) {
          return {
            ...node,
            effective_pulse: ancestor.effective_pulse,
            bubbled_red_count: ancestor.bubbled_red_count,
            bubbled_yellow_count: ancestor.bubbled_yellow_count,
          };
        }
        return node;
      });
      return {
        ...state,
        tree: { ...state.tree, nodes: updatedNodes },
      };
    }

    case 'ThoughtAdded': {
      return {
        ...state,
        thoughts: upsertById(state.thoughts, event.thought, true),
      };
    }

    case 'ThoughtUpdated': {
      return {
        ...state,
        thoughts: upsertById(state.thoughts, event.thought, true),
      };
    }

    case 'NodeRuntimeChanged': {
      if (!state.tree) return state;
      const updatedNodes = state.tree.nodes.map((node) => {
        if (node.id !== event.node_id) return node;
        return {
          ...node,
          runtime_state: event.runtime_state,
          gate_state: event.gate_state,
          agent: event.agent,
          active_pty_id: event.active_pty_id,
          awaiting_boss_key: event.awaiting_boss_key,
          queued_terminal_messages: event.queued_terminal_messages,
          session_id: event.session_id,
        };
      });
      const notice =
        event.failover_recommended && event.error_reason
          ? {
              kind: 'error' as const,
              text: `${event.node_id}: ${event.error_reason} — failover hot-swap recommended`,
            }
          : state.lastNotice;
      return {
        ...state,
        tree: { ...state.tree, nodes: updatedNodes },
        lastNotice: notice,
      };
    }

    case 'ApprovalRequested': {
      const updatedWorkspaces = state.workspaces.map((ws) =>
        ws.id === envelope.workspace_id
          ? { ...ws, pending_boss_decisions: event.pending_boss_decisions }
          : ws,
      );
      const updatedTree = state.tree
        ? {
            ...state.tree,
            workspace: {
              ...state.tree.workspace,
              pending_boss_decisions: event.pending_boss_decisions,
            },
          }
        : null;
      return {
        ...state,
        workspaces: updatedWorkspaces,
        tree: updatedTree,
        lastNotice: {
          kind: 'info',
          text: `BOSS approval requested (${event.kind}): ${event.summary}`,
        },
      };
    }

    case 'BuildOutput': {
      const previous = state.latestBuildRun;
      const mergedDiagnostics =
        previous && previous.run_id === event.run_id
          ? event.diagnostics.length > 0
            ? event.diagnostics
            : previous.diagnostics
          : event.diagnostics;
      const selfErrorCount = mergedDiagnostics.filter(
        (diag) => diag.attribution === 'self_error',
      ).length;
      const crossNodeErrorCount = mergedDiagnostics.filter(
        (diag) =>
          diag.attribution === 'cross_node_breakage' || diag.attribution === 'contract_breakage',
      ).length;
      const fallbackRoot = parseNodeId('root');
      const requestedByNode =
        state.selectedNodeId ??
        state.tree?.root_node_id ??
        (fallbackRoot.ok ? fallbackRoot.value : null);

      const nextRun: BuildRunResult | null =
        previous && previous.run_id === event.run_id
          ? {
              ...previous,
              status: event.status,
              exit_code:
                event.status === 'passed'
                  ? 0
                  : event.status === 'failed'
                    ? (previous.exit_code ?? 1)
                    : previous.exit_code,
              diagnostics: mergedDiagnostics,
              self_error_count: selfErrorCount,
              cross_node_error_count: crossNodeErrorCount,
              finished_at:
                event.status === 'passed' || event.status === 'failed' || event.status === 'cancelled'
                  ? envelope.timestamp
                  : previous.finished_at,
            }
          : requestedByNode
            ? {
                run_id: event.run_id,
                kind: 'build_and_test',
                requested_by_node: requestedByNode,
                status: event.status,
                exit_code: event.status === 'passed' ? 0 : event.status === 'failed' ? 1 : null,
                duration_ms: null,
                diagnostics: mergedDiagnostics,
                self_error_count: selfErrorCount,
                cross_node_error_count: crossNodeErrorCount,
                started_at: envelope.timestamp,
                finished_at:
                  event.status === 'passed' ||
                  event.status === 'failed' ||
                  event.status === 'cancelled'
                    ? envelope.timestamp
                    : null,
              }
            : null;
      const nextLog = event.chunk
        ? `${state.buildLogTail}${event.chunk}`.slice(-12_000)
        : state.buildLogTail;
      return {
        ...state,
        latestBuildRun: nextRun,
        buildLogTail: nextLog,
      };
    }

    case 'VoiceAnnounce': {
      const nextUtterance: ActiveVoiceUtterance | null =
        event.state === 'completed' || event.state === 'skipped'
          ? null
          : {
              utteranceId: event.utterance_id,
              nodeId: event.node_id,
              nodeDisplayName: event.node_display_name,
              priority: event.priority,
              spokenText: event.spoken_text,
              state: event.state,
            };
      return {
        ...state,
        activeUtterance: nextUtterance,
      };
    }

    case 'EmergencyBrakeChanged': {
      return applyEmergencyBrake(state, event.active, event.reason);
    }

    case 'BranchSwitched': {
      const suspendedSet = new Set(event.suspended_nodes);
      const updatedWorkspaces = state.workspaces.map((ws) =>
        ws.id === envelope.workspace_id ? { ...ws, branch: event.current_branch } : ws,
      );
      const updatedTree = state.tree
        ? {
            ...state.tree,
            workspace: { ...state.tree.workspace, branch: event.current_branch },
            nodes: state.tree.nodes.map((node) =>
              suspendedSet.has(node.id)
                ? { ...node, runtime_state: 'Dormant' as const, active_pty_id: null }
                : node,
            ),
          }
        : null;
      return {
        ...state,
        workspaces: updatedWorkspaces,
        tree: updatedTree,
        lastNotice: {
          kind: 'info',
          text: `Git branch switched: ${event.previous_branch} -> ${event.current_branch}`,
        },
      };
    }

    case 'WorkOrderChanged': {
      return {
        ...state,
        orders: upsertById(state.orders, event.order, true),
      };
    }

    case 'TimelineAppended': {
      return {
        ...state,
        timeline: upsertById(state.timeline, event.entry, true),
      };
    }
  }
}

function applyEmergencyBrake(
  state: WorkstationState,
  active: boolean,
  reason: string | null,
): WorkstationState {
  const updatedWorkspaces = state.workspaces.map((ws) => ({
    ...ws,
    emergency_brake_active: active,
    emergency_brake_reason: reason,
  }));
  const updatedTree = state.tree
    ? {
        ...state.tree,
        workspace: {
          ...state.tree.workspace,
          emergency_brake_active: active,
          emergency_brake_reason: reason,
        },
      }
    : null;
  return {
    ...state,
    workspaces: updatedWorkspaces,
    tree: updatedTree,
  };
}
