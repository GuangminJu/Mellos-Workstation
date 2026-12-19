import type { TimelineEntry } from '../domain/governance';
import {
  parseBuildRunId,
  parseNodeId,
  parseWorkspaceId,
  type BuildRunId,
  type NodeId,
  type WorkspaceId,
} from '../domain/identifiers';
import { err, ok, type Result } from '../domain/result';
import type { BuildRunResult, BuildRunStatus, MetricsBundle } from '../domain/telemetry';
import type { ParticipationMode, VoiceConfig } from '../domain/workspace';
import {
  asRecord,
  readArray,
  readBoolean,
  readBrand,
  readEnum,
  readNullableNumber,
  readNullableString,
  readNumber,
  readString,
  type DecodeError,
} from './decodePrimitives';
import { decodeTimelineEntry } from './governanceDecoders';
import type { ApiError, HttpTransport } from './httpTransport';
import { encodeWorkspaceSegment } from './nodePathEncoding';
import { decodeBuildRunResult, decodeMetricsBundle } from './telemetryDecoders';
import { decodeVoiceConfig } from './workspaceDecoders';

export interface BuildSubmissionResponse {
  readonly run_id: BuildRunId;
  readonly status: BuildRunStatus;
  readonly coalesced: boolean;
  readonly queue_position: number;
}

export interface PttTranscriptResponse {
  readonly routed_node_ids: readonly NodeId[];
  readonly delivered: boolean;
  readonly envelope_preview: string;
}

export interface ControlEndpoints {
  submitBuildTest(
    workspaceId: WorkspaceId,
    request: {
      readonly kind: 'build' | 'test' | 'build_and_test';
      readonly requested_by_node: NodeId;
      readonly command_override: string | null;
    },
  ): Promise<Result<BuildSubmissionResponse, ApiError>>;
  getBuildTest(
    workspaceId: WorkspaceId,
    runId: BuildRunId,
  ): Promise<Result<BuildRunResult, ApiError>>;
  getMetrics(
    workspaceId: WorkspaceId,
    nodeId?: NodeId,
  ): Promise<Result<MetricsBundle, ApiError>>;
  getTimeline(
    workspaceId: WorkspaceId,
    query?: { readonly node_id?: NodeId; readonly limit?: number },
  ): Promise<Result<readonly TimelineEntry[], ApiError>>;
  setParticipationMode(
    workspaceId: WorkspaceId,
    mode: ParticipationMode,
  ): Promise<
    Result<{ readonly workspace_id: WorkspaceId; readonly participation_mode: ParticipationMode }, ApiError>
  >;
  setBossFamiliarity(
    workspaceId: WorkspaceId,
    percent: number | null,
  ): Promise<Result<number | null, ApiError>>;
  setEmergencyBrake(
    workspaceId: WorkspaceId,
    request: {
      readonly active: boolean;
      readonly reason: string | null;
      readonly scope: 'workspace' | 'global';
    },
  ): Promise<Result<{ readonly active: boolean; readonly reason: string | null }, ApiError>>;
  updateVoiceConfig(
    workspaceId: WorkspaceId,
    config: VoiceConfig,
  ): Promise<Result<VoiceConfig, ApiError>>;
  sendPttTranscript(
    workspaceId: WorkspaceId,
    request: {
      readonly transcript: string;
      readonly focused_node_id: NodeId | null;
      readonly last_announced_node_id: NodeId | null;
      readonly confirm_immediately: boolean;
    },
  ): Promise<Result<PttTranscriptResponse, ApiError>>;
}

function decodeNodeIdItem(raw: unknown, path: string): Result<NodeId, DecodeError> {
  if (typeof raw !== 'string') {
    return err({ path, expected: 'NodeId' });
  }
  const parsed = parseNodeId(raw);
  if (!parsed.ok) {
    return err({ path, expected: 'non-empty NodeId' });
  }
  return ok(parsed.value);
}

