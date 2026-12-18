import type { DaemonClient } from '../api/daemonClient';
import { decodePtyServerControlFrame } from '../api/eventDecoders';
import type { PtyClientControlFrame, PtyServerControlFrame } from '../domain/events';
import type { PtyId } from '../domain/identifiers';

export type PtyStreamStatus = 'connecting' | 'replaying' | 'live' | 'exited' | 'offline';

export interface PtyStreamHandlers {
  readonly onBinaryOutput: (chunk: Uint8Array) => void;
  readonly onControlFrame: (frame: PtyServerControlFrame) => void;
  readonly onStatusChanged: (status: PtyStreamStatus, detail: string | null) => void;
}

const RESIZE_MIN_COLS = 20;
const RESIZE_MAX_COLS = 500;
const RESIZE_MIN_ROWS = 5;
const RESIZE_MAX_ROWS = 200;

export class DirectPtySocket {
  private readonly client: DaemonClient;
  private readonly ptyId: PtyId;
  private readonly handlers: PtyStreamHandlers;
  private readonly encoder = new TextEncoder();
  private socket: WebSocket | null = null;
  private disposed = false;

  public constructor(client: DaemonClient, ptyId: PtyId, handlers: PtyStreamHandlers) {
    this.client = client;
    this.ptyId = ptyId;
    this.handlers = handlers;
  }

  public async connect(): Promise<void> {
    if (this.disposed) return;
    this.handlers.onStatusChanged('connecting', null);

    const ticketResult = await this.client.issueWsTicket();
    if (this.disposed) return;

    if (!ticketResult.ok) {
      const reason =
        ticketResult.error.kind === 'http'
          ? `PTY auth ticket rejected (${ticketResult.error.code})`
          : ticketResult.error.kind === 'network'
            ? `PTY auth ticket unreachable (${ticketResult.error.message})`
            : `PTY auth ticket decode error (${ticketResult.error.detail.path})`;
      this.handlers.onStatusChanged('offline', reason);
      return;
    }

    const query = new URLSearchParams();
    query.set('ticket', ticketResult.value.ticket.toQueryValue());
    const url = `${this.client.wsBaseUrl}/ws/pty/${encodeURIComponent(this.ptyId)}?${query.toString()}`;

    try {
      const ws = new WebSocket(url);
      ws.binaryType = 'arraybuffer';
      this.socket = ws;

      ws.onopen = () => {
        if (this.disposed) return;
        this.handlers.onStatusChanged('replaying', null);
      };

      ws.onmessage = (event) => {
        if (this.disposed) return;
        if (event.data instanceof ArrayBuffer) {
          this.handlers.onBinaryOutput(new Uint8Array(event.data));
          return;
        }
        if (typeof event.data === 'string') {
          let parsed: unknown;
          try {
            parsed = JSON.parse(event.data);
          } catch {
            return;
          }
          const frame = decodePtyServerControlFrame(parsed);
          if (!frame.ok) {
            return;
          }
          this.handlers.onControlFrame(frame.value);
          switch (frame.value.type) {
            case 'ReplayBegin':
              this.handlers.onStatusChanged('replaying', null);
              break;
            case 'ReplayEnd':
              this.handlers.onStatusChanged(frame.value.live ? 'live' : 'exited', null);
              break;
            case 'PtyExited':
              this.handlers.onStatusChanged('exited', frame.value.reason);
              break;
            case 'PtyError':
              this.handlers.onStatusChanged('offline', frame.value.message);
              break;
            case 'Pong':
              break;
          }
        }
      };

      ws.onerror = () => {
        if (this.disposed) return;
        this.handlers.onStatusChanged('offline', 'Direct PTY WebSocket error');
      };

      ws.onclose = () => {
        this.socket = null;
        if (this.disposed) return;
        this.handlers.onStatusChanged('offline', 'Direct PTY stream disconnected');
      };
    } catch {
      this.handlers.onStatusChanged('offline', 'Unable to connect to direct PTY stream');
    }
  }

  public sendInput(utf8Text: string): void {
    if (!this.socket || this.socket.readyState !== WebSocket.OPEN) {
      return;
    }
    const bytes = this.encoder.encode(utf8Text);
    this.socket.send(bytes);
  }

  public sendResize(cols: number, rows: number): void {
    const clampedCols = Math.max(RESIZE_MIN_COLS, Math.min(RESIZE_MAX_COLS, Math.round(cols)));
    const clampedRows = Math.max(RESIZE_MIN_ROWS, Math.min(RESIZE_MAX_ROWS, Math.round(rows)));
    this.sendControl({ type: 'Resize', cols: clampedCols, rows: clampedRows });
  }

  public requestReplay(): void {
    this.sendControl({ type: 'RequestReplay' });
  }

  public dispose(): void {
    this.disposed = true;
    if (this.socket) {
      this.socket.close(1000, 'terminal_closed');
      this.socket = null;
    }
  }

  private sendControl(frame: PtyClientControlFrame): void {
    if (!this.socket || this.socket.readyState !== WebSocket.OPEN) {
      return;
    }
    this.socket.send(JSON.stringify(frame));
  }
}
