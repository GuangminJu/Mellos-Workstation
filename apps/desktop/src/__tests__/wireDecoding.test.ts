import { describe, expect, it, vi } from 'vitest';
import { createHttpDaemonClient, encodeNodeSegment, type DaemonClient } from '../api/daemonClient';
import { decodeEventsFrame } from '../api/eventDecoders';
import { DaemonEventsSocket } from '../api/eventsSocket';
import { decodeTreeSnapshot } from '../api/treeDecoders';
import { DaemonKey, WsTicket, parseNodeId, parsePtyId, parseWorkspaceId } from '../domain/identifiers';
import { err } from '../domain/result';
import { parseLaunchRoute } from '../rules/launchMode';
import { decodePtyServerControlFrame } from '../terminal/ptyControlFrames';
import { DirectPtySocket } from '../terminal/ptySocket';

const WORKSPACE = {
  id: 'ws_1',
  name: 'GTA7',
  repo_root: 'C:/Projects/GTA7',
  emergency_brake_active: false,
  emergency_brake_reason: null,
};

const ROOT_NODE = {
  id: '.',
  parent_id: null,
  children: ['simulation'],
  rel_dir: '',
  display_name: 'GTA7',
  role: 'standard',
  listed_in_codex_app: true,
  agent: 'claude',
  model: null,
  runtime_state: 'Working',
  status_summary: 'Planning the traffic rewrite',
  status_at: '2026-12-19T08:30:00Z',
  active_pty_id: 'pty_1',
  awaiting_boss_key: false,
  queued_terminal_messages: 0,
  session_id: 'sess_1',
};

const SIMULATION_NODE = {
  ...ROOT_NODE,
  id: 'simulation',
  parent_id: '.',
  children: [],
  rel_dir: 'Simulation',
  display_name: 'Simulation',
  agent: null,
  runtime_state: 'Dormant',
  status_summary: null,
  status_at: null,
  active_pty_id: null,
  session_id: null,
};

const TREE = {
  workspace: WORKSPACE,
  nodes: [ROOT_NODE, SIMULATION_NODE],
  unmanaged_dirs: [{ rel_dir: 'Tools', owner_node_id: '.' }],
  topology_error: null,
};

const MESSAGE = {
  id: 'msg_1',
  from_node: 'simulation',
  to_node: '.',
  direction: 'up',
  body: 'Which pathfinding budget applies?',
  created_at: '2026-12-19T08:31:00Z',
};

function envelope(event: unknown) {
  return { seq: 7, timestamp: 1_797_669_060_000, workspace_id: 'ws_1', event };
}

describe('secrets', () => {
  it('never appear in text or JSON', () => {
    const key = DaemonKey.parse('key-secret');
    const ticket = WsTicket.parse('ticket-secret');
    expect(key.ok && ticket.ok).toBe(true);
    if (!key.ok || !ticket.ok) return;
    expect(`${key.value} ${ticket.value}`).not.toContain('secret');
    expect(JSON.stringify({ key: key.value, ticket: ticket.value })).not.toContain('secret');
    expect(key.value.toHeaderValue()).toBe('key-secret');
    expect(ticket.value.toQueryValue()).toBe('ticket-secret');
  });
});

describe('tree snapshot', () => {
  it('decodes units with and without an agent and a reported status', () => {
    const tree = decodeTreeSnapshot(TREE, 'tree');
    expect(tree.ok).toBe(true);
    if (!tree.ok) return;
    expect(tree.value.nodes.map((node) => node.runtime_state)).toEqual(['Working', 'Dormant']);
    expect(tree.value.nodes[0]?.status_summary).toBe('Planning the traffic rewrite');
    expect(tree.value.nodes[0]?.role).toBe('standard');
    expect(tree.value.nodes[1]?.agent).toBeNull();
    expect(tree.value.unmanaged_dirs).toEqual([{ rel_dir: 'Tools', owner_node_id: '.' }]);

    const auditorTree = decodeTreeSnapshot(
      {
        ...TREE,
        nodes: [
          ...TREE.nodes,
          {
            ...SIMULATION_NODE,
            id: 'auditor',
            parent_id: null,
            rel_dir: '.mellos/auditor',
            display_name: 'Auditor',
            role: 'auditor',
          },
        ],
      },
      'tree',
    );
    expect(auditorTree.ok).toBe(true);
    if (!auditorTree.ok) return;
    expect(auditorTree.value.nodes[2]?.role).toBe('auditor');
  });

  it('names what is wrong with a unit it cannot accept', () => {
    const removedState = decodeTreeSnapshot(
      { ...TREE, nodes: [{ ...ROOT_NODE, runtime_state: 'PausedForBoss' }] },
      'tree',
    );
    expect(removedState).toEqual(
      err({ path: 'tree.nodes[0].runtime_state', expected: 'Dormant | Working | Waiting | Blocked | Failed | Crashed' }),
    );

    const { awaiting_boss_key: _dropped, ...withoutKeyFlag } = ROOT_NODE;
    const missingField = decodeTreeSnapshot({ ...TREE, nodes: [withoutKeyFlag] }, 'tree');
    expect(missingField.ok).toBe(false);
  });
});

