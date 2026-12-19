import type { IsoTimestamp, NodeId, PtyId, ThoughtId } from './identifiers';
import type { AntiDemoFinding } from './telemetry';
import type { WorkspaceSummary } from './workspace';

export type AgentKind = 'agy' | 'codex' | 'claude' | 'generic' | (string & {});

export type GitMode = 'inherit' | 'single_worktree' | 'per_node_worktree';

export type EffectiveGitMode = 'single_worktree' | 'per_node_worktree';

export type BoundaryLevel = 'strict' | 'guarded' | 'audited';

export type PulseColor = 'green' | 'yellow' | 'red';

export type NodeRuntimeState =
  | 'Dormant'
  | 'Working'
  | 'NeedsApproval'
  | 'PausedForBoss'
  | 'Crashed';

export type NodeGateState =
  | { readonly kind: 'open' }
  | { readonly kind: 'soft_paused'; readonly thought_id: ThoughtId; readonly reason: string }
  | { readonly kind: 'emergency_brake'; readonly reason: string | null };

export type DirectoryModeConfig =
  | {
      readonly mode: 'unit';
      readonly allowed_deps: readonly NodeId[];
      readonly public_api_globs: readonly string[];
    }
  | {
      readonly mode: 'contract';
      readonly allowed_readers: readonly NodeId[];
      readonly approver: 'parent' | 'boss';
      readonly public_api_globs: readonly string[];
    }
  | { readonly mode: 'frozen' }
  | { readonly mode: 'sandbox'; readonly expires_at: IsoTimestamp | null };

export type DirectoryModeName = DirectoryModeConfig['mode'];

/** How a node is shown: an ordinary unit is a manager while it has child units, a leaf otherwise. */
export type NodeStanding = 'manager' | 'leaf' | Exclude<DirectoryModeName, 'unit'>;

export function nodeStanding(node: {
  readonly mode_config: DirectoryModeConfig;
  readonly children: readonly unknown[];
}): NodeStanding {
  if (node.mode_config.mode !== 'unit') return node.mode_config.mode;
  return node.children.length > 0 ? 'manager' : 'leaf';
}

export interface TreeNode {
  readonly id: NodeId;
  readonly parent_id: NodeId | null;
  readonly rel_dir: string;
  readonly display_name: string;
  readonly mode_config: DirectoryModeConfig;
  readonly agent: AgentKind | null;
  readonly fallback_agents: readonly AgentKind[];
  readonly git_mode: GitMode;
  readonly effective_git_mode: EffectiveGitMode;
  readonly boundary_level: BoundaryLevel;
  readonly watch_voice: boolean;
  readonly runtime_state: NodeRuntimeState;
  readonly gate_state: NodeGateState;
  readonly own_pulse: PulseColor;
  readonly effective_pulse: PulseColor;
  readonly bubbled_red_count: number;
  readonly bubbled_yellow_count: number;
  readonly unread_thoughts: number;
  readonly active_pty_id: PtyId | null;
  readonly awaiting_boss_key: boolean;
  readonly queued_terminal_messages: number;
  readonly session_id: string | null;
  readonly last_seen_commit: string | null;
  readonly has_handoff: boolean;
  readonly children: readonly NodeId[];
}

export interface UnmanagedDir {
  readonly rel_dir: string;
  readonly owner_node_id: NodeId;
}

export interface DependencyEdge {
  readonly from_node: NodeId;
  readonly to_node: NodeId;
  readonly declared: boolean;
  readonly illegal: boolean;
  readonly reason: string | null;
  readonly active_order_count: number;
}

export interface TreeSnapshot {
  readonly workspace: WorkspaceSummary;
  readonly root_node_id: NodeId;
  readonly nodes: readonly TreeNode[];
  readonly unmanaged_dirs: readonly UnmanagedDir[];
  readonly dependency_edges: readonly DependencyEdge[];
  readonly topology_error: string | null;
  readonly disk_config_pending: string | null;
}

export interface CharterChainEntry {
  readonly node_id: NodeId;
  readonly charter_md: string;
}

export interface NodeCharterBundle {
  readonly node_id: NodeId;
  readonly standards_md: string;
  readonly charter_chain: readonly CharterChainEntry[];
  readonly decisions_md: string;
  readonly handoff_md: string | null;
}

export interface NodeDiffGateSnapshot {
  readonly node_id: NodeId;
  readonly changed_files: readonly string[];
  readonly scope_gate_passed: boolean;
  readonly violations: readonly string[];
  readonly sandbox_violations: readonly string[];
  readonly worktree_branch: string | null;
  readonly worktree_ahead_commits: number;
  readonly anti_demo_findings: readonly AntiDemoFinding[];
}
