import { useEffect, useRef, type MutableRefObject } from 'react';
import { ArrowDownToLine, ArrowUpToLine, Keyboard } from 'lucide-react';
import { FitAddon } from '@xterm/addon-fit';
import { WebglAddon } from '@xterm/addon-webgl';
import { Terminal } from '@xterm/xterm';
import '@xterm/xterm/css/xterm.css';
import type { DaemonClient } from '../api/daemonClient';
import { openWebPage } from '../api/tauriBridge';
import type { PtyId } from '../domain/identifiers';
import { t } from '../i18n/translate';
import { KeyRecord } from './keyRecord';
import { TerminalImeAnchor } from './imePositioning';
import { NewestLineFollower } from './newestLineFollower';
import { DirectPtySocket } from './ptySocket';
import { readSmartClipboardPayload } from './clipboardPaste';
import { decideTerminalKeyAction, SHIFT_ENTER_KEY } from './terminalInputPolicy';
import { openLinksOnClick } from './terminalLinks';
import type { WebglContextPool } from './webglPool';

const RESIZE_DEBOUNCE_MS = 50;

const TERMINAL_THEME = {
  background: '#090b0f',
  foreground: '#e5ecf6',
  cursor: '#38bdf8',
  cursorAccent: '#090b0f',
  selectionBackground: 'rgba(56, 189, 248, 0.28)',
  black: '#111622',
  red: '#f87171',
  green: '#34d399',
  yellow: '#fbbf24',
  blue: '#60a5fa',
  magenta: '#c084fc',
  cyan: '#22d3ee',
  white: '#e2e8f0',
  brightBlack: '#64748b',
  brightRed: '#fca5a5',
  brightGreen: '#6ee7b7',
  brightYellow: '#fde68a',
  brightBlue: '#93c5fd',
  brightMagenta: '#d8b4fe',
  brightCyan: '#67e8f9',
  brightWhite: '#f8fafc',
};

export interface TerminalViewportProps {
  readonly slotId: string;
  readonly client: DaemonClient | null;
  readonly ptyId: PtyId | null;
  readonly webglPool: WebglContextPool;
  readonly previewLines: readonly string[] | null;
  /** Saves a pasted image; the path it resolves to is typed into the terminal. */
  readonly onImagePaste: (image: File) => Promise<string | null>;
  readonly onError: (text: string) => void;
  /** Optional imperative handle so sibling controls (e.g. native input Esc) can return focus to xterm. */
  readonly focusRef?: MutableRefObject<(() => void) | null>;
}