describe('events stream', () => {
  it('reads a runtime change as only the fields it carries', () => {
    const frame = decodeEventsFrame(
      envelope({
        type: 'NodeRuntimeChanged',
        node_id: 'simulation',
        runtime_state: 'Waiting',
        status_summary: null,
        status_at: '2026-12-19T08:32:00Z',
      }),
    );
    expect(frame.ok).toBe(true);
    if (!frame.ok || frame.value.kind !== 'event') return;
    expect(frame.value.envelope.event).toEqual({
      type: 'NodeRuntimeChanged',
      node_id: 'simulation',
      patch: { runtime_state: 'Waiting', status_summary: null, status_at: '2026-12-19T08:32:00Z' },
    });
  });

  it('decodes the other event kinds and its own pong', () => {
    const sent = decodeEventsFrame(envelope({ type: 'MessageSent', message: MESSAGE }));
    expect(sent.ok && sent.value.kind === 'event' && sent.value.envelope.event).toEqual({
      type: 'MessageSent',
      message: MESSAGE,
    });

    const { workspace: _workspace, ...treeOnly } = TREE;
    const updated = decodeEventsFrame(envelope({ type: 'TreeUpdated', ...treeOnly }));
    expect(updated.ok).toBe(true);

    const brake = decodeEventsFrame(
      envelope({ type: 'EmergencyBrakeChanged', active: true, reason: null }),
    );
    expect(brake.ok).toBe(true);

    expect(decodeEventsFrame({ type: 'Pong', ts: 1 })).toEqual({ ok: true, value: { kind: 'pong' } });
  });

  it('rejects an event kind the daemon no longer has', () => {
    expect(decodeEventsFrame(envelope({ type: 'PulseChanged', node_id: '.' })).ok).toBe(false);
  });
});

describe('daemon client', () => {
  function clientRecording(answer: unknown) {
    const calls: { url: string; method: string; body: unknown }[] = [];
    const fetchImpl = vi.fn(async (url: string | URL | Request, init?: RequestInit) => {
      calls.push({
        url: String(url),
        method: init?.method ?? 'GET',
        body: typeof init?.body === 'string' ? JSON.parse(init.body) : null,
      });
      return new Response(JSON.stringify(answer), { status: 200 });
    }) as typeof fetch;
    const client = createHttpDaemonClient({
      baseUrl: 'http://daemon',
      wsBaseUrl: 'ws://daemon',
      daemonKey: null,
      fetchImpl,
    });
    return { client, calls };
  }

  const workspaceId = parseWorkspaceId('ws_1');
  const root = parseNodeId('.');
  const nested = parseNodeId('source/game-core');
  if (!workspaceId.ok || !root.ok || !nested.ok) throw new Error('test identifiers must parse');

  it('writes the root unit as ~root and escapes other unit ids in paths', () => {
    expect(encodeNodeSegment(root.value)).toBe('~root');
    expect(encodeNodeSegment(nested.value)).toBe('source%2Fgame-core');
  });

  it('asks for a unit, the emergency stop and messages the way the daemon expects', async () => {
    const created = clientRecording({ node_id: 'tools' });
    const newUnit = {
      parent_node_id: root.value,
      rel_dir: 'Tools',
      display_name: 'Tools',
      agent: 'claude',
      mission: 'Own the build tools.',
    };
    expect(await created.client.createUnit(workspaceId.value, newUnit)).toEqual({ ok: true, value: 'tools' });
    expect(created.calls[0]).toEqual({
      url: 'http://daemon/api/v1/workspaces/ws_1/nodes/create',
      method: 'POST',
      body: newUnit,
    });

    const stopped = clientRecording({ active: true, reason: null });
    await stopped.client.setEmergencyBrake(workspaceId.value, true);
    expect(stopped.calls[0]).toEqual({
      url: 'http://daemon/api/v1/workspaces/ws_1/emergency-brake',
      method: 'PUT',
      body: { active: true, reason: null },
    });

    const listed = clientRecording({ messages: [MESSAGE] });
    const messages = await listed.client.listMessages(workspaceId.value, nested.value, 50);
    expect(messages.ok && messages.value).toHaveLength(1);
    expect(listed.calls[0]?.url).toBe(
      'http://daemon/api/v1/workspaces/ws_1/messages?node=source%2Fgame-core&limit=50',
    );

    const charter = clientRecording({ node_id: '.', charter_md: null, instructions_md: 'Ask first.' });
    expect(await charter.client.getCharter(workspaceId.value, root.value)).toEqual({
      ok: true,
      value: { node_id: '.', charter_md: null, instructions_md: 'Ask first.' },
    });
    expect(charter.calls[0]?.url).toBe('http://daemon/api/v1/workspaces/ws_1/nodes/~root/charter');

    const modelSet = clientRecording({ node_id: 'source/game-core', model: 'gemini-4-carbon-medium' });
    expect(await modelSet.client.setUnitModel(workspaceId.value, nested.value, 'gemini-4-carbon-medium')).toEqual({
      ok: true,
      value: null,
    });
    expect(modelSet.calls[0]).toEqual({
      url: 'http://daemon/api/v1/workspaces/ws_1/nodes/source%2Fgame-core/model',
      method: 'PUT',
      body: { model: 'gemini-4-carbon-medium' },
    });

    const auditorCreated = clientRecording({ node_id: 'auditor' });
    expect(
      await auditorCreated.client.createAuditor(workspaceId.value, {
        display_name: 'Auditor',
        agent: 'agy',
      }),
    ).toEqual({ ok: true, value: 'auditor' });
    expect(auditorCreated.calls[0]).toEqual({
      url: 'http://daemon/api/v1/workspaces/ws_1/auditor',
      method: 'POST',
      body: { display_name: 'Auditor', agent: 'agy' },
    });
  });
});

