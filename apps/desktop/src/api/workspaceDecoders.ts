import {
  parseIsoTimestamp,
  parseNodeId,
  parsePtyId,
  parseThoughtId,
  parseWorkspaceId,
  type NodeId,
} from '../domain/identifiers';
import { err, ok, type Result } from '../domain/result';
import type {
  BoundaryLevel,
  CharterChainEntry,
  DirectoryModeConfig,
  EffectiveGitMode,
  GitMode,
  NodeCharterBundle,
  NodeDiffGateSnapshot,
  NodeGateState,
  NodeRuntimeState,
  PulseColor,
  TreeNode,
  TreeSnapshot,
  UnmanagedDir,
} from '../domain/topology';
import type {
  AsrHttpConfig,
  AsrProvider,
  ParticipationMode,
  TtsHttpConfig,
  TtsProvider,
  VoiceAnnouncePolicy,
  VoiceConfig,
  WakePolicy,
  WorkspaceSummary,
} from '../domain/workspace';
import {
  asRecord,
  readArray,
  readBoolean,
  readBrand,
  readEnum,
  readNullableBrand,
  readNullableString,
  readNumber,
  readOptionalBoolean,
  readOptionalNumber,
  readString,
  readStringArray,
  type DecodeError,
} from './decodePrimitives';
import { decodeDependencyEdge } from './dependencyEdgeDecoder';
import { decodeAntiDemoFinding } from './telemetryDecoders';

const PARTICIPATION_MODES: readonly ParticipationMode[] = ['co_create', 'lead', 'focus'];
const WAKE_POLICIES: readonly WakePolicy[] = ['on_demand', 'lru_evict', 'queue', 'reject_when_full'];
const ANNOUNCE_POLICIES: readonly VoiceAnnouncePolicy[] = [
  'muted',
  'red_only',
  'red_and_watched',
  'studio_all',
];
const TTS_PROVIDERS: readonly TtsProvider[] = ['winrt', 'http'];
const ASR_PROVIDERS: readonly AsrProvider[] = ['none', 'http'];
const GIT_MODES: readonly GitMode[] = ['inherit', 'single_worktree', 'per_node_worktree'];
const EFFECTIVE_GIT_MODES: readonly EffectiveGitMode[] = ['single_worktree', 'per_node_worktree'];
const BOUNDARY_LEVELS: readonly BoundaryLevel[] = ['strict', 'guarded', 'audited'];
const PULSE_COLORS: readonly PulseColor[] = ['green', 'yellow', 'red'];
const RUNTIME_STATES: readonly NodeRuntimeState[] = [
  'Dormant',
  'Working',
  'NeedsApproval',
  'PausedForBoss',
  'Crashed',
];

function decodeNodeIdItem(raw: unknown, path: string): Result<NodeId, DecodeError> {
  if (typeof raw !== 'string') {
    return err({ path, expected: 'NodeId string' });
  }
  const parsed = parseNodeId(raw);
  if (!parsed.ok) {
    return err({ path, expected: 'non-empty NodeId' });
  }
  return ok(parsed.value);
}

function decodeTtsHttp(raw: unknown, path: string): Result<TtsHttpConfig | null, DecodeError> {
  if (raw === null || raw === undefined) {
    return ok(null);
  }
  const rec = asRecord(raw, path);
  if (!rec.ok) return rec;
  const endpointUrl = readString(rec.value, 'endpoint_url', path);
  if (!endpointUrl.ok) return endpointUrl;
  const voiceId = readNullableString(rec.value, 'voice_id', path);
  if (!voiceId.ok) return voiceId;
  const apiKeyEnv = readNullableString(rec.value, 'api_key_env', path);
  if (!apiKeyEnv.ok) return apiKeyEnv;
  return ok({
    endpoint_url: endpointUrl.value,
    voice_id: voiceId.value,
    api_key_env: apiKeyEnv.value,
  });
}

function decodeAsrHttp(raw: unknown, path: string): Result<AsrHttpConfig | null, DecodeError> {
  if (raw === null || raw === undefined) {
    return ok(null);
  }
  const rec = asRecord(raw, path);
  if (!rec.ok) return rec;
  const endpointUrl = readString(rec.value, 'endpoint_url', path);
  if (!endpointUrl.ok) return endpointUrl;
  const model = readNullableString(rec.value, 'model', path);
  if (!model.ok) return model;
  const apiKeyEnv = readNullableString(rec.value, 'api_key_env', path);
  if (!apiKeyEnv.ok) return apiKeyEnv;
  return ok({
    endpoint_url: endpointUrl.value,
    model: model.value,
    api_key_env: apiKeyEnv.value,
  });
}

