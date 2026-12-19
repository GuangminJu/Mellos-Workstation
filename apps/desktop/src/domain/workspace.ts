import type { WorkspaceId } from './identifiers';

export interface WorkspaceSummary {
  readonly id: WorkspaceId;
  readonly name: string;
  readonly repo_root: string;
  /** How much of the project's code the BOSS says they know, 0 to 100; null when not said. */
  readonly boss_familiarity: number | null;
  readonly emergency_brake_active: boolean;
  readonly emergency_brake_reason: string | null;
  readonly max_active_agents: number;
  readonly active_agent_count: number;
}
