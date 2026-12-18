import { useEffect, useRef, useState } from 'react';
import { FitAddon } from '@xterm/addon-fit';
import { WebglAddon } from '@xterm/addon-webgl';
import { Terminal } from '@xterm/xterm';
import '@xterm/xterm/css/xterm.css';
import type { DaemonClient } from '../api/daemonClient';
import type { PtyId } from '../domain/identifiers';
import { DirectPtySocket, type PtyStreamStatus } from './ptySocket';
import { decideTerminalKeyAction } from './terminalInputPolicy';
import { type RendererMode, type WebglContextPool } from './webglPool';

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
  readonly visible?: boolean;
  readonly previewLines?: readonly string[] | null;
  readonly onScreenshotPaste?: (file: File) => void;
  readonly onStatusChange?: (status: PtyStreamStatus, renderer: RendererMode) => void;
}

export function TerminalViewport(props: TerminalViewportProps) {
  const {
    slotId,
    client,
    ptyId,
    webglPool,
    visible = true,
    previewLines = null,
    onScreenshotPaste,
    onStatusChange,
  } = props;

  const containerRef = useRef<HTMLDivElement | null>(null);
  const terminalRef = useRef<Terminal | null>(null);
  const fitAddonRef = useRef<FitAddon | null>(null);
  const socketRef = useRef<DirectPtySocket | null>(null);

  const [streamStatus, setStreamStatus] = useState<PtyStreamStatus>(
    previewLines ? 'live' : ptyId ? 'connecting' : 'offline',
  );
  const [rendererMode, setRendererMode] = useState<RendererMode>('dom-fallback');

  const onScreenshotPasteRef = useRef(onScreenshotPaste);
  onScreenshotPasteRef.current = onScreenshotPaste;
  const onStatusChangeRef = useRef(onStatusChange);
  onStatusChangeRef.current = onStatusChange;
  const previewLinesRef = useRef(previewLines);
  previewLinesRef.current = previewLines;

  useEffect(() => {
    onStatusChangeRef.current?.(streamStatus, rendererMode);
  }, [streamStatus, rendererMode]);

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

    terminalRef.current = term;
    fitAddonRef.current = fitAddon;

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

      switch (decision.kind) {
        case 'passthrough':
          return true;
        case 'send-newline':
          event.preventDefault();
          socketRef.current?.sendInput('\n');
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
          void handleSmartClipboardPaste(
            (text) => {
              if (socketRef.current) {
                socketRef.current.sendInput(text);
              } else {
                term.write(text);
              }
            },
            (file) => onScreenshotPasteRef.current?.(file),
          );
          return false;
        }
      }
    });

    const dataDisposable = term.onData((data) => {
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
      dataDisposable.dispose();
      webglPool.release(slotId);
      socketRef.current?.dispose();
      socketRef.current = null;
      term.dispose();
      terminalRef.current = null;
      fitAddonRef.current = null;
    };
  }, [slotId, webglPool]);

  useEffect(() => {
    const term = terminalRef.current;
    if (!term) return;
    if (visible) {
      webglPool.acquire(
        slotId,
        term,
        () => new WebglAddon(),
        (mode) => {
          setRendererMode(mode);
        },
      );
      try {
        fitAddonRef.current?.fit();
      } catch {
        // Ignore fit before paint.
      }
    } else {
      webglPool.release(slotId);
      setRendererMode('dom-fallback');
    }
  }, [slotId, visible, webglPool]);

  useEffect(() => {
    const term = terminalRef.current;
    if (!term) return;

    socketRef.current?.dispose();
    socketRef.current = null;
    term.reset();

    if (previewLines && previewLines.length > 0) {
      for (const line of previewLines) {
        term.writeln(line);
      }
      setStreamStatus('live');
      return;
    }

    if (!client || !ptyId) {
      term.writeln('\x1b[38;5;244m[mellos] Session is Dormant. Click "Wake Session" or send a BOSS message to attach live ConPTY.\x1b[0m');
      setStreamStatus('offline');
      return;
    }

    const decoder = new TextDecoder('utf-8', { fatal: false });
    const socket = new DirectPtySocket(client, ptyId, {
      onBinaryOutput(chunk) {
        term.write(decoder.decode(chunk, { stream: true }));
      },
      onControlFrame(frame) {
        if (frame.type === 'ReplayEnd') {
          fitAddonRef.current?.fit();
          socket.sendResize(term.cols, term.rows);
        } else if (frame.type === 'PtyExited') {
          term.writeln(
            `\r\n\x1b[38;5;214m[mellos] PTY exited (code=${frame.exit_code ?? 'n/a'}, reason=${frame.reason})\x1b[0m`,
          );
        } else if (frame.type === 'PtyError') {
          term.writeln(`\r\n\x1b[38;5;203m[mellos] PTY error (${frame.code}): ${frame.message}\x1b[0m`);
        }
      },
      onStatusChanged(status) {
        setStreamStatus(status);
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
  }, [client, ptyId, previewLines]);

  return <div ref={containerRef} className="terminal-canvas-host" data-slot={slotId} />;
}

async function handleSmartClipboardPaste(
  onText: (text: string) => void,
  onImage: (file: File) => void,
): Promise<void> {
  if (!navigator.clipboard) return;
  try {
    if (typeof navigator.clipboard.read === 'function') {
      const items = await navigator.clipboard.read();
      for (const item of items) {
        const imageType = item.types.find((type) => type.startsWith('image/'));
        if (imageType) {
          const blob = await item.getType(imageType);
          const ext = imageType.split('/')[1] ?? 'png';
          onImage(new File([blob], `clipboard.${ext}`, { type: imageType }));
          return;
        }
      }
    }
    const text = await navigator.clipboard.readText();
    if (text.length > 0) {
      onText(text);
    }
  } catch {
    // Browser may restrict programmatic clipboard read without user grant.
  }
}