export function decodeVoiceConfig(raw: unknown, path: string): Result<VoiceConfig, DecodeError> {
  const rec = asRecord(raw, path);
  if (!rec.ok) return rec;
  const enabled = readBoolean(rec.value, 'enabled', path);
  if (!enabled.ok) return enabled;
  const policy = readEnum(rec.value, 'announce_policy', ANNOUNCE_POLICIES, path);
  if (!policy.ok) return policy;
  const ttsProvider = readEnum(rec.value, 'tts_provider', TTS_PROVIDERS, path);
  if (!ttsProvider.ok) return ttsProvider;
  const ttsHttp = decodeTtsHttp(rec.value['tts_http'], `${path}.tts_http`);
  if (!ttsHttp.ok) return ttsHttp;
  const asrProvider = readEnum(rec.value, 'asr_provider', ASR_PROVIDERS, path);
  if (!asrProvider.ok) return asrProvider;
  const asrHttp = decodeAsrHttp(rec.value['asr_http'], `${path}.asr_http`);
  if (!asrHttp.ok) return asrHttp;
  const pttHotkey = readString(rec.value, 'ptt_hotkey', path);
  if (!pttHotkey.ok) return pttHotkey;

  return ok({
    enabled: enabled.value,
    announce_policy: policy.value,
    tts_provider: ttsProvider.value,
    tts_http: ttsHttp.value,
    asr_provider: asrProvider.value,
    asr_http: asrHttp.value,
    ptt_hotkey: pttHotkey.value,
  });
}

export function decodeWorkspaceSummary(
  raw: unknown,
  path: string,
): Result<WorkspaceSummary, DecodeError> {
  const rec = asRecord(raw, path);
  if (!rec.ok) return rec;
  const id = readBrand(rec.value, 'id', path, parseWorkspaceId);
  if (!id.ok) return id;
  const name = readString(rec.value, 'name', path);
  if (!name.ok) return name;
  const repoRoot = readString(rec.value, 'repo_root', path);
  if (!repoRoot.ok) return repoRoot;
  const branch = readString(rec.value, 'branch', path);
  if (!branch.ok) return branch;
  const participationMode = readEnum(rec.value, 'participation_mode', PARTICIPATION_MODES, path);
  if (!participationMode.ok) return participationMode;
  const emergencyBrakeActive = readBoolean(rec.value, 'emergency_brake_active', path);
  if (!emergencyBrakeActive.ok) return emergencyBrakeActive;
  const emergencyBrakeReason = readNullableString(rec.value, 'emergency_brake_reason', path);
  if (!emergencyBrakeReason.ok) return emergencyBrakeReason;
  const maxActiveAgents = readNumber(rec.value, 'max_active_agents', path);
  if (!maxActiveAgents.ok) return maxActiveAgents;
  const activeAgentCount = readNumber(rec.value, 'active_agent_count', path);
  if (!activeAgentCount.ok) return activeAgentCount;
  const wakePolicy = readEnum(rec.value, 'wake_policy', WAKE_POLICIES, path);
  if (!wakePolicy.ok) return wakePolicy;
  const pendingBossDecisions = readNumber(rec.value, 'pending_boss_decisions', path);
  if (!pendingBossDecisions.ok) return pendingBossDecisions;
  const voiceConfig = decodeVoiceConfig(rec.value['voice_config'], `${path}.voice_config`);
  if (!voiceConfig.ok) return voiceConfig;

  return ok({
    id: id.value,
    name: name.value,
    repo_root: repoRoot.value,
    branch: branch.value,
    participation_mode: participationMode.value,
    emergency_brake_active: emergencyBrakeActive.value,
    emergency_brake_reason: emergencyBrakeReason.value,
    max_active_agents: maxActiveAgents.value,
    active_agent_count: activeAgentCount.value,
    wake_policy: wakePolicy.value,
    pending_boss_decisions: pendingBossDecisions.value,
    voice_config: voiceConfig.value,
  });
}

