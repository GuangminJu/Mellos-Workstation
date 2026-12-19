import type { DaemonClient } from '../api/daemonClient';
import { decodePtyServerControlFrame } from '../api/eventDecoders';
import type { PtyClientControlFrame, PtyServerControlFrame } from '../domain/events';
import type { PtyId } from '../domain/identifiers';
import { ReconnectBackoff } from '../api/reconnectBackoff';

export type PtyStreamStatus = 'connecting' | 'replaying' | 'live' | 'exited' | 'offline';

export interface PtyStreamHandlers {
  readonly onBinaryOutput: (chunk: Uint8Array) => void;
  readonly onControlFrame: (frame: PtyServerControlFrame) => void;
  readonly onStatusChanged: (status: PtyStreamStatus, detail: string | null) => void;
  readonly onProtocolError: (detail: string) => void;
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
  private readonly backoff = new ReconnectBackoff();
  private socket: WebSocket | null = null;
  private exited = false;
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
      this.scheduleReconnect(reason);
      return;
    }

    const query = new URLSearchParams();
    query.set('ticket', ticketResult.value.ticket.toQueryValue());
    const url = `${this.client.wsBaseUrl}/ws/pty/${encodeURIComponent(this.ptyId)}?${query.toString()}`;

    let ws: WebSocket;
    try {
      ws = new WebSocket(url);
    } catch (error) {
      this.scheduleReconnect(
        `Unable to open direct PTY stream (${error instanceof Error ? error.message : String(error)})`,
      );
      return;
    }
    ws.binaryType = 'arraybuffer';
    this.socket = ws;

    ws.onopen = () => {
      if (this.disposed) return;
      this.backoff.reset();
      this.handlers.onStatusChanged('replaying', null);
    };

    ws.onmessage = (event) => {
      if (this.disposed) return;
      if (event.data instanceof ArrayBuffer) {
        this.handlers.onBinaryOutput(new Uint8Array(event.data));
        return;
      }
      if (typeof event.data !== 'string') {
        this.handlers.onProtocolError('PTY stream sent a non-text, non-binary frame');
        return;
      }
      let parsed: unknown;
      try {
        parsed = JSON.parse(event.data);
      } catch {
        this.handlers.onProtocolError('PTY control frame is not valid JSON');
        return;
      }
      const frame = decodePtyServerControlFrame(parsed);
      if (!frame.ok) {
        this.handlers.onProtocolError(
          `Malformed PTY control frame at ${frame.error.path} (expected ${frame.error.expected})`,
        );
        return;
      }
      this.handlers.onControlFrame(frame.value);
      switch (frame.value.type) {
        case 'ReplayBegin':
          this.handlers.onStatusChanged('replaying', null);
          break;
        case 'ReplayEnd':
          if (!frame.value.live) {
            this.exited = true;
          }
          this.handlers.onStatusChanged(frame.value.live ? 'live' : 'exited', null);
          break;
        case 'PtyExited':
          this.exited = true;
          this.handlers.onStatusChanged('exited', frame.value.reason);
          break;
        case 'PtyError':
        case 'Pong':
          break;
      }
    };

    ws.onclose = (event) => {
      if (this.socket === ws) {
        this.socket = null;
      }
      if (this.disposed || this.exited) return;
      this.scheduleReconnect(`Direct PTY stream closed (code ${event.code})`);
    };
  }

  public sendInput(utf8Text: string): void {
    if (this.exited || !this.socket || this.socket.readyState !== WebSocket.OPEN) {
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
    this.backoff.cancel();
    if (this.socket) {
      this.socket.close(1000, 'terminal_closed');
      this.socket = null;
    }
  }

  private scheduleReconnect(reason: string): void {
    this.handlers.onStatusChanged('offline', reason);
    this.backoff.schedule(() => {
      void this.connect();
    });
  }

  private sendControl(frame: PtyClientControlFrame): void {
    if (!this.socket || this.socket.readyState !== WebSocket.OPEN) {
      return;
    }
    this.socket.send(JSON.stringify(frame));
  }
}
