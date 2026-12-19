import { useState, type ClipboardEvent } from 'react';
import {
  ArrowUpRight,
  Columns2,
  Cpu,
  GitBranch,
  ImagePlus,
  Play,
  RefreshCw,
  Repeat2,
  Send,
  Shield,
  Terminal as TerminalIcon,
  X,
} from 'lucide-react';
import type { DaemonClient } from '../api/daemonClient';
import type { Thought } from '../domain/governance';
import type { NodeId } from '../domain/identifiers';
import { nodeStanding } from '../domain/topology';
import type { BoundaryLevel, TreeNode } from '../domain/topology';
import { t } from '../i18n/translate';
import {
  extractClipboardImageFile,
  formatByteSize,
  readFileAsScreenshotDraft,
  type PastedScreenshotDraft,
} from '../rules/screenshotClipboard';
import type { PtyStreamStatus } from '../terminal/ptySocket';
import { TerminalViewport } from '../terminal/TerminalViewport';
import type { RendererMode, WebglContextPool } from '../terminal/webglPool';
import { BriefConflictCard } from './BriefConflictCard';

export interface FocusBenchProps {
  readonly client: DaemonClient | null;
  readonly webglPool: WebglContextPool;
  readonly selectedNode: TreeNode | null;
  readonly secondaryNode: TreeNode | null;
  readonly activeAlert: Thought | null;
  readonly splitActive: boolean;
  readonly previewTranscripts: ReadonlyMap<NodeId, readonly string[]> | null;
  readonly onWakeNode: (nodeId: NodeId) => Promise<void>;
  readonly onConfirmTerminalReady: (nodeId: NodeId) => Promise<void>;
  readonly onOpenHandoff: (node: TreeNode) => void;
  readonly onOpenSwitchAgent: (node: TreeNode) => void;
  readonly onOpenPopup: (node: TreeNode) => void;
  readonly onToggleSplit: () => void;
  readonly onRuleAndNotifyBoth: (
    thought: Thought,
    rulingText: string,
    screenshots: readonly PastedScreenshotDraft[],
  ) => Promise<boolean>;
  readonly onApproveWaiver: (
    thought: Thought,
    rulingText: string,
    screenshots: readonly PastedScreenshotDraft[],
  ) => Promise<boolean>;
  readonly onTrackInWatchlist: (thought: Thought, note: string) => Promise<void>;
  readonly onError: (text: string) => void;
  readonly onSendBossMessage: (
    node: TreeNode,
    message: string,
    screenshots: readonly PastedScreenshotDraft[],
  ) => Promise<boolean>;
}

function boundaryPillClass(level: BoundaryLevel): string {
  switch (level) {
    case 'strict':
      return 'green';
    case 'guarded':
      return 'cyan';
    case 'audited':
      return 'yellow';
  }
}

function boundaryLabel(level: BoundaryLevel): string {
  switch (level) {
    case 'strict':
      return t('Strict');
    case 'guarded':
      return t('Guarded');
    case 'audited':
      return t('Audited');
  }
}