export function decodeNodeGateState(raw: unknown, path: string): Result<NodeGateState, DecodeError> {
  const rec = asRecord(raw, path);
  if (!rec.ok) return rec;
  const kind = readEnum(rec.value, 'kind', ['open', 'soft_paused', 'emergency_brake'] as const, path);
  if (!kind.ok) return kind;
  switch (kind.value) {
    case 'open':
      return ok({ kind: 'open' });
    case 'soft_paused': {
      const thoughtId = readBrand(rec.value, 'thought_id', path, parseThoughtId);
      if (!thoughtId.ok) return thoughtId;
      const reason = readString(rec.value, 'reason', path);
      if (!reason.ok) return reason;
      return ok({ kind: 'soft_paused', thought_id: thoughtId.value, reason: reason.value });
    }
    case 'emergency_brake': {
      const reason = readNullableString(rec.value, 'reason', path);
      if (!reason.ok) return reason;
      return ok({ kind: 'emergency_brake', reason: reason.value });
    }
  }
}

export function decodeDirectoryModeConfig(
  raw: unknown,
  path: string,
): Result<DirectoryModeConfig, DecodeError> {
  const rec = asRecord(raw, path);
  if (!rec.ok) return rec;
  const mode = readEnum(
    rec.value,
    'mode',
    ['manager', 'leaf', 'contract', 'frozen', 'sandbox'] as const,
    path,
  );
  if (!mode.ok) return mode;
  switch (mode.value) {
    case 'manager': {
      const globs = readStringArray(rec.value, 'own_writable_globs', path);
      if (!globs.ok) return globs;
      return ok({ mode: 'manager', own_writable_globs: globs.value });
    }
    case 'leaf': {
      const deps = readArray(rec.value, 'allowed_deps', path, decodeNodeIdItem);
      if (!deps.ok) return deps;
      const apiGlobs = readStringArray(rec.value, 'public_api_globs', path);
      if (!apiGlobs.ok) return apiGlobs;
      return ok({ mode: 'leaf', allowed_deps: deps.value, public_api_globs: apiGlobs.value });
    }
    case 'contract': {
      const readers = readArray(rec.value, 'allowed_readers', path, decodeNodeIdItem);
      if (!readers.ok) return readers;
      const approver = readEnum(rec.value, 'approver', ['parent', 'boss'] as const, path);
      if (!approver.ok) return approver;
      const apiGlobs = readStringArray(rec.value, 'public_api_globs', path);
      if (!apiGlobs.ok) return apiGlobs;
      return ok({
        mode: 'contract',
        allowed_readers: readers.value,
        approver: approver.value,
        public_api_globs: apiGlobs.value,
      });
    }
    case 'frozen':
      return ok({ mode: 'frozen' });
    case 'sandbox': {
      const expiresAt = readNullableBrand(rec.value, 'expires_at', path, parseIsoTimestamp);
      if (!expiresAt.ok) return expiresAt;
      return ok({ mode: 'sandbox', expires_at: expiresAt.value });
    }
  }
}

