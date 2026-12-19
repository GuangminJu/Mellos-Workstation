import type { DaemonClient, NewUnitRequest } from '../api/daemonClient';
import type { NodeId, WorkspaceId } from '../domain/identifiers';
import type { UnitNode } from '../domain/tree';
import type { PastedScreenshotDraft } from '../rules/screenshotClipboard';
import type { WorkstationState } from '../state/workstationState';

export interface WorkstationSession {
  readonly state: WorkstationState;
  readonly client: DaemonClient | null;
  /** What each unit's terminal shows when there is no daemon to stream it from. */
  readonly previewTranscripts: ReadonlyMap<NodeId, readonly string[]> | null;
  readonly retryConnection: () => void;
  readonly selectWorkspace: (workspaceId: WorkspaceId) => void;
  readonly selectNode: (nodeId: NodeId) => void;
  readonly toggleEmergencyBrake: () => void;
  readonly wakeNode: (nodeId: NodeId) => void;
  readonly confirmTerminalReady: (nodeId: NodeId) => void;
  /** Resolves to whether the daemon took the message. */
  readonly sendBossMessage: (
    node: UnitNode,
    message: string,
    screenshots: readonly PastedScreenshotDraft[],
    clickedPath: string | null,
  ) => Promise<boolean>;
  /** Resolves to whether the unit was created. */
  readonly createUnit: (request: NewUnitRequest) => Promise<boolean>;
  /** Takes effect the next time the unit's agent starts. */
  readonly setUnitAgent: (node: UnitNode, agent: string) => void;
  readonly reportError: (text: string) => void;
  readonly clearNotice: () => void;
}
