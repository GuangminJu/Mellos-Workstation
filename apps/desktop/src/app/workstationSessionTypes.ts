import type { DaemonClient } from '../api/daemonClient';
import type { DirectoryDeleteApproval, Thought, Waiver } from '../domain/governance';
import type { NodeId, WorkspaceId } from '../domain/identifiers';
import type { AgentKind, DirectoryModeConfig, TreeNode } from '../domain/topology';
import type { ParticipationMode, VoiceAnnouncePolicy } from '../domain/workspace';
import type { PastedScreenshotDraft } from '../rules/screenshotClipboard';
import type { WorkstationState } from '../state/workstationState';

export interface WorkstationSession {
  readonly state: WorkstationState;
  readonly client: DaemonClient | null;
  readonly previewTranscripts: ReadonlyMap<NodeId, readonly string[]> | null;
  readonly retryConnection: () => void;
  readonly selectWorkspace: (workspaceId: WorkspaceId) => Promise<void>;
  readonly selectNode: (nodeId: NodeId) => void;
  readonly toggleSplitTerminal: () => void;
  readonly setParticipationMode: (mode: ParticipationMode) => Promise<void>;
  readonly setBossFamiliarity: (percent: number | null) => Promise<void>;
  readonly setVoicePolicy: (policy: VoiceAnnouncePolicy) => Promise<void>;
  readonly toggleEmergencyBrake: () => Promise<void>;
  readonly applyDiskGovernance: () => Promise<void>;
  readonly wakeNode: (nodeId: NodeId) => Promise<void>;
  readonly confirmTerminalReady: (nodeId: NodeId) => Promise<void>;
  readonly mergeNodeWorktree: (nodeId: NodeId) => Promise<void>;
  readonly ruleConflictAndNotifyBoth: (
    thought: Thought,
    rulingText: string,
    screenshots: readonly PastedScreenshotDraft[],
  ) => Promise<boolean>;
  readonly approveWaiverFromConflict: (
    thought: Thought,
    rulingText: string,
    screenshots: readonly PastedScreenshotDraft[],
  ) => Promise<boolean>;
  readonly trackInWatchlist: (thought: Thought, note: string) => Promise<void>;
  readonly sendBossMessage: (
    node: TreeNode,
    message: string,
    screenshots: readonly PastedScreenshotDraft[],
    clickedPath?: string | null,
  ) => Promise<boolean>;
  readonly createSubdir: (payload: {
    readonly parentNodeId: NodeId;
    readonly name: string;
    readonly modeConfig: DirectoryModeConfig;
    readonly agent: AgentKind | null;
    readonly mission: string | null;
    readonly nonGoals: string | null;
  }) => Promise<void>;
  readonly designateMode: (payload: {
    readonly relDir: string;
    readonly displayName: string;
    readonly modeConfig: DirectoryModeConfig;
    readonly agent: AgentKind | null;
    readonly mission: string | null;
  }) => Promise<void>;
  readonly promoteLeaf: (payload: {
    readonly nodeId: NodeId;
    readonly childSubdir: string;
    readonly childDisplayName: string;
    readonly childAgent: AgentKind;
    readonly childMission: string;
  }) => Promise<void>;
  readonly switchAgent: (payload: {
    readonly nodeId: NodeId;
    readonly targetAgent: AgentKind;
    readonly persistToNodeToml: boolean;
    readonly reason: string;
  }) => Promise<void>;
  readonly handoffNode: (payload: {
    readonly nodeId: NodeId;
    readonly summaryLines: readonly string[] | null;
    readonly autoRestart: boolean;
    readonly reason: string;
  }) => Promise<void>;
  readonly toggleWatchVoice: (node: TreeNode) => Promise<void>;
  readonly requestDelete: (payload: {
    readonly nodeId: NodeId;
    readonly targetRelPath: string;
    readonly reason: string;
  }) => Promise<void>;
  readonly approveDelete: (approval: DirectoryDeleteApproval, note: string) => Promise<void>;
  readonly rejectDelete: (approval: DirectoryDeleteApproval, reason: string) => Promise<void>;
  readonly approveWaiver: (waiver: Waiver, note: string) => Promise<void>;
  readonly rejectWaiver: (waiver: Waiver, reason: string) => Promise<void>;
  readonly runBuildTest: (nodeId: NodeId) => Promise<void>;
  readonly sendPttTranscript: (transcript: string) => Promise<void>;
  readonly reportError: (text: string) => void;
  readonly clearNotice: () => void;
}
