import { useState, type ClipboardEvent } from 'react';
import { Play, Send, X } from 'lucide-react';
import type { DaemonClient } from '../api/daemonClient';
import type { NodeId } from '../domain/identifiers';
import type { UnitNode } from '../domain/tree';
import { t } from '../i18n/translate';
import {
  extractClipboardImageFile,
  formatByteSize,
  readFileAsScreenshotDraft,
  type PastedScreenshotDraft,
} from '../rules/screenshotClipboard';
import { TerminalViewport } from '../terminal/TerminalViewport';
import type { WebglContextPool } from '../terminal/webglPool';

export interface UnitConversationProps {
  readonly slotId: string;
  readonly node: UnitNode;
  readonly client: DaemonClient | null;
  readonly webglPool: WebglContextPool;
  readonly previewLines: readonly string[] | null;
  readonly onConfirmTerminalReady: (nodeId: NodeId) => void;
  readonly onSendBossMessage: (
    node: UnitNode,
    message: string,
    screenshots: readonly PastedScreenshotDraft[],
  ) => Promise<boolean>;
  readonly onError: (text: string) => void;
}

/** A unit's terminal with the bar the BOSS writes to it from. */
export function UnitConversation(props: UnitConversationProps) {
  const { slotId, node, client, webglPool, previewLines, onConfirmTerminalReady, onSendBossMessage, onError } =
    props;

  const [message, setMessage] = useState('');
  const [screenshots, setScreenshots] = useState<readonly PastedScreenshotDraft[]>([]);
  const [sending, setSending] = useState(false);

  async function addScreenshot(file: File) {
    try {
      const draft = await readFileAsScreenshotDraft(file);
      setScreenshots((prev) => [...prev, draft]);
    } catch (error) {
      onError(
        t('Pasted screenshot is unreadable: {error}', {
          error: error instanceof Error ? error.message : String(error),
        }),
      );
    }
  }

  function handlePaste(event: ClipboardEvent<HTMLInputElement>) {
    const file = extractClipboardImageFile(event.clipboardData);
    if (!file) return;
    event.preventDefault();
    void addScreenshot(file);
  }

  async function submit() {
    const text = message.trim();
    if (!text && screenshots.length === 0) return;
    setSending(true);
    try {
      if (await onSendBossMessage(node, text || t('[Screenshot attached by BOSS]'), screenshots)) {
        setMessage('');
        setScreenshots([]);
      }
    } finally {
      setSending(false);
    }
  }

  return (
    <>
      {node.active_pty_id && node.awaiting_boss_key && (
        <div className="connection-banner waiting">
          <span>
            {node.queued_terminal_messages > 0
              ? t(
                  'Waiting for your key: answer any start-up prompt in the terminal, or click Ready. {count} message(s) are held until then.',
                  { count: node.queued_terminal_messages },
                )
              : t(
                  'Waiting for your key: answer any start-up prompt in the terminal, or click Ready. The opening brief is held until then.',
                )}
          </span>
          <button type="button" className="btn sm primary" onClick={() => onConfirmTerminalReady(node.id)}>
            <Play size={11} />
            {t('Ready')}
          </button>
        </div>
      )}

      <div className="terminal-stage">
        <TerminalViewport
          slotId={slotId}
          client={client}
          ptyId={node.active_pty_id}
          webglPool={webglPool}
          previewLines={previewLines}
          onScreenshotPaste={(file) => void addScreenshot(file)}
          onError={onError}
        />
      </div>

      <div className="boss-bar">
        <span className="pill cyan">BOSS</span>
        <div className="boss-bar-draft">
          {screenshots.length > 0 && (
            <div className="screenshot-strip">
              {screenshots.map((shot) => (
                <span key={shot.localId} className="screenshot-chip">
                  <img src={shot.previewDataUrl} alt={shot.filename} className="screenshot-thumb" />
                  <span className="mono">{shot.filename}</span>
                  <span>{formatByteSize(shot.sizeBytes)}</span>
                  <button
                    type="button"
                    className="screenshot-remove"
                    aria-label={t('Remove screenshot')}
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
          <input
            type="text"
            className="studio-input"
            placeholder={t('Message {name} as the BOSS… (Ctrl+V pastes a screenshot)', {
              name: node.display_name,
            })}
            value={message}
            onChange={(event) => setMessage(event.target.value)}
            onPaste={handlePaste}
            onKeyDown={(event) => {
              if (event.key === 'Enter' && !event.shiftKey && !event.nativeEvent.isComposing) {
                event.preventDefault();
                void submit();
              }
            }}
          />
        </div>
        <button type="button" className="btn primary" disabled={sending} onClick={() => void submit()}>
          <Send size={12} />
          {t('Send')}
        </button>
      </div>
    </>
  );
}
