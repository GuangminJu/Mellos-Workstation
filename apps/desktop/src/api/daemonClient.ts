import type { DaemonKey } from '../domain/identifiers';
import { createControlEndpoints, type ControlEndpoints } from './controlEndpoints';
import { createGovernanceEndpoints, type GovernanceEndpoints } from './governanceEndpoints';
import { createHttpTransport } from './httpTransport';
import { createSessionEndpoints, type SessionEndpoints } from './sessionEndpoints';
import { createWorkspaceEndpoints, type WorkspaceEndpoints } from './workspaceEndpoints';

export type { ApiError } from './httpTransport';
export type { BuildSubmissionResponse, PttTranscriptResponse } from './controlEndpoints';
export type {
  RuleConflictRequest,
  RuleConflictResponse,
  WorkOrdersResponse,
} from './governanceEndpoints';
export type {
  BossMessageResponse,
  HandoffResponse,
  ScreenshotUploadResponse,
  SwitchAgentResponse,
  WakeNodeResponse,
} from './sessionEndpoints';
export type { HealthResponse, WsTicketResponse } from './workspaceEndpoints';

export type DaemonClient = WorkspaceEndpoints &
  SessionEndpoints &
  GovernanceEndpoints &
  ControlEndpoints & {
    readonly baseUrl: string;
    readonly wsBaseUrl: string;
  };

export function createHttpDaemonClient(options: {
  readonly baseUrl: string;
  readonly wsBaseUrl: string;
  readonly daemonKey: DaemonKey | null;
  readonly fetchImpl?: typeof fetch;
}): DaemonClient {
  const transport = createHttpTransport(options);
  return {
    baseUrl: transport.baseUrl,
    wsBaseUrl: transport.wsBaseUrl,
    ...createWorkspaceEndpoints(transport),
    ...createSessionEndpoints(transport),
    ...createGovernanceEndpoints(transport),
    ...createControlEndpoints(transport),
  };
}
