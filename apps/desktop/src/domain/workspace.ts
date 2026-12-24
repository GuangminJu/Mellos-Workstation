import type { WorkspaceId } from './identifiers';

export interface WorkspaceSummary {
  readonly id: WorkspaceId;
  readonly name: string;
  readonly repo_root: string;
  readonly emergency_brake_active: boolean;
  readonly emergency_brake_reason: string | null;
}