export function decodeTreeNode(raw: unknown, path: string): Result<TreeNode, DecodeError> {
  const rec = asRecord(raw, path);
  if (!rec.ok) return rec;
  const id = readBrand(rec.value, 'id', path, parseNodeId);
  if (!id.ok) return id;
  const parentId = readNullableBrand(rec.value, 'parent_id', path, parseNodeId);
  if (!parentId.ok) return parentId;
  const relDir = readString(rec.value, 'rel_dir', path);
  if (!relDir.ok) return relDir;
  const displayName = readString(rec.value, 'display_name', path);
  if (!displayName.ok) return displayName;
  const modeConfig = decodeDirectoryModeConfig(rec.value['mode_config'], `${path}.mode_config`);
  if (!modeConfig.ok) return modeConfig;
  const agent = readNullableString(rec.value, 'agent', path);
  if (!agent.ok) return agent;
  const fallbackAgents = readStringArray(rec.value, 'fallback_agents', path);
  if (!fallbackAgents.ok) return fallbackAgents;
  const gitMode = readEnum(rec.value, 'git_mode', GIT_MODES, path);
  if (!gitMode.ok) return gitMode;
  const effectiveGitMode = readEnum(rec.value, 'effective_git_mode', EFFECTIVE_GIT_MODES, path);
  if (!effectiveGitMode.ok) return effectiveGitMode;
  const boundaryLevel = readEnum(rec.value, 'boundary_level', BOUNDARY_LEVELS, path);
  if (!boundaryLevel.ok) return boundaryLevel;
  const watchVoice = readBoolean(rec.value, 'watch_voice', path);
  if (!watchVoice.ok) return watchVoice;
  const runtimeState = readEnum(rec.value, 'runtime_state', RUNTIME_STATES, path);
  if (!runtimeState.ok) return runtimeState;
  const gateState = decodeNodeGateState(rec.value['gate_state'], `${path}.gate_state`);
  if (!gateState.ok) return gateState;
  const ownPulse = readEnum(rec.value, 'own_pulse', PULSE_COLORS, path);
  if (!ownPulse.ok) return ownPulse;
  const effectivePulse = readEnum(rec.value, 'effective_pulse', PULSE_COLORS, path);
  if (!effectivePulse.ok) return effectivePulse;
  const bubbledRedCount = readNumber(rec.value, 'bubbled_red_count', path);
  if (!bubbledRedCount.ok) return bubbledRedCount;
  const bubbledYellowCount = readNumber(rec.value, 'bubbled_yellow_count', path);
  if (!bubbledYellowCount.ok) return bubbledYellowCount;
  const unreadThoughts = readNumber(rec.value, 'unread_thoughts', path);
  if (!unreadThoughts.ok) return unreadThoughts;
  const activePtyId = readNullableBrand(rec.value, 'active_pty_id', path, parsePtyId);
  if (!activePtyId.ok) return activePtyId;
  const awaitingBossKey = readOptionalBoolean(rec.value, 'awaiting_boss_key', path, false);
  if (!awaitingBossKey.ok) return awaitingBossKey;
  const queuedTerminalMessages = readOptionalNumber(
    rec.value,
    'queued_terminal_messages',
    path,
    0,
  );
  if (!queuedTerminalMessages.ok) return queuedTerminalMessages;
  const sessionId = readNullableString(rec.value, 'session_id', path);
  if (!sessionId.ok) return sessionId;
  const lastSeenCommit = readNullableString(rec.value, 'last_seen_commit', path);
  if (!lastSeenCommit.ok) return lastSeenCommit;
  const hasHandoff = readBoolean(rec.value, 'has_handoff', path);
  if (!hasHandoff.ok) return hasHandoff;
  const children = readArray(rec.value, 'children', path, decodeNodeIdItem);
  if (!children.ok) return children;

  return ok({
    id: id.value,
    parent_id: parentId.value,
    rel_dir: relDir.value,
    display_name: displayName.value,
    mode_config: modeConfig.value,
    agent: agent.value,
    fallback_agents: fallbackAgents.value,
    git_mode: gitMode.value,
    effective_git_mode: effectiveGitMode.value,
    boundary_level: boundaryLevel.value,
    watch_voice: watchVoice.value,
    runtime_state: runtimeState.value,
    gate_state: gateState.value,
    own_pulse: ownPulse.value,
    effective_pulse: effectivePulse.value,
    bubbled_red_count: bubbledRedCount.value,
    bubbled_yellow_count: bubbledYellowCount.value,
    unread_thoughts: unreadThoughts.value,
    active_pty_id: activePtyId.value,
    awaiting_boss_key: awaitingBossKey.value,
    queued_terminal_messages: queuedTerminalMessages.value,
    session_id: sessionId.value,
    last_seen_commit: lastSeenCommit.value,
    has_handoff: hasHandoff.value,
    children: children.value,
  });
}

export function decodeUnmanagedDir(raw: unknown, path: string): Result<UnmanagedDir, DecodeError> {
  const rec = asRecord(raw, path);
  if (!rec.ok) return rec;
  const relDir = readString(rec.value, 'rel_dir', path);
  if (!relDir.ok) return relDir;
  const ownerNodeId = readBrand(rec.value, 'owner_node_id', path, parseNodeId);
  if (!ownerNodeId.ok) return ownerNodeId;
  return ok({ rel_dir: relDir.value, owner_node_id: ownerNodeId.value });
}

export { decodeDependencyEdge } from './dependencyEdgeDecoder';

