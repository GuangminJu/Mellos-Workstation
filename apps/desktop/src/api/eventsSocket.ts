import type { ServerEventEnvelope } from '../domain/events';
import type { WorkspaceId } from '../domain/identifiers';
import type { DaemonClient } from './daemonClient';
import { decodeServerEventEnvelope } from './eventDecoders';

export type EventsSocketStatus = 'connecting' | 'connected' | 'reconnecting' | 'disconnected';

export interface EventsSocketHandlers {
  readonly onStatusChanged: (status: EventsSocketStatus, detail: string | null) => void;
  readonly onEnvelope: (envelope: ServerEventEnvelope) => void;
  readonly onDecodeError: (path: string, expected: string) => void;
}

const MIN_BACKOFF_MS = 600;
const MAX_BACKOFF_MS = 10_000;
const HEARTBEAT_INTERVAL_MS = 20_000;

export class DaemonEventsSocket {
  private readonly client: DaemonClient;
  private readonly workspaceId: WorkspaceId | null;
  private readonly handlers: EventsSocketHandlers;
  private socket: WebSocket | null = null;
  private reconnectTimer: number | null = null;
  private heartbeatTimer: number | null = null;
  private backoffMs = MIN_BACKOFF_MS;
  private disposed = false;

  public constructor(
    client: DaemonClient,
    workspaceId: WorkspaceId | null,
    handlers: EventsSocketHandlers,
  ) {
    this.client = client;
    this.workspaceId = workspaceId;
    this.handlers = handlers;
  }

  public start(): void {
    this.disposed = false;
    void this.connectOnce();
  }

  public dispose(): void {
    this.disposed = true;
    this.clearTimers();
    if (this.socket) {
      this.socket.close(1000, 'client_disposed');
      this.socket = null;
    }
    this.handlers.onStatusChanged('disconnected', null);
  }

  private async connectOnce(): Promise<void> {
    if (this.disposed) return;
    this.handlers.onStatusChanged('connecting', null);

    const ticketResult = await this.client.issueWsTicket();
    if (this.disposed) return;

    if (!ticketResult.ok) {
      const reason =
        ticketResult.error.kind === 'http'
          ? `WS ticket denied (${ticketResult.error.code})`
          : ticketResult.error.kind === 'network'
            ? `WS ticket unreachable (${ticketResult.error.message})`
            : `WS ticket decode error (${ticketResult.error.detail.path})`;
      this.scheduleReconnect(reason);
      return;
    }

    const query = new URLSearchParams();
    query.set('ticket', ticketResult.value.ticket.toQueryValue());
    if (this.workspaceId) {
      query.set('workspace_id', this.workspaceId);
    }

    const url = `${this.client.wsBaseUrl}/ws/events?${query.toString()}`;

    try {
      const ws = new WebSocket(url);
      this.socket = ws;

      ws.onopen = () => {
        if (this.disposed) return;
        this.backoffMs = MIN_BACKOFF_MS;
        this.handlers.onStatusChanged('connected', null);
        this.startHeartbeat();
      };

      ws.onmessage = (event) => {
        if (typeof event.data !== 'string') return;
        let parsedJson: unknown;
        try {
          parsedJson = JSON.parse(event.data);
        } catch {
          this.handlers.onDecodeError('ws', 'valid JSON text frame');
          return;
        }
        const decoded = decodeServerEventEnvelope(parsedJson);
        if (!decoded.ok) {
          this.handlers.onDecodeError(decoded.error.path, decoded.error.expected);
          return;
        }
        if ('kind' in decoded.value) {
          return;
        }
        this.handlers.onEnvelope(decoded.value);
      };

      ws.onerror = () => {
        if (this.disposed) return;
        this.handlers.onStatusChanged('reconnecting', 'Event stream connection interrupted');
      };

      ws.onclose = () => {
        this.clearHeartbeat();
        this.socket = null;
        if (this.disposed) return;
        this.scheduleReconnect('Event stream closed; retrying');
      };
    } catch {
      this.scheduleReconnect('Unable to open event WebSocket');
    }
  }

  private startHeartbeat(): void {
    this.clearHeartbeat();
    this.heartbeatTimer = window.setInterval(() => {
      if (this.socket && this.socket.readyState === WebSocket.OPEN) {
        this.socket.send(JSON.stringify({ type: 'Ping', ts: Date.now() }));
      }
    }, HEARTBEAT_INTERVAL_MS);
  }

  private scheduleReconnect(reason: string): void {
    this.clearTimers();
    this.handlers.onStatusChanged('reconnecting', reason);
    const delay = this.backoffMs;
    this.backoffMs = Math.min(this.backoffMs * 1.8, MAX_BACKOFF_MS);
    this.reconnectTimer = window.setTimeout(() => {
      void this.connectOnce();
    }, delay);
  }

  private clearHeartbeat(): void {
    if (this.heartbeatTimer !== null) {
      window.clearInterval(this.heartbeatTimer);
      this.heartbeatTimer = null;
    }
  }

  private clearTimers(): void {
    this.clearHeartbeat();
    if (this.reconnectTimer !== null) {
      window.clearTimeout(this.reconnectTimer);
      this.reconnectTimer = null;
    }
  }
}
