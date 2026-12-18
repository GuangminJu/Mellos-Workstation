import { useState } from 'react';
import { Mic, X } from 'lucide-react';
import { parseIsoTimestamp, type NodeId } from '../domain/identifiers';
import type {
  AgentKind,
  DirectoryModeConfig,
  DirectoryModeName,
  TreeNode,
  UnmanagedDir,
} from '../domain/topology';

export type NodeModalState =
  | { readonly kind: 'create_subdir'; readonly parent: TreeNode }
  | {
      readonly kind: 'designate_mode';
      readonly relDir: string;
      readonly initialName: string;
      readonly currentNode: TreeNode | null;
      readonly unmanagedDir: UnmanagedDir | null;
    }
  | { readonly kind: 'promote_leaf'; readonly node: TreeNode }
  | { readonly kind: 'switch_agent'; readonly node: TreeNode }
  | { readonly kind: 'handoff'; readonly node: TreeNode }
  | { readonly kind: 'request_delete'; readonly nodeId: NodeId; readonly targetRelPath: string }
  | { readonly kind: 'ptt_dictation'; readonly focusedNodeId: NodeId | null };

export interface NodeActionModalProps {
  readonly modal: NodeModalState;
  readonly onClose: () => void;
  readonly onCreateSubdir: (payload: {
    readonly parentNodeId: NodeId;
    readonly name: string;
    readonly modeConfig: DirectoryModeConfig;
    readonly agent: AgentKind | null;
    readonly mission: string | null;
    readonly nonGoals: string | null;
  }) => Promise<void>;
  readonly onDesignateMode: (payload: {
    readonly relDir: string;
    readonly displayName: string;
    readonly modeConfig: DirectoryModeConfig;
    readonly agent: AgentKind | null;
    readonly mission: string | null;
  }) => Promise<void>;
  readonly onPromoteLeaf: (payload: {
    readonly nodeId: NodeId;
    readonly ownWritableGlobs: readonly string[];
    readonly childSubdir: string;
    readonly childDisplayName: string;
    readonly childAgent: AgentKind;
    readonly childMission: string;
  }) => Promise<void>;
  readonly onSwitchAgent: (payload: {
    readonly nodeId: NodeId;
    readonly targetAgent: AgentKind;
    readonly persistToNodeToml: boolean;
    readonly reason: string;
  }) => Promise<void>;
  readonly onHandoff: (payload: {
    readonly nodeId: NodeId;
    readonly summaryLines: readonly string[] | null;
    readonly autoRestart: boolean;
    readonly reason: string;
  }) => Promise<void>;
  readonly onRequestDelete: (payload: {
    readonly nodeId: NodeId;
    readonly targetRelPath: string;
    readonly reason: string;
  }) => Promise<void>;
  readonly onSendPttTranscript: (transcript: string) => Promise<void>;
}

function buildModeConfig(
  mode: DirectoryModeName,
  globsCsv: string,
  expiresAt: string,
): { readonly ok: true; readonly config: DirectoryModeConfig } | { readonly ok: false; readonly error: string } {
  const parsedGlobs = globsCsv
    .split(',')
    .map((item) => item.trim())
    .filter((item) => item.length > 0);

  switch (mode) {
    case 'manager':
      return {
        ok: true,
        config: {
          mode: 'manager',
          own_writable_globs: parsedGlobs.length > 0 ? parsedGlobs : ['CMakeLists.txt'],
        },
      };
    case 'leaf':
      return {
        ok: true,
        config: { mode: 'leaf', allowed_deps: [], public_api_globs: parsedGlobs },
      };
    case 'contract':
      return {
        ok: true,
        config: {
          mode: 'contract',
          allowed_readers: [],
          approver: 'boss',
          public_api_globs: parsedGlobs.length > 0 ? parsedGlobs : ['Public/**/*.h'],
        },
      };
    case 'frozen':
      return { ok: true, config: { mode: 'frozen' } };
    case 'sandbox': {
      const trimmed = expiresAt.trim();
      if (trimmed.length === 0) {
        return { ok: true, config: { mode: 'sandbox', expires_at: null } };
      }
      const parsedTs = parseIsoTimestamp(trimmed, 'expires_at');
      if (!parsedTs.ok || Number.isNaN(Date.parse(parsedTs.value))) {
        return {
          ok: false,
          error: 'Sandbox expiry must be a valid RFC 3339 UTC timestamp (or blank).',
        };
      }
      return {
        ok: true,
        config: { mode: 'sandbox', expires_at: parsedTs.value },
      };
    }
  }
}