export function decodeTreeSnapshot(raw: unknown, path: string): Result<TreeSnapshot, DecodeError> {
  const rec = asRecord(raw, path);
  if (!rec.ok) return rec;
  const workspace = decodeWorkspaceSummary(rec.value['workspace'], `${path}.workspace`);
  if (!workspace.ok) return workspace;
  const rootNodeId = readBrand(rec.value, 'root_node_id', path, parseNodeId);
  if (!rootNodeId.ok) return rootNodeId;
  const nodes = readArray(rec.value, 'nodes', path, decodeTreeNode);
  if (!nodes.ok) return nodes;
  const unmanagedDirs = readArray(rec.value, 'unmanaged_dirs', path, decodeUnmanagedDir);
  if (!unmanagedDirs.ok) return unmanagedDirs;
  const dependencyEdges = readArray(rec.value, 'dependency_edges', path, decodeDependencyEdge);
  if (!dependencyEdges.ok) return dependencyEdges;
  const topologyError = readNullableString(rec.value, 'topology_error', path);
  if (!topologyError.ok) return topologyError;
  const diskConfigPending = readNullableString(rec.value, 'disk_config_pending', path);
  if (!diskConfigPending.ok) return diskConfigPending;

  return ok({
    workspace: workspace.value,
    root_node_id: rootNodeId.value,
    nodes: nodes.value,
    unmanaged_dirs: unmanagedDirs.value,
    dependency_edges: dependencyEdges.value,
    topology_error: topologyError.value,
    disk_config_pending: diskConfigPending.value,
  });
}

function decodeCharterChainEntry(raw: unknown, path: string): Result<CharterChainEntry, DecodeError> {
  const rec = asRecord(raw, path);
  if (!rec.ok) return rec;
  const nodeId = readBrand(rec.value, 'node_id', path, parseNodeId);
  if (!nodeId.ok) return nodeId;
  const charterMd = readString(rec.value, 'charter_md', path);
  if (!charterMd.ok) return charterMd;
  return ok({ node_id: nodeId.value, charter_md: charterMd.value });
}

export function decodeNodeCharterBundle(
  raw: unknown,
  path: string,
): Result<NodeCharterBundle, DecodeError> {
  const rec = asRecord(raw, path);
  if (!rec.ok) return rec;
  const nodeId = readBrand(rec.value, 'node_id', path, parseNodeId);
  if (!nodeId.ok) return nodeId;
  const standardsMd = readString(rec.value, 'standards_md', path);
  if (!standardsMd.ok) return standardsMd;
  const charterChain = readArray(rec.value, 'charter_chain', path, decodeCharterChainEntry);
  if (!charterChain.ok) return charterChain;
  const decisionsMd = readString(rec.value, 'decisions_md', path);
  if (!decisionsMd.ok) return decisionsMd;
  const handoffMd = readNullableString(rec.value, 'handoff_md', path);
  if (!handoffMd.ok) return handoffMd;

  return ok({
    node_id: nodeId.value,
    standards_md: standardsMd.value,
    charter_chain: charterChain.value,
    decisions_md: decisionsMd.value,
    handoff_md: handoffMd.value,
  });
}

export function decodeNodeDiffGateSnapshot(
  raw: unknown,
  path: string,
): Result<NodeDiffGateSnapshot, DecodeError> {
  const rec = asRecord(raw, path);
  if (!rec.ok) return rec;
  const nodeId = readBrand(rec.value, 'node_id', path, parseNodeId);
  if (!nodeId.ok) return nodeId;
  const changedFiles = readStringArray(rec.value, 'changed_files', path);
  if (!changedFiles.ok) return changedFiles;
  const scopeGatePassed = readBoolean(rec.value, 'scope_gate_passed', path);
  if (!scopeGatePassed.ok) return scopeGatePassed;
  const violations = readStringArray(rec.value, 'violations', path);
  if (!violations.ok) return violations;
  const sandboxViolations = readStringArray(rec.value, 'sandbox_violations', path);
  if (!sandboxViolations.ok) return sandboxViolations;
  const worktreeBranch = readNullableString(rec.value, 'worktree_branch', path);
  if (!worktreeBranch.ok) return worktreeBranch;
  const worktreeAheadCommits = readOptionalNumber(rec.value, 'worktree_ahead_commits', path, 0);
  if (!worktreeAheadCommits.ok) return worktreeAheadCommits;
  const findings = readArray(rec.value, 'anti_demo_findings', path, decodeAntiDemoFinding);
  if (!findings.ok) return findings;

  return ok({
    node_id: nodeId.value,
    changed_files: changedFiles.value,
    scope_gate_passed: scopeGatePassed.value,
    violations: violations.value,
    sandbox_violations: sandboxViolations.value,
    worktree_branch: worktreeBranch.value,
    worktree_ahead_commits: worktreeAheadCommits.value,
    anti_demo_findings: findings.value,
  });
}
