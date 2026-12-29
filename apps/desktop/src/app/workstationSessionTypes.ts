import type { DaemonClient, NewAuditorRequest, NewUnitRequest } from '../api/daemonClient';
import type { NodeId, TicketId } from '../domain/identifiers';
import type { Result } from '../domain/result';
import type {
  CreateTicketInput,
  Ticket,
  TicketDetail,
  UpdateTicketInput,
} from '../domain/ticket';
import type {
  BossMessageOutcome,
  DocumentRequest,
  TranslationPriority,
} from '../domain/translation';
import type { UnitNode } from '../domain/tree';
import type { TranslationState } from '../state/translationState';
import type { WorkstationState } from '../state/workstationState';

export interface TranslationSession {
  readonly enabled: boolean;
  readonly state: TranslationState;
  readonly translateToEnglish: (
    text: string,
    signal?: AbortSignal,
  ) => Promise<Result<string, string>>;
  readonly sendNativeMessage: (
    node: UnitNode,
    nativeText: string,
    englishText: string,
  ) => Promise<Result<BossMessageOutcome, string>>;
  readonly loadReplies: (nodeId: NodeId) => void;
  readonly loadWorkspaceDocs: () => void;
  readonly requestDocumentTranslation: (request: DocumentRequest) => void;
  readonly ensureTextsTranslated: (
    texts: readonly (string | null | undefined)[],
    priority?: TranslationPriority,
  ) => void;
}

export interface WorkstationSession {
  readonly state: WorkstationState;
  readonly client: DaemonClient | null;
  readonly translation: TranslationSession;
  /** What each unit's terminal shows when there is no daemon to stream it from. */
  readonly previewTranscripts: ReadonlyMap<NodeId, readonly string[]> | null;
  readonly retryConnection: () => void;
  readonly selectNode: (nodeId: NodeId) => void;
  readonly toggleEmergencyBrake: () => void;
  readonly wakeNode: (nodeId: NodeId) => void;
  readonly confirmTerminalReady: (nodeId: NodeId) => void;
  /** Saves an image the BOSS pasted for `node`; resolves to its path, or null when it failed. */
  readonly saveScreenshot: (node: UnitNode, image: File) => Promise<string | null>;
  /** Resolves to whether the unit was created. */
  readonly createUnit: (request: NewUnitRequest) => Promise<boolean>;
  /** Resolves to whether the independent auditor unit was created. */
  readonly createAuditor: (request: NewAuditorRequest) => Promise<boolean>;
  /** A running unit is restarted with the new agent. */
  readonly setUnitAgent: (node: UnitNode, agent: string) => void;
  /** A running unit is restarted in the same conversation with the new model (`null` = default). */
  readonly setUnitModel: (node: UnitNode, model: string | null) => void;
  /** Takes effect when the unit's agent next starts. */
  readonly setUnitCodexAppListing: (node: UnitNode, listed: boolean) => void;
  /** Resolves to whether the charter was saved. The agents that run under it are told of the change. */
  readonly saveCharter: (node: UnitNode, charterMd: string) => Promise<boolean>;
  /** Resolves to whether the instructions were saved. Only that unit's agent is told of the change. */
  readonly saveInstructions: (node: UnitNode, instructionsMd: string) => Promise<boolean>;
  readonly loadTicketDetail: (ticketId: TicketId) => Promise<TicketDetail | null>;
  readonly createTicket: (request: CreateTicketInput) => Promise<Ticket | null>;
  readonly updateTicket: (ticketId: TicketId, patch: UpdateTicketInput) => Promise<Ticket | null>;
  readonly addTicketComment: (ticketId: TicketId, body: string) => Promise<boolean>;
  readonly reportError: (text: string) => void;
  readonly clearNotice: () => void;
}