export function NodeActionModal(props: NodeActionModalProps) {
  const { modal, onClose } = props;

  const [name, setName] = useState(modal.kind === 'designate_mode' ? modal.initialName : '');
  const [mode, setMode] = useState<DirectoryModeName>(
    modal.kind === 'designate_mode' && modal.currentNode
      ? modal.currentNode.mode_config.mode
      : 'leaf',
  );
  const [agent, setAgent] = useState<AgentKind>(
    modal.kind === 'switch_agent'
      ? modal.node.fallback_agents[0] ?? (modal.node.agent === 'codex' ? 'claude' : 'codex')
      : modal.kind === 'designate_mode' && modal.currentNode?.agent
        ? modal.currentNode.agent
        : 'agy',
  );
  const [mission, setMission] = useState('');
  const [nonGoals, setNonGoals] = useState('');
  const [globs, setGlobs] = useState('CMakeLists.txt');
  const [expiresAt, setExpiresAt] = useState('2027-01-15T00:00:00Z');
  const [reason, setReason] = useState('');
  const [persistToml, setPersistToml] = useState(false);
  const [autoRestart, setAutoRestart] = useState(true);
  const [handoffText, setHandoffText] = useState('');
  const [childSubdir, setChildSubdir] = useState('Core');
  const [transcript, setTranscript] = useState('');
  const [validationError, setValidationError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);

  async function handleSubmit() {
    setValidationError(null);
    setBusy(true);
    try {
      switch (modal.kind) {
        case 'create_subdir': {
          if (!name.trim()) {
            setValidationError('Subdirectory name is required.');
            return;
          }
          const built = buildModeConfig(mode, globs, expiresAt);
          if (!built.ok) {
            setValidationError(built.error);
            return;
          }
          await props.onCreateSubdir({
            parentNodeId: modal.parent.id,
            name: name.trim(),
            modeConfig: built.config,
            agent: mode === 'frozen' ? null : agent,
            mission: mode === 'frozen' ? null : mission.trim() || `Owned directory unit ${name.trim()}`,
            nonGoals: mode === 'frozen' ? null : nonGoals.trim() || 'No out-of-scope edits',
          });
          onClose();
          break;
        }
        case 'designate_mode': {
          const built = buildModeConfig(mode, globs, expiresAt);
          if (!built.ok) {
            setValidationError(built.error);
            return;
          }
          await props.onDesignateMode({
            relDir: modal.relDir,
            displayName: name.trim() || modal.initialName,
            modeConfig: built.config,
            agent: mode === 'frozen' ? null : agent,
            mission: mode === 'frozen' ? null : mission.trim() || 'Designated directory boundary',
          });
          onClose();
          break;
        }
        case 'promote_leaf': {
          await props.onPromoteLeaf({
            nodeId: modal.node.id,
            ownWritableGlobs: globs
              .split(',')
              .map((g) => g.trim())
              .filter(Boolean),
            childSubdir: childSubdir.trim() || 'Core',
            childDisplayName: childSubdir.trim() || 'Core',
            childAgent: agent,
            childMission: mission.trim() || 'Focused leaf implementation',
          });
          onClose();
          break;
        }
        case 'switch_agent': {
          await props.onSwitchAgent({
            nodeId: modal.node.id,
            targetAgent: agent,
            persistToNodeToml: persistToml,
            reason: reason.trim() || 'manual_or_failover_switch',
          });
          onClose();
          break;
        }
        case 'handoff': {
          const lines = handoffText
            .split('\n')
            .map((line) => line.trim())
            .filter(Boolean)
            .slice(0, 10);
          await props.onHandoff({
            nodeId: modal.node.id,
            summaryLines: lines.length > 0 ? lines : null,
            autoRestart,
            reason: reason.trim() || 'context_compaction',
          });
          onClose();
          break;
        }
        case 'request_delete': {
          if (!reason.trim()) return;
          await props.onRequestDelete({
            nodeId: modal.nodeId,
            targetRelPath: modal.targetRelPath,
            reason: reason.trim(),
          });
          onClose();
          break;
        }
        case 'ptt_dictation': {
          if (!transcript.trim()) return;
          await props.onSendPttTranscript(transcript.trim());
          onClose();
          break;
        }
      }
    } finally {
      setBusy(false);
    }
  }

  return (
    <div className="modal-backdrop" onMouseDown={onClose}>
      <div className="modal-panel" onMouseDown={(event) => event.stopPropagation()}>
        <div className="modal-header">
          <span>
            {modal.kind === 'create_subdir' && `Create Managed Subdir under ${modal.parent.display_name}`}
            {modal.kind === 'designate_mode' && `Designate Mode · ${modal.relDir}`}
            {modal.kind === 'promote_leaf' && `Promote ${modal.node.display_name} to Manager`}
            {modal.kind === 'switch_agent' && `Switch Agent / Failover · ${modal.node.display_name}`}
            {modal.kind === 'handoff' && `Graceful Handoff · ${modal.node.display_name}`}
            {modal.kind === 'request_delete' && `Request Delete · ${modal.targetRelPath}`}
            {modal.kind === 'ptt_dictation' && 'Push-to-Talk Voice Command (Win+H / ASR)'}
          </span>
          <button type="button" className="btn icon-only sm" onClick={onClose} aria-label="Close modal">
            <X size={13} />
          </button>
        </div>

        <div className="modal-body">
          {(modal.kind === 'create_subdir' || modal.kind === 'designate_mode') && (
            <>
              <label className="field-label">
                {modal.kind === 'create_subdir' ? 'Subdirectory Name' : 'Display Name'}
                <input
                  type="text"
                  className="studio-input"
                  value={name}
                  placeholder={modal.kind === 'create_subdir' ? 'Audio' : modal.initialName}
                  onChange={(event) => setName(event.target.value)}
                />
              </label>

              <label className="field-label">
                Explicit Directory Mode
                <select
                  className="control-select"
                  value={mode}
                  onChange={(event) => setMode(event.target.value as DirectoryModeName)}
                >
                  <option value="manager">Manager — Plans subdirs, owns manifest globs only</option>
                  <option value="leaf">Leaf — Full internal R/W, unrestricted subdirs</option>
                  <option value="contract">Contract — Shared APIs, changes require approval</option>
                  <option value="frozen">Frozen — Read-only / ignored (no AI)</option>
                  <option value="sandbox">Sandbox — Isolated prototype (forbidden in formal deps)</option>
                </select>
              </label>

              {mode !== 'frozen' && (
                <label className="field-label">
                  Bound Agent
                  <select
                    className="control-select"
                    value={agent}
                    onChange={(event) => setAgent(event.target.value)}
                  >
                    <option value="agy">agy</option>
                    <option value="codex">codex</option>
                    <option value="claude">claude</option>
                    <option value="generic">generic</option>
                  </select>
                </label>
              )}

              {mode === 'sandbox' && (
                <label className="field-label">
                  Sandbox Expiry (RFC 3339 UTC)
                  <input
                    type="text"
                    className="studio-input mono"
                    value={expiresAt}
                    onChange={(event) => setExpiresAt(event.target.value)}
                  />
                </label>
              )}

              {mode !== 'frozen' && (
                <label className="field-label">
                  Core Mission
                  <textarea
                    className="studio-textarea"
                    placeholder="What responsibility does this directory own?"
                    value={mission}
                    onChange={(event) => setMission(event.target.value)}
                  />
                </label>
              )}

              {modal.kind === 'create_subdir' && mode !== 'frozen' && (
                <label className="field-label">
                  Non-Goals
                  <input
                    type="text"
                    className="studio-input"
                    placeholder="What must this directory never touch?"
                    value={nonGoals}
                    onChange={(event) => setNonGoals(event.target.value)}
                  />
                </label>
              )}
            </>
          )}

          {modal.kind === 'promote_leaf' && (
            <>
              <label className="field-label">
                Manager Own Writable Globs (comma-separated)
                <input
                  type="text"
                  className="studio-input mono"
                  value={globs}
                  onChange={(event) => setGlobs(event.target.value)}
                />
              </label>
              <label className="field-label">
                Initial Child Leaf Subdirectory
                <input
                  type="text"
                  className="studio-input"
                  value={childSubdir}
                  onChange={(event) => setChildSubdir(event.target.value)}
                />
              </label>
              <label className="field-label">
                Child Leaf Agent
                <select
                  className="control-select"
                  value={agent}
                  onChange={(event) => setAgent(event.target.value)}
                >
                  <option value="agy">agy</option>
                  <option value="codex">codex</option>
                  <option value="claude">claude</option>
                  <option value="generic">generic</option>
                </select>
              </label>
            </>
          )}

          {modal.kind === 'switch_agent' && (
            <>
              <div style={{ fontSize: 12, color: 'var(--text-secondary)' }}>
                Automatically writes a ≤10-line <code>HANDOFF.md</code>, terminates the current PTY, and launches the target agent carrying forward active work orders.
              </div>
              <label className="field-label">
                Target Agent (Failover Hot-Swap)
                <select
                  className="control-select"
                  value={agent}
                  onChange={(event) => setAgent(event.target.value)}
                >
                  <option value="agy">agy</option>
                  <option value="codex">codex</option>
                  <option value="claude">claude</option>
                  <option value="generic">generic</option>
                </select>
              </label>
              <label className="field-label">
                Reason
                <input
                  type="text"
                  className="studio-input"
                  placeholder="rate_limit_429 / crash_failover / model_preference"
                  value={reason}
                  onChange={(event) => setReason(event.target.value)}
                />
              </label>
              <label style={{ display: 'flex', alignItems: 'center', gap: 7, fontSize: 12 }}>
                <input
                  type="checkbox"
                  checked={persistToml}
                  onChange={(event) => setPersistToml(event.target.checked)}
                />
                Persist new default agent to <code>.mellos/node.toml</code>
              </label>
            </>
          )}

          {modal.kind === 'handoff' && (
            <>
              <div style={{ fontSize: 12, color: 'var(--text-secondary)' }}>
                Leave blank for daemon auto-extraction, or enter up to 10 concise lines for <code>HANDOFF.md</code>.
              </div>
              <textarea
                className="studio-textarea mono"
                placeholder="Objective: ...\nCompleted: ...\nNext: ..."
                value={handoffText}
                onChange={(event) => setHandoffText(event.target.value)}
              />
              <label style={{ display: 'flex', alignItems: 'center', gap: 7, fontSize: 12 }}>
                <input
                  type="checkbox"
                  checked={autoRestart}
                  onChange={(event) => setAutoRestart(event.target.checked)}
                />
                Start fresh session immediately with <code>HANDOFF.md</code> injected
              </label>
            </>
          )}

          {modal.kind === 'request_delete' && (
            <>
              <div style={{ fontSize: 12, color: '#fca5a5' }}>
                Non-empty or managed directories ALWAYS require explicit BOSS confirmation in War Room before deletion executes.
              </div>
              <label className="field-label">
                Deletion Reason (required)
                <textarea
                  className="studio-textarea"
                  placeholder="Why should this directory be removed?"
                  value={reason}
                  onChange={(event) => setReason(event.target.value)}
                />
              </label>
            </>
          )}

          {modal.kind === 'ptt_dictation' && (
            <>
              <div style={{ display: 'flex', alignItems: 'center', gap: 8, fontSize: 12, color: 'var(--text-secondary)' }}>
                <Mic size={14} color="#38bdf8" />
                <span>
                  Press <strong>Win+H</strong> for native Windows voice typing or dictate a command routed with <code>[WHO: BOSS | TRIGGER: VoiceCommand]</code>.
                </span>
              </div>
              <textarea
                className="studio-textarea"
                autoFocus
                placeholder="e.g., Tell GameCore to pause the slot patch and extract a generic modifier table."
                value={transcript}
                onChange={(event) => setTranscript(event.target.value)}
              />
            </>
          )}
          {validationError && (
            <div style={{ color: '#fca5a5', fontSize: 12 }}>{validationError}</div>
          )}
        </div>

        <div className="modal-footer">
          <button type="button" className="btn" onClick={onClose}>
            Cancel
          </button>
          <button
            type="button"
            className={`btn ${modal.kind === 'request_delete' ? 'danger' : 'primary'}`}
            disabled={busy}
            onClick={() => void handleSubmit()}
          >
            {modal.kind === 'request_delete' ? 'Submit Delete Request' : 'Confirm'}
          </button>
        </div>
      </div>
    </div>
  );
}
