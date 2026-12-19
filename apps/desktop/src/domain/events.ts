import type { Thought, TimelineEntry, WorkOrder } from './governance';
import type { BuildRunId, IsoTimestamp, NodeId, PtyId, WorkspaceId } from './identifiers';
import type { AttributedDiagnostic, BuildRunStatus } from './telemetry';
import type {
  AgentKind,
  DependencyEdge,
  NodeGateState,
  NodeRuntimeState,
  PulseColor,
  TreeNode,
  UnmanagedDir,
} from './topology';

export interface AffectedAncestorPulse {
  readonly node_id: NodeId;
  readonly effective_pulse: PulseColor;
  readonly bubbled_red_count: number;
  readonly bubbled_yellow_count: number;
}

export type ServerEvent =
  | {
      readonly type: 'TreeUpdated';
      readonly root_node_id: NodeId;
      readonly nodes: readonly TreeNode[];
      readonly unmanaged_dirs: readonly UnmanagedDir[];
      readonly dependency_edges: readonly DependencyEdge[];
      readonly topology_error: string | null;
      readonly disk_config_pending: string | null;
    }
  | {
      readonly type: 'PulseChanged';
      readonly node_id: NodeId;
      readonly own_pulse: PulseColor;
      readonly effective_pulse: PulseColor;
      readonly affected_ancestors: readonly AffectedAncestorPulse[];
    }
  | {
      readonly type: 'ThoughtAdded';
      readonly thought: Thought;
    }
  | {
      readonly type: 'ThoughtUpdated';
      readonly thought: Thought;
    }
  | {
      readonly type: 'NodeRuntimeChanged';
      readonly node_id: NodeId;
      readonly branch: string;
      readonly runtime_state: NodeRuntimeState;
      readonly gate_state: NodeGateState;
      readonly agent: AgentKind | null;
      readonly active_pty_id: PtyId | null;
      readonly awaiting_boss_key: boolean;
      readonly queued_terminal_messages: number;
      readonly session_id: string | null;
      readonly failover_recommended: boolean;
      readonly error_reason: string | null;
    }
  | {
      readonly type: 'ApprovalRequested';
      readonly kind: 'directory_delete' | 'waiver';
      readonly approval_id: string;
      readonly node_id: NodeId;
      readonly summary: string;
      readonly pending_boss_decisions: number;
    }
  | {
      readonly type: 'BuildOutput';
      readonly run_id: BuildRunId;
      readonly status: BuildRunStatus;
      readonly chunk: string | null;
      readonly diagnostics: readonly AttributedDiagnostic[];
    }
  | {
      readonly type: 'VoiceAnnounce';
      readonly utterance_id: string;
      readonly node_id: NodeId;
      readonly node_display_name: string;
      readonly priority: 'red' | 'approval' | 'watched_yellow';
      readonly spoken_text: string;
      readonly provider: 'winrt' | 'http';
      readonly state: 'queued' | 'speaking' | 'completed' | 'skipped';
    }
  | {
      readonly type: 'EmergencyBrakeChanged';
      readonly active: boolean;
      readonly reason: string | null;
      readonly scope: 'workspace' | 'global';
    }
  | {
      readonly type: 'BranchSwitched';
      readonly previous_branch: string;
      readonly current_branch: string;
      readonly suspended_nodes: readonly NodeId[];
    }
  | {
      readonly type: 'WorkOrderChanged';
      readonly order: WorkOrder;
    }
  | {
      readonly type: 'TimelineAppended';
      readonly entry: TimelineEntry;
    };

export interface ServerEventEnvelope {
  readonly seq: number;
  readonly timestamp: IsoTimestamp;
  readonly workspace_id: WorkspaceId;
  readonly event: ServerEvent;
}

export type PtyServerControlFrame =
  | { readonly type: 'ReplayBegin'; readonly bytes: number; readonly truncated: boolean }
  | { readonly type: 'ReplayEnd'; readonly cols: number; readonly rows: number; readonly live: boolean }
  | { readonly type: 'PtyExited'; readonly exit_code: number | null; readonly reason: string }
  | { readonly type: 'PtyError'; readonly code: string; readonly message: string }
  | { readonly type: 'Pong'; readonly ts: number };

export type PtyClientControlFrame =
  | { readonly type: 'Resize'; readonly cols: number; readonly rows: number }
  | { readonly type: 'RequestReplay' }
  | { readonly type: 'Ping'; readonly ts: number };