export function TerminalViewport(props: TerminalViewportProps) {
  const { slotId, client, ptyId, webglPool, previewLines, onImagePaste, onError, focusRef } = props;

  const containerRef = useRef<HTMLDivElement | null>(null);
  const terminalRef = useRef<Terminal | null>(null);
  const fitAddonRef = useRef<FitAddon | null>(null);
  const socketRef = useRef<DirectPtySocket | null>(null);
  const followerRef = useRef<NewestLineFollower | null>(null);
  const imeAnchorRef = useRef<TerminalImeAnchor | null>(null);
  const keyRecordRef = useRef(new KeyRecord());

  const onImagePasteRef = useRef(onImagePaste);
  onImagePasteRef.current = onImagePaste;
  const onErrorRef = useRef(onError);
  onErrorRef.current = onError;
  const previewLinesRef = useRef(previewLines);
  previewLinesRef.current = previewLines;

  useEffect(() => {
    const container = containerRef.current;
    if (!container) return;

    const term = new Terminal({
      cursorBlink: true,
      cursorStyle: 'bar',
      fontFamily: "'JetBrains Mono', 'Cascadia Code', 'Consolas', monospace",
      fontSize: 13,
      lineHeight: 1.38,
      letterSpacing: 0,
      scrollback: 6000,
      allowProposedApi: false,
      convertEol: false,
      theme: TERMINAL_THEME,
    });

    const fitAddon = new FitAddon();
    term.loadAddon(fitAddon);
    term.open(container);
    fitAddon.fit();

    openLinksOnClick(term, (address) => {
      void openWebPage(address).then((opened) => {
        if (!opened.ok) onErrorRef.current(opened.error);
      });
    });

    const follower = new NewestLineFollower(term, container);
    const imeAnchor = new TerminalImeAnchor(term, container);
    terminalRef.current = term;
    fitAddonRef.current = fitAddon;
    followerRef.current = follower;
    imeAnchorRef.current = imeAnchor;
    if (focusRef) {
      focusRef.current = () => {
        imeAnchor.sync();
        term.focus();
      };
    }

    const keyRecord = keyRecordRef.current;
    const composition = (event: Event) => keyRecord.composition(event.type);
    container.addEventListener('compositionstart', composition, true);
    container.addEventListener('compositionend', composition, true);

    term.attachCustomKeyEventHandler((event) => {
      const decision = decideTerminalKeyAction({
        type: event.type,
        key: event.key,
        ctrlKey: event.ctrlKey,
        shiftKey: event.shiftKey,
        altKey: event.altKey,
        metaKey: event.metaKey,
        isComposing: event.isComposing,
        keyCode: event.keyCode,
        hasSelection: term.hasSelection(),
      });
      keyRecord.key({
        type: event.type,
        key: event.key,
        keyCode: event.keyCode,
        shiftKey: event.shiftKey,
        ctrlKey: event.ctrlKey,
        altKey: event.altKey,
        isComposing: event.isComposing,
        decision: decision.kind,
      });

      switch (decision.kind) {
        case 'passthrough':
          return true;
        case 'send-shift-enter':
          event.preventDefault();
          keyRecord.sent(SHIFT_ENTER_KEY);
          socketRef.current?.sendInput(SHIFT_ENTER_KEY);
          return false;
        case 'copy-selection': {
          const selected = term.getSelection();
          if (selected.length > 0 && navigator.clipboard) {
            void navigator.clipboard.writeText(selected);
          }
          event.preventDefault();
          return false;
        }
        case 'paste-clipboard': {
          event.preventDefault();
          void readSmartClipboardPayload(
            (text) => term.paste(text),
            (image) =>
              void onImagePasteRef.current(image).then((savedAt) => {
                if (savedAt) term.paste(savedAt);
              }),
            (text) => onErrorRef.current(text),
          );
          return false;
        }
      }
    });

    const dataDisposable = term.onData((data) => {
      keyRecord.sent(data);
      if (socketRef.current) {
        socketRef.current.sendInput(data);
      } else if (previewLinesRef.current) {
        if (data === '\r') {
          term.write('\r\n');
        } else if (data === '\x7f') {
          term.write('\b \b');
        } else {
          term.write(data);
        }
      }
    });

    let resizeTimer: number | null = null;
    const observer = new ResizeObserver(() => {
      if (resizeTimer !== null) {
        window.clearTimeout(resizeTimer);
      }
      resizeTimer = window.setTimeout(() => {
        try {
          fitAddon.fit();
          socketRef.current?.sendResize(term.cols, term.rows);
          follower.follow();
          imeAnchor.sync();
        } catch {
          // Ignore transient resize errors while hidden.
        }
      }, RESIZE_DEBOUNCE_MS);
    });
    observer.observe(container);

    return () => {
      if (resizeTimer !== null) {
        window.clearTimeout(resizeTimer);
      }
      observer.disconnect();
      container.removeEventListener('compositionstart', composition, true);
      container.removeEventListener('compositionend', composition, true);
      dataDisposable.dispose();
      imeAnchor.dispose();
      follower.dispose();
      webglPool.release(slotId);
      if (focusRef) {
        focusRef.current = null;
      }
      term.dispose();
      terminalRef.current = null;
      fitAddonRef.current = null;
      followerRef.current = null;
      imeAnchorRef.current = null;
    };
  }, [slotId, webglPool, focusRef]);

  useEffect(() => {
    const term = terminalRef.current;
    if (!term) return;
    webglPool.acquire(slotId, term, () => new WebglAddon(), () => {});
    try {
      fitAddonRef.current?.fit();
      imeAnchorRef.current?.sync();
    } catch {
      // Ignore fit before paint.
    }
  }, [slotId, webglPool]);

  // slotId and webglPool recreate the terminal; listing them here re-attaches the stream to the new instance.
  useEffect(() => {
    const term = terminalRef.current;
    if (!term) return;

    term.reset();
    followerRef.current?.startOver();

    if (previewLines && previewLines.length > 0) {
      for (const line of previewLines) {
        term.writeln(line);
      }
      return;
    }

    if (!client || !ptyId) {
      term.writeln(
        `\x1b[38;5;244m[mellos] ${t('This unit is not running. Click Wake or send it a message to start it.')}\x1b[0m`,
      );
      return;
    }

    const decoder = new TextDecoder('utf-8', { fatal: false });
    const socket = new DirectPtySocket(client, ptyId, {
      onBinaryOutput(chunk) {
        term.write(decoder.decode(chunk, { stream: true }));
      },
      onControlFrame(frame) {
        if (frame.type === 'ReplayBegin') {
          term.reset();
        } else if (frame.type === 'ReplayEnd') {
          fitAddonRef.current?.fit();
          socket.sendResize(term.cols, term.rows);
          imeAnchorRef.current?.sync();
        } else if (frame.type === 'PtyExited') {
          term.writeln(
            `\r\n\x1b[38;5;214m[mellos] ${t('PTY exited (code={code}, reason={reason})', {
              code: frame.exit_code ?? 'n/a',
              reason: frame.reason,
            })}\x1b[0m`,
          );
        } else if (frame.type === 'PtyError') {
          term.writeln(
            `\r\n\x1b[38;5;203m[mellos] ${t('PTY error ({code}): {message}', {
              code: frame.code,
              message: frame.message,
            })}\x1b[0m`,
          );
        }
      },
      onStatusChanged(status, detail) {
        if (status === 'offline' && detail) {
          term.writeln(
            `\r\n\x1b[38;5;244m[mellos] ${t('{detail}; reconnecting…', { detail })}\x1b[0m`,
          );
        }
      },
      onProtocolError(detail) {
        onErrorRef.current(detail);
      },
    });
    socketRef.current = socket;
    void socket.connect();

    return () => {
      socket.dispose();
      if (socketRef.current === socket) {
        socketRef.current = null;
      }
    };
  }, [slotId, webglPool, client, ptyId, previewLines]);

  return (
    <div className="terminal-viewport">
      <div ref={containerRef} className="terminal-canvas-host" data-slot={slotId} />
      <div className="terminal-jump">
        <button
          type="button"
          className="btn sm icon-only"
          title={t('Copy the record of the last keys this terminal received')}
          aria-label={t('Copy the record of the last keys this terminal received')}
          onClick={() => void navigator.clipboard.writeText(keyRecordRef.current.text())}
        >
          <Keyboard size={12} />
        </button>
        <button
          type="button"
          className="btn sm icon-only"
          title={t('Scroll to the oldest line kept')}
          aria-label={t('Scroll to the oldest line kept')}
          onClick={() => {
            terminalRef.current?.scrollToTop();
            followerRef.current?.userScrolled();
          }}
        >
          <ArrowUpToLine size={12} />
        </button>
        <button
          type="button"
          className="btn sm icon-only"
          title={t('Scroll to the newest line')}
          aria-label={t('Scroll to the newest line')}
          onClick={() => {
            terminalRef.current?.scrollToBottom();
            followerRef.current?.userScrolled();
          }}
        >
          <ArrowDownToLine size={12} />
        </button>
      </div>
    </div>
  );
}