export function FocusBench(props: FocusBenchProps) {
  const {
    client,
    webglPool,
    selectedNode,
    secondaryNode,
    activeAlert,
    splitActive,
    previewTranscripts,
    onWakeNode,
    onConfirmTerminalReady,
    onOpenHandoff,
    onOpenSwitchAgent,
    onOpenPopup,
    onToggleSplit,
    onRuleAndNotifyBoth,
    onApproveWaiver,
    onTrackInWatchlist,
    onSendBossMessage,
    onError,
  } = props;

  const [bossMessage, setBossMessage] = useState('');
  const [bossScreenshots, setBossScreenshots] = useState<readonly PastedScreenshotDraft[]>([]);
  const [sendingBoss, setSendingBoss] = useState(false);
  const [primaryStatus, setPrimaryStatus] = useState<{
    readonly stream: PtyStreamStatus;
    readonly renderer: RendererMode;
  }>({ stream: 'offline', renderer: 'dom-fallback' });

  async function handleBossPaste(event: ClipboardEvent<HTMLInputElement>) {
    const file = extractClipboardImageFile(event.clipboardData);
    if (!file) return;
    event.preventDefault();
    await addScreenshotDraft(file);
  }

  async function addScreenshotDraft(file: File) {
    try {
      const draft = await readFileAsScreenshotDraft(file);
      setBossScreenshots((prev) => [...prev, draft]);
    } catch (error) {
      onError(
        t('Pasted screenshot is unreadable: {error}', {
          error: error instanceof Error ? error.message : String(error),
        }),
      );
    }
  }

  async function submitBossBar() {
    if (!selectedNode) return;
    const trimmed = bossMessage.trim();
    if (!trimmed && bossScreenshots.length === 0) return;
    setSendingBoss(true);
    try {
      const delivered = await onSendBossMessage(
        selectedNode,
        trimmed || t('[Screenshot attached by BOSS]'),
        bossScreenshots,
      );
      if (delivered) {
        setBossMessage('');
        setBossScreenshots([]);
      }
    } finally {
      setSendingBoss(false);
    }
  }

  if (!selectedNode) {
    return (
      <main className="studio-center-pane">
        <div className="empty-state" style={{ marginTop: 80 }}>
          <TerminalIcon size={24} />
          <span>{t('Select a directory node from the Living Pulse Tree to attach to its workspace.')}</span>
        </div>
      </main>
    );
  }

  const isFrozen = selectedNode.mode_config.mode === 'frozen';

  return (
    <main className="studio-center-pane">
      {activeAlert && (
        <BriefConflictCard
          key={activeAlert.id}
          thought={activeAlert}
          splitActive={splitActive}
          onRuleAndNotifyBoth={onRuleAndNotifyBoth}
          onApproveWaiver={onApproveWaiver}
          onTrackInWatchlist={onTrackInWatchlist}
          onToggleSplitTerminal={onToggleSplit}
          onError={onError}
        />
      )}

      <div className="terminal-header">
        <div style={{ display: 'flex', alignItems: 'center', gap: 8, minWidth: 0 }}>
          <span className={`pulse-dot ${selectedNode.effective_pulse}`} />
          <span className="mono" style={{ fontSize: 12, fontWeight: 600, color: 'var(--text-primary)' }}>
            {selectedNode.rel_dir || selectedNode.display_name}
          </span>
          <span className="pill slate" style={{ height: 20, fontSize: 10.5 }}>
            {nodeStanding(selectedNode)}
          </span>
          <span
            className={`pill ${primaryStatus.stream === 'live' ? 'green' : 'slate'}`}
            style={{ height: 20, fontSize: 10.5 }}
          >
            PTY · {primaryStatus.stream}
          </span>
          <span
            className={`pill ${primaryStatus.renderer === 'webgl' ? 'cyan' : 'slate'}`}
            style={{ height: 20, fontSize: 10.5 }}
            title={t('WebGL Context Pool (cap 4) with automatic DOM fallback on context loss')}
          >
            {primaryStatus.renderer === 'webgl' ? 'WebGL' : 'DOM'}
          </span>
        </div>

        <div style={{ display: 'flex', alignItems: 'center', gap: 6 }}>
          {!isFrozen && !selectedNode.active_pty_id && (
            <button
              type="button"
              className="btn sm success"
              onClick={() => void onWakeNode(selectedNode.id)}
            >
              <Play size={11} />
              {t('Wake Session')}
            </button>
          )}
          <button
            type="button"
            className={`btn sm ${splitActive ? 'primary' : ''}`}
            title={t('Toggle side-by-side parent/child split terminal')}
            onClick={onToggleSplit}
          >
            <Columns2 size={12} />
            {t('Split')}
          </button>
          <button
            type="button"
            className="btn sm"
            title={t('Open compact always-on-top Quick Popup')}
            onClick={() => onOpenPopup(selectedNode)}
          >
            <ArrowUpRight size={12} />
            {t('Popup')}
          </button>
        </div>
      </div>

      {selectedNode.active_pty_id && selectedNode.awaiting_boss_key && (
        <div
          style={{
            display: 'flex',
            alignItems: 'center',
            justifyContent: 'space-between',
            gap: 10,
            padding: '6px 12px',
            background: 'rgba(245, 158, 11, 0.12)',
            borderBottom: '1px solid var(--pulse-yellow-border)',
            fontSize: 12,
            color: '#fde68a',
          }}
        >
          <span>
            {t(
              'Fresh session holding {held} until you confirm any CLI trust/startup screen in the terminal (press a key) or click Ready.',
              {
                held:
                  selectedNode.queued_terminal_messages > 0
                    ? t('{count} queued message(s)', {
                        count: selectedNode.queued_terminal_messages,
                      })
                    : t('opening brief'),
              },
            )}
          </span>
          <button
            type="button"
            className="btn sm primary"
            onClick={() => void onConfirmTerminalReady(selectedNode.id)}
          >
            <Play size={11} />
            {t('Ready · Deliver')}
          </button>
        </div>
      )}

      <div className={`terminal-stage ${splitActive && secondaryNode ? 'split' : ''}`}>
        <div className="terminal-slot">
          <TerminalViewport
            slotId={`studio-primary:${selectedNode.id}`}
            client={client}
            ptyId={selectedNode.active_pty_id}
            webglPool={webglPool}
            visible
            previewLines={previewTranscripts?.get(selectedNode.id) ?? null}
            onScreenshotPaste={(file) => void addScreenshotDraft(file)}
            onStatusChange={(stream, renderer) => setPrimaryStatus({ stream, renderer })}
            onError={onError}
          />
        </div>

        {splitActive && secondaryNode && (
          <div className="terminal-slot">
            <div
              className="terminal-header"
              style={{ height: 26, background: '#0b0e14', borderBottomColor: 'var(--border-subtle)' }}
            >
              <span className="mono" style={{ fontSize: 11, color: '#7dd3fc' }}>
                {t('Split · {name} ({agent})', {
                  name: secondaryNode.display_name,
                  agent: secondaryNode.agent ?? t('no-agent'),
                })}
              </span>
              <span className="pill slate" style={{ height: 18, fontSize: 10 }}>
                {secondaryNode.runtime_state}
              </span>
            </div>
            <TerminalViewport
              slotId={`studio-secondary:${secondaryNode.id}`}
              client={client}
              ptyId={secondaryNode.active_pty_id}
              webglPool={webglPool}
              visible
              previewLines={previewTranscripts?.get(secondaryNode.id) ?? null}
              onError={onError}
            />
          </div>
        )}
      </div>

      <div className="terminal-statusbar">
        <div style={{ display: 'flex', alignItems: 'center', gap: 6, flexWrap: 'wrap' }}>
          <span className="pill slate mono">
            <Cpu size={11} />
            {selectedNode.agent ?? t('frozen / no AI')}
          </span>
          <span
            className={`pill ${boundaryPillClass(selectedNode.boundary_level)}`}
            title={t('Honest boundary enforcement tier (Strict / Guarded / Audited)')}
          >
            <Shield size={11} />
            {boundaryLabel(selectedNode.boundary_level)}
          </span>
          <span className="pill slate mono">
            <GitBranch size={11} />
            {selectedNode.effective_git_mode}
          </span>
          {selectedNode.gate_state.kind === 'soft_paused' && (
            <span className="pill red">{t('Soft-Paused · Write Locked')}</span>
          )}
          {selectedNode.gate_state.kind === 'emergency_brake' && (
            <span className="pill red">{t('Emergency Brake Active')}</span>
          )}
          {selectedNode.has_handoff && <span className="pill violet">HANDOFF.md</span>}
        </div>

        <div style={{ display: 'flex', alignItems: 'center', gap: 6 }}>
          <button
            type="button"
            className="btn sm"
            disabled={isFrozen}
            onClick={() => onOpenHandoff(selectedNode)}
          >
            <RefreshCw size={11} />
            {t('Handoff')}
          </button>
          <button
            type="button"
            className="btn sm"
            disabled={isFrozen}
            onClick={() => onOpenSwitchAgent(selectedNode)}
          >
            <Repeat2 size={11} />
            {t('Switch Agent')}
          </button>
        </div>
      </div>

      <div className="boss-quickbar">
        <span className="pill cyan" style={{ fontWeight: 600 }}>
          BOSS
        </span>
        <div style={{ flex: 1, display: 'flex', flexDirection: 'column', gap: 6, minWidth: 0 }}>
          {bossScreenshots.length > 0 && (
            <div className="screenshot-strip">
              {bossScreenshots.map((shot) => (
                <span key={shot.localId} className="screenshot-chip">
                  <img src={shot.previewDataUrl} alt={shot.filename} className="screenshot-thumb" />
                  <span className="mono">{shot.filename}</span>
                  <span>{formatByteSize(shot.sizeBytes)}</span>
                  <button
                    type="button"
                    aria-label={t('Remove screenshot')}
                    style={{
                      border: 'none',
                      background: 'transparent',
                      padding: 0,
                      display: 'inline-flex',
                      color: 'inherit',
                    }}
                    onClick={() =>
                      setBossScreenshots((prev) =>
                        prev.filter((item) => item.localId !== shot.localId),
                      )
                    }
                  >
                    <X size={12} />
                  </button>
                </span>
              ))}
            </div>
          )}
          <div style={{ display: 'flex', alignItems: 'center', gap: 7 }}>
            <input
              type="text"
              className="studio-input"
              disabled={isFrozen}
              placeholder={
                isFrozen
                  ? t('Frozen directory is strictly read-only')
                  : t('Send [WHO: BOSS] directive to {name}… (Ctrl+V screenshot)', {
                      name: selectedNode.display_name,
                    })
              }
              value={bossMessage}
              onChange={(event) => setBossMessage(event.target.value)}
              onPaste={handleBossPaste}
              onKeyDown={(event) => {
                if (event.key === 'Enter' && !event.shiftKey) {
                  event.preventDefault();
                  void submitBossBar();
                }
              }}
            />
            <span className="pill slate" title={t('Supports Ctrl+V screenshot paste')}>
              <ImagePlus size={11} />
              Ctrl+V
            </span>
            <button
              type="button"
              className="btn sm primary"
              disabled={isFrozen || sendingBoss}
              onClick={() => void submitBossBar()}
            >
              <Send size={12} />
              {t('Send')}
            </button>
          </div>
        </div>
      </div>
    </main>
  );
}
