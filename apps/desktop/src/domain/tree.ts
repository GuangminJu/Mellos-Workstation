import type { IsoTimestamp, NodeId, PtyId } from './identifiers';
import type { WorkspaceSummary } from './workspace';

export const RUNTIME_STATES = ['Dormant', 'Working', 'Waiting', 'Blocked', 'Failed', 'Crashed'] as const;

export type RuntimeState = (typeof RUNTIME_STATES)[number];

/** The agent kinds the daemon has adapters for. */
export const AGENT_KINDS = ['claude', 'codex', 'agy', 'generic'] as const;

export interface UnitNode {
  readonly id: NodeId;
  readonly parent_id: NodeId | null;
  readonly children: readonly NodeId[];
  /** Relative to the repository root; empty for the root unit. */
  readonly rel_dir: string;
  readonly display_name: string;
  /** Whether a Codex conversation of this unit shows in the user's own Codex app. */
  readonly listed_in_codex_app: boolean;
  readonly agent: string | null;
  readonly model: string | null;
  readonly runtime_state: RuntimeState;
  /** What the unit's agent last said it is doing. */
  readonly status_summary: string | null;
  readonly status_at: IsoTimestamp | null;
  readonly active_pty_id: PtyId | null;
  /** A fresh agent may sit at a trust or start-up screen that only a key press in its terminal passes. */
  readonly awaiting_boss_key: boolean;
  readonly queued_terminal_messages: number;
  readonly session_id: string | null;
}

/** The fields of a unit that change while it runs; an absent field is unchanged. */
export type UnitRuntimePatch = Partial<
  Pick<
    UnitNode,
    | 'agent'
    | 'model'
    | 'runtime_state'
    | 'status_summary'
    | 'status_at'
    | 'active_pty_id'
    | 'awaiting_boss_key'
    | 'queued_terminal_messages'
    | 'session_id'
  >
>;

export interface UnmanagedDir {
  readonly rel_dir: string;
  readonly owner_node_id: NodeId;
}

export interface UnitTree {
  readonly nodes: readonly UnitNode[];
  readonly unmanaged_dirs: readonly UnmanagedDir[];
  readonly topology_error: string | null;
}

export interface TreeSnapshot extends UnitTree {
  readonly workspace: WorkspaceSummary;
}

export function findUnit(tree: UnitTree, nodeId: NodeId | null): UnitNode | null {
  return tree.nodes.find((node) => node.id === nodeId) ?? null;
}

export function rootUnit(tree: UnitTree): UnitNode | null {
  return tree.nodes.find((node) => node.parent_id === null) ?? null;
}

/** Whether the unit currently has a live agent process or active turn that switching would cut off. */
export function isUnitRunning(node: UnitNode): boolean {
  return (
    node.active_pty_id !== null ||
    (node.runtime_state !== 'Dormant' && node.runtime_state !== 'Crashed')
  );
}

export interface UnitCharter {
  readonly node_id: NodeId;
  readonly charter_md: string | null;
  /** What is asked of the unit itself; no other unit is shown it. */
  readonly instructions_md: string | null;
}