export function createControlEndpoints(transport: HttpTransport): ControlEndpoints {
  return {
    submitBuildTest(workspaceId, request) {
      return transport.requestJson(
        'POST',
        `/api/v1/workspaces/${encodeWorkspaceSegment(workspaceId)}/build-test`,
        request,
        (raw) => {
          const rec = asRecord(raw, 'build_submit');
          if (!rec.ok) return rec;
          const runId = readBrand(rec.value, 'run_id', 'build_submit', parseBuildRunId);
          if (!runId.ok) return runId;
          const status = readEnum(
            rec.value,
            'status',
            ['queued', 'running', 'passed', 'failed', 'cancelled'] as const,
            'build_submit',
          );
          if (!status.ok) return status;
          const coalesced = readBoolean(rec.value, 'coalesced', 'build_submit');
          if (!coalesced.ok) return coalesced;
          const queuePosition = readNumber(rec.value, 'queue_position', 'build_submit');
          if (!queuePosition.ok) return queuePosition;
          return ok({
            run_id: runId.value,
            status: status.value,
            coalesced: coalesced.value,
            queue_position: queuePosition.value,
          });
        },
      );
    },

    getBuildTest(workspaceId, runId) {
      return transport.requestJson(
        'GET',
        `/api/v1/workspaces/${encodeWorkspaceSegment(workspaceId)}/build-test/${encodeURIComponent(runId)}`,
        undefined,
        (raw) => decodeBuildRunResult(raw, 'build_result'),
      );
    },

    getMetrics(workspaceId, nodeId) {
      const suffix = nodeId ? `?node_id=${encodeURIComponent(nodeId)}` : '';
      return transport.requestJson(
        'GET',
        `/api/v1/workspaces/${encodeWorkspaceSegment(workspaceId)}/metrics${suffix}`,
        undefined,
        (raw) => decodeMetricsBundle(raw, 'metrics'),
      );
    },

    getTimeline(workspaceId, query) {
      const params = new URLSearchParams();
      if (query?.node_id) params.set('node_id', query.node_id);
      if (query?.limit) params.set('limit', String(query.limit));
      const suffix = params.toString() ? `?${params.toString()}` : '';
      return transport.requestJson(
        'GET',
        `/api/v1/workspaces/${encodeWorkspaceSegment(workspaceId)}/timeline${suffix}`,
        undefined,
        (raw) => {
          const rec = asRecord(raw, 'timeline');
          if (!rec.ok) return rec;
          return readArray(rec.value, 'entries', 'timeline', decodeTimelineEntry);
        },
      );
    },

    setParticipationMode(workspaceId, mode) {
      return transport.requestJson(
        'PUT',
        `/api/v1/workspaces/${encodeWorkspaceSegment(workspaceId)}/participation-mode`,
        { mode },
        (raw) => {
          const rec = asRecord(raw, 'participation_mode');
          if (!rec.ok) return rec;
          const id = readBrand(rec.value, 'workspace_id', 'participation_mode', parseWorkspaceId);
          if (!id.ok) return id;
          const parsedMode = readEnum(
            rec.value,
            'participation_mode',
            ['co_create', 'lead', 'focus'] as const,
            'participation_mode',
          );
          if (!parsedMode.ok) return parsedMode;
          return ok({ workspace_id: id.value, participation_mode: parsedMode.value });
        },
      );
    },

    setBossFamiliarity(workspaceId, percent) {
      return transport.requestJson(
        'PUT',
        `/api/v1/workspaces/${encodeWorkspaceSegment(workspaceId)}/boss-familiarity`,
        { percent },
        (raw) => {
          const rec = asRecord(raw, 'boss_familiarity');
          if (!rec.ok) return rec;
          return readNullableNumber(rec.value, 'boss_familiarity', 'boss_familiarity');
        },
      );
    },

    setEmergencyBrake(workspaceId, request) {
      return transport.requestJson(
        'POST',
        `/api/v1/workspaces/${encodeWorkspaceSegment(workspaceId)}/emergency-brake`,
        request,
        (raw) => {
          const rec = asRecord(raw, 'emergency_brake');
          if (!rec.ok) return rec;
          const active = readBoolean(rec.value, 'active', 'emergency_brake');
          if (!active.ok) return active;
          const reason = readNullableString(rec.value, 'reason', 'emergency_brake');
          if (!reason.ok) return reason;
          return ok({ active: active.value, reason: reason.value });
        },
      );
    },

    updateVoiceConfig(workspaceId, config) {
      return transport.requestJson(
        'PUT',
        `/api/v1/workspaces/${encodeWorkspaceSegment(workspaceId)}/voice-config`,
        config,
        (raw) => {
          const rec = asRecord(raw, 'voice_config');
          if (!rec.ok) return rec;
          return decodeVoiceConfig(rec.value['voice_config'], 'voice_config.voice_config');
        },
      );
    },

    sendPttTranscript(workspaceId, request) {
      return transport.requestJson(
        'POST',
        `/api/v1/workspaces/${encodeWorkspaceSegment(workspaceId)}/voice/ptt-transcript`,
        request,
        (raw) => {
          const rec = asRecord(raw, 'ptt_transcript');
          if (!rec.ok) return rec;
          const routed = readArray(rec.value, 'routed_node_ids', 'ptt_transcript', decodeNodeIdItem);
          if (!routed.ok) return routed;
          const delivered = readBoolean(rec.value, 'delivered', 'ptt_transcript');
          if (!delivered.ok) return delivered;
          const preview = readString(rec.value, 'envelope_preview', 'ptt_transcript');
          if (!preview.ok) return preview;
          return ok({
            routed_node_ids: routed.value,
            delivered: delivered.value,
            envelope_preview: preview.value,
          });
        },
      );
    },
  };
}