describe('terminal stream', () => {
  it('decodes control frames and rejects unknown ones', () => {
    expect(decodePtyServerControlFrame({ type: 'ReplayEnd', cols: 120, rows: 40, live: true })).toEqual({
      ok: true,
      value: { type: 'ReplayEnd', cols: 120, rows: 40, live: true },
    });
    expect(decodePtyServerControlFrame({ type: 'PtyExited', exit_code: null, reason: 'killed' }).ok).toBe(true);
    expect(decodePtyServerControlFrame({ type: 'Resize', cols: 1, rows: 1 }).ok).toBe(false);
  });

  it('opens no socket when the daemon refuses a ticket', async () => {
    const wsConstructor = vi.fn();
    const originalWebSocket = globalThis.WebSocket;
    const originalWindow = globalThis.window;
    globalThis.WebSocket = wsConstructor as unknown as typeof WebSocket;
    globalThis.window = {
      setTimeout: vi.fn(() => 1),
      clearTimeout: vi.fn(),
      setInterval: vi.fn(() => 1),
      clearInterval: vi.fn(),
    } as unknown as Window & typeof globalThis;

    try {
      const refusingClient = {
        baseUrl: 'http://127.0.0.1:47890',
        wsBaseUrl: 'ws://127.0.0.1:47890',
        issueWsTicket: vi.fn(async () =>
          err({ kind: 'http' as const, status: 401, code: 'UNAUTHORIZED', message: 'Bad key' }),
        ),
      } as unknown as DaemonClient;

      const ptyId = parsePtyId('pty_test_01');
      if (!ptyId.ok) throw new Error('test pty id must parse');
      const ptyStatuses: string[] = [];
      const ptySocket = new DirectPtySocket(refusingClient, ptyId.value, {
        onBinaryOutput: vi.fn(),
        onControlFrame: vi.fn(),
        onStatusChanged: (status) => ptyStatuses.push(status),
        onProtocolError: vi.fn(),
      });
      await ptySocket.connect();
      expect(ptyStatuses).toContain('offline');
      ptySocket.dispose();

      const eventStatuses: string[] = [];
      const eventsSocket = new DaemonEventsSocket(refusingClient, null, {
        onStatusChanged: (status) => eventStatuses.push(status),
        onEnvelope: vi.fn(),
        onDecodeError: vi.fn(),
        onReconnected: vi.fn(),
      });
      eventsSocket.start();
      await Promise.resolve();
      await Promise.resolve();
      expect(eventStatuses).toContain('reconnecting');
      eventsSocket.dispose();

      expect(wsConstructor).not.toHaveBeenCalled();
    } finally {
      globalThis.WebSocket = originalWebSocket;
      globalThis.window = originalWindow;
    }
  });
});

describe('launch route', () => {
  it('opens the popup for a unit and the main window otherwise', () => {
    expect(
      parseLaunchRoute('?mode=popup&workspace=ws_1&node=source%2Fgame-core&clicked_path=Source%2FCombat'),
    ).toEqual({
      kind: 'popup',
      workspaceId: 'ws_1',
      nodeId: 'source/game-core',
      clickedPath: 'Source/Combat',
      isPreviewHarness: false,
    });
    expect(parseLaunchRoute('?mode=popup&workspace=ws_1').kind).toBe('main');
    expect(parseLaunchRoute('?preview=1&node=docs')).toEqual({
      kind: 'main',
      initialWorkspaceId: null,
      initialNodeId: 'docs',
      isPreviewHarness: true,
    });
  });
});
