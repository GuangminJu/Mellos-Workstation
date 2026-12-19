import { useState, type ClipboardEvent } from 'react';
import {
  AlertOctagon,
  ExternalLink,
  ImagePlus,
  Pin,
  Play,
  Send,
  Shield,
  X,
} from 'lucide-react';
import type { DaemonClient } from '../api/daemonClient';
import { focusMainStudioWindow, setPopupAlwaysOnTop } from '../api/tauriBridge';
import type { Thought } from '../domain/governance';
import type { NodeId, WorkspaceId } from '../domain/identifiers';
import type { TreeNode } from '../domain/topology';
import { t } from '../i18n/translate';
import {
  extractClipboardImageFile,
  formatByteSize,
  readFileAsScreenshotDraft,
  type PastedScreenshotDraft,
} from '../rules/screenshotClipboard';
import { TerminalViewport } from '../terminal/TerminalViewport';
import type { WebglContextPool } from '../terminal/webglPool';

export interface QuickPopupViewProps {
  readonly client: DaemonClient | null;
  readonly webglPool: WebglContextPool;
  readonly workspaceId: WorkspaceId;
  readonly nodeId: NodeId;
  readonly clickedPath: string | null;
  readonly node: TreeNode | null;
  readonly activeAlert: Thought | null;
  readonly previewLines: readonly string[] | null;
  readonly onWakeNode: (nodeId: NodeId) => Promise<void>;
  readonly onConfirmTerminalReady: (nodeId: NodeId) => Promise<void>;
  readonly onSendBossMessage: (
    node: TreeNode,
    message: string,
    screenshots: readonly PastedScreenshotDraft[],
  ) => Promise<boolean>;
  readonly onError: (text: string) => void;
}

