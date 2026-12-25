import { useRef } from 'react';
import { Check } from 'lucide-react';
import type { DaemonClient } from '../api/daemonClient';
import type { TranslationSession } from '../app/workstationSessionTypes';
import type { NodeId } from '../domain/identifiers';
import type { UnitNode } from '../domain/tree';
import { t } from '../i18n/translate';
import { TerminalViewport } from '../terminal/TerminalViewport';
import type { WebglContextPool } from '../terminal/webglPool';
import { NativeInputBar } from './NativeInputBar';

export interface UnitConversationProps {
  readonly slotId: string;
  readonly node: UnitNode;
  readonly client: DaemonClient | null;
  readonly webglPool: WebglContextPool;
  readonly previewLines: readonly string[] | null;
  readonly translation?: TranslationSession;
  readonly onConfirmTerminalReady: (nodeId: NodeId) => void;
  /** Resolves to the path the image was saved at, or null when it could not be saved. */
  readonly onSaveScreenshot: (node: UnitNode, image: File) => Promise<string | null>;
  readonly onError: (text: string) => void;
}

/** A unit's terminal: the BOSS writes to the unit by typing in it. */
export function UnitConversation(props: UnitConversationProps) {
  const {
    slotId,
    node,
    client,
    webglPool,
    previewLines,
    translation,
    onConfirmTerminalReady,
    onSaveScreenshot,
    onError,
  } = props;
  const terminalFocusRef = useRef<(() => void) | null>(null);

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
          <button
            type="button"
            className="btn sm icon-only primary"
            title={t('Ready')}
            aria-label={t('Ready')}
            onClick={() => onConfirmTerminalReady(node.id)}
          >
            <Check size={12} />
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
          focusRef={terminalFocusRef}
          onImagePaste={(image) => onSaveScreenshot(node, image)}
          onError={onError}
        />
      </div>

      {translation?.enabled && (
        <NativeInputBar
          key={node.id}
          node={node}
          translation={translation}
          onSaveScreenshot={onSaveScreenshot}
          onReturnFocusToTerminal={() => terminalFocusRef.current?.()}
        />
      )}
    </>
  );
}