export function QuickPopupView(props: QuickPopupViewProps) {
  const {
    client,
    webglPool,
    workspaceId,
    nodeId,
    clickedPath,
    node,
    activeAlert,
    previewLines,
    onWakeNode,
    onConfirmTerminalReady,
    onSendBossMessage,
    onError,
  } = props;

  const [pinned, setPinned] = useState(true);
  const [message, setMessage] = useState('');
  const [screenshots, setScreenshots] = useState<readonly PastedScreenshotDraft[]>([]);
  const [sending, setSending] = useState(false);

  async function togglePin() {
    const next = !pinned;
    setPinned(next);
    await setPopupAlwaysOnTop(next);
  }

  async function handlePaste(event: ClipboardEvent<HTMLInputElement>) {
    const file = extractClipboardImageFile(event.clipboardData);
    if (!file) return;
    event.preventDefault();
    try {
      const draft = await readFileAsScreenshotDraft(file);
      setScreenshots((prev) => [...prev, draft]);
    } catch (error) {
      onError(
        t('Pasted screenshot is unreadable: {detail}', {
          detail: error instanceof Error ? error.message : String(error),
        }),
      );
    }
  }

  async function submit() {
    if (!node) return;
    const text = message.trim();
    if (!text && screenshots.length === 0) return;
    setSending(true);
    try {
      if (await onSendBossMessage(node, text || t('[Screenshot attached from Quick Popup]'), screenshots)) {
        setMessage('');
        setScreenshots([]);
      }
    } finally {
      setSending(false);
    }
  }

  return (
    <div className="popup-shell">
      <header
        style={{
          padding: '8px 12px',
          borderBottom: '1px solid var(--border-default)',
          background: activeAlert?.level === 'red'
            ? 'linear-gradient(180deg, rgba(239,68,68,0.16) 0%, #10141c 100%)'
            : '#10141c',
          display: 'flex',
          flexDirection: 'column',
          gap: 6,
          flexShrink: 0,
        }}
      >
        <div style={{ display: 'flex', alignItems: 'center', justifyContent: 'space-between', gap: 8 }}>
          <div style={{ display: 'flex', alignItems: 'center', gap: 7, minWidth: 0 }}>
            <span className={`pulse-dot ${node?.effective_pulse ?? 'green'}`} />
            <strong style={{ fontSize: 13 }}>{node?.display_name ?? nodeId}</strong>
            <span className="pill slate mono" style={{ height: 20, fontSize: 10.5 }}>
              {node?.agent ?? t('no-AI')}
            </span>
            {node && (
              <span className="pill cyan" style={{ height: 20, fontSize: 10.5 }}>
                <Shield size={10} />
                {node.boundary_level}
              </span>
            )}
            {clickedPath && (
              <span className="pill slate mono" style={{ height: 20, fontSize: 10.5 }}>
                {t('from {path}', { path: clickedPath })}
              </span>
            )}
          </div>

          <div style={{ display: 'flex', alignItems: 'center', gap: 5 }}>
            {node && !node.active_pty_id && node.mode_config.mode !== 'frozen' && (
              <button
                type="button"
                className="btn sm success"
                onClick={() => void onWakeNode(node.id)}
              >
                <Play size={11} />
                {t('Wake')}
              </button>
            )}
            <button
              type="button"
              className={`btn sm ${pinned ? 'primary' : ''}`}
              title={t('Toggle Always On Top')}
              onClick={() => void togglePin()}
            >
              <Pin size={11} />
              {pinned ? t('Pinned') : t('Pin')}
            </button>
            <button
              type="button"
              className="btn sm"
              title={t('Open in Main Mellos Studio')}
              onClick={() => void focusMainStudioWindow(workspaceId, nodeId, clickedPath)}
            >
              <ExternalLink size={11} />
              {t('Main Studio')}
            </button>
          </div>
        </div>

        {activeAlert && (
          <div
            style={{
              display: 'flex',
              alignItems: 'center',
              gap: 8,
              fontSize: 12,
              color: activeAlert.level === 'red' ? '#fecaca' : '#fde68a',
            }}
          >
            <AlertOctagon size={13} />
            <span>{activeAlert.summary}</span>
          </div>
        )}
      </header>

      {node?.active_pty_id && node.awaiting_boss_key && (
        <div
          style={{
            display: 'flex',
            alignItems: 'center',
            justifyContent: 'space-between',
            gap: 8,
            padding: '6px 12px',
            background: 'rgba(245, 158, 11, 0.12)',
            borderBottom: '1px solid var(--pulse-yellow-border)',
            fontSize: 11.5,
            color: '#fde68a',
          }}
        >
          <span>
            {node.queued_terminal_messages > 0
              ? t(
                  'Holding {count} queued message(s) until you confirm any CLI prompt in the terminal or click Ready.',
                  { count: node.queued_terminal_messages },
                )
              : t(
                  'Holding opening brief until you confirm any CLI prompt in the terminal or click Ready.',
                )}
          </span>
          <button
            type="button"
            className="btn sm primary"
            onClick={() => void onConfirmTerminalReady(node.id)}
          >
            <Play size={11} />
            {t('Ready · Deliver')}
          </button>
        </div>
      )}

      <div className="terminal-stage">
        <div className="terminal-slot">
          <TerminalViewport
            slotId={`popup:${workspaceId}:${nodeId}`}
            client={client}
            ptyId={node?.active_pty_id ?? null}
            webglPool={webglPool}
            visible
            previewLines={previewLines}
            onError={onError}
          />
        </div>
      </div>

      <footer className="boss-quickbar">
        <span className="pill cyan" style={{ fontWeight: 600 }}>
          BOSS
        </span>
        <div style={{ flex: 1, display: 'flex', flexDirection: 'column', gap: 5 }}>
          {screenshots.length > 0 && (
            <div className="screenshot-strip">
              {screenshots.map((shot) => (
                <span key={shot.localId} className="screenshot-chip">
                  <img src={shot.previewDataUrl} alt={shot.filename} className="screenshot-thumb" />
                  <span className="mono">{shot.filename}</span>
                  <span>{formatByteSize(shot.sizeBytes)}</span>
                  <button
                    type="button"
                    aria-label={t('Remove screenshot')}
                    style={{ border: 'none', background: 'transparent', padding: 0, color: 'inherit' }}
                    onClick={() =>
                      setScreenshots((prev) => prev.filter((item) => item.localId !== shot.localId))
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
              placeholder={t('Direct [WHO: BOSS] directive… (Ctrl+V screenshot)')}
              value={message}
              onChange={(event) => setMessage(event.target.value)}
              onPaste={handlePaste}
              onKeyDown={(event) => {
                if (event.key === 'Enter' && !event.shiftKey) {
                  event.preventDefault();
                  void submit();
                }
              }}
            />
            <span className="pill slate">
              <ImagePlus size={11} />
              Ctrl+V
            </span>
            <button
              type="button"
              className="btn sm primary"
              disabled={!node || sending}
              onClick={() => void submit()}
            >
              <Send size={12} />
              {t('Send')}
            </button>
          </div>
        </div>
      </footer>
    </div>
  );
}
