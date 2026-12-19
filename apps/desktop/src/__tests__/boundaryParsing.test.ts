import { describe, expect, it, vi } from 'vitest';
import type { DaemonClient } from '../api/daemonClient';
import { decodePtyServerControlFrame, decodeServerEventEnvelope } from '../api/eventDecoders';
import { DaemonEventsSocket } from '../api/eventsSocket';
import { encodeNodeSegment } from '../api/nodePathEncoding';
import { decodeAntiDemoFinding, decodeMetricsBundle } from '../api/telemetryDecoders';
import { decodeNodeDiffGateSnapshot, decodeTreeSnapshot } from '../api/workspaceDecoders';
import { createRejectionPayload } from '../domain/governance';
import { DaemonKey, WsTicket, parsePtyId } from '../domain/identifiers';
import { err } from '../domain/result';
import { parseLaunchRoute } from '../rules/launchMode';
import { DirectPtySocket } from '../terminal/ptySocket';

describe('Boundary Parsing & Security Invariants', () => {
  it('redacts DaemonKey and WsTicket in stringification and JSON serialization', () => {
    const keyRes = DaemonKey.parse('secret-daemon-key-999');
    expect(keyRes.ok).toBe(true);
    if (!keyRes.ok) return;

    expect(String(keyRes.value)).not.toContain('secret-daemon-key-999');
    expect(JSON.stringify({ key: keyRes.value })).not.toContain('secret-daemon-key-999');
    expect(keyRes.value.toHeaderValue()).toBe('secret-daemon-key-999');

    const ticketRes = WsTicket.parse('wst_one_time_ticket');
    expect(ticketRes.ok).toBe(true);
    if (!ticketRes.ok) return;

    expect(String(ticketRes.value)).not.toContain('wst_one_time_ticket');
    expect(JSON.stringify({ ticket: ticketRes.value })).not.toContain('wst_one_time_ticket');
    expect(ticketRes.value.toQueryValue()).toBe('wst_one_time_ticket');
  });

  it('encodes :node URL segments using percent-encoding and ~root for dot root', () => {
    expect(encodeNodeSegment('.')).toBe('~root');
    expect(encodeNodeSegment('root')).toBe('root');
    expect(encodeNodeSegment('source/game-core')).toBe('source%2Fgame-core');
  });

  it('decodes valid TreeSnapshot including nullable agent for frozen nodes and wake_policy', () => {
    const decoded = decodeTreeSnapshot(
      {
        workspace: {
          id: 'ws_1',
          name: 'AGame',
          repo_root: 'C:/AGame',
          branch: 'main',
          participation_mode: 'lead',
          emergency_brake_active: false,
          emergency_brake_reason: null,
          max_active_agents: 4,
          active_agent_count: 1,
          wake_policy: 'lru_evict',
          pending_boss_decisions: 0,
          voice_config: {
            enabled: true,
            announce_policy: 'red_and_watched',
            tts_provider: 'winrt',
            tts_http: null,
            asr_provider: 'none',
            asr_http: null,
            ptt_hotkey: 'Alt+Space',
          },
        },
        root_node_id: 'root',
        nodes: [
          {
            id: 'root',
            parent_id: null,
            rel_dir: '',
            display_name: 'AGame',
            mode_config: { mode: 'manager', own_writable_globs: ['CMakeLists.txt'] },
            agent: 'claude',
            fallback_agents: ['codex'],
            git_mode: 'single_worktree',
            effective_git_mode: 'single_worktree',
            boundary_level: 'strict',
            watch_voice: false,
            runtime_state: 'Working',
            gate_state: { kind: 'open' },
            own_pulse: 'green',
            effective_pulse: 'green',
            bubbled_red_count: 0,
            bubbled_yellow_count: 0,
            unread_thoughts: 0,
            active_pty_id: null,
            session_id: null,
            last_seen_commit: null,
            has_handoff: false,
            children: ['third-party'],
          },
          {
            id: 'third-party',
            parent_id: 'root',
            rel_dir: 'ThirdParty',
            display_name: 'ThirdParty',
            mode_config: { mode: 'frozen' },
            agent: null,
            fallback_agents: [],
            git_mode: 'inherit',
            effective_git_mode: 'single_worktree',
            boundary_level: 'strict',
            watch_voice: false,
            runtime_state: 'Dormant',
            gate_state: { kind: 'open' },
            own_pulse: 'green',
            effective_pulse: 'green',
            bubbled_red_count: 0,
            bubbled_yellow_count: 0,
            unread_thoughts: 0,
            active_pty_id: null,
            session_id: null,
            last_seen_commit: null,
            has_handoff: false,
            children: [],
          },
        ],
        unmanaged_dirs: [],
        dependency_edges: [],
        topology_error: null,
        disk_config_pending: null,
      },
      'tree',
    );
    expect(decoded.ok).toBe(true);
    if (!decoded.ok) return;
    expect(decoded.value.nodes[1]?.agent).toBeNull();
    expect(decoded.value.workspace.wake_policy).toBe('lru_evict');
  });

  it('decodes unwrapped Pong and PTY control frames strictly at boundary', () => {
    const pong = decodeServerEventEnvelope({ type: 'Pong', ts: 1766114500000 });
    expect(pong.ok).toBe(true);
    if (pong.ok && 'kind' in pong.value) {
      expect(pong.value.kind).toBe('pong');
    }

    const replayEnd = decodePtyServerControlFrame({
      type: 'ReplayEnd',
      cols: 120,
      rows: 36,
      live: true,
    });
    expect(replayEnd.ok).toBe(true);

    const invalid = decodePtyServerControlFrame({ type: 'UnknownFrame' });
    expect(invalid.ok).toBe(false);
  });

  it('rejects incomplete work-order rejection payloads', () => {
    expect(createRejectionPayload('', 'alt', 'tradeoff').ok).toBe(false);
    expect(createRejectionPayload('rule', '   ', 'tradeoff').ok).toBe(false);
    expect(createRejectionPayload('rule', 'alt', '').ok).toBe(false);
    expect(createRejectionPayload('CHARTER §4', 'ModifierTag', '+1 round').ok).toBe(true);
  });

  it('parses popup launch query params cleanly', () => {
    const route = parseLaunchRoute(
      '?mode=popup&workspace=ws_agame&node=source%2Fgame-core&clicked_path=Source%2FGameCore%2FCombat',
    );
    expect(route.kind).toBe('popup');
    if (route.kind === 'popup') {
      expect(route.workspaceId).toBe('ws_agame');
      expect(route.nodeId).toBe('source/game-core');
      expect(route.clickedPath).toBe('Source/GameCore/Combat');
      expect(route.isPreviewHarness).toBe(false);
    }
  });

  it('enforces exact 5-variant AntiDemoFinding.category enum at boundary', () => {
    const valid = decodeAntiDemoFinding(
      {
        severity: 'warning',
        category: 'hardcode_branch',
        rel_path: 'Source/GameCore/Slot.cpp',
        line: 42,
        summary: 'Hardcoded branch',
        reviewer_agent: 'codex',
      },
      'finding',
    );
    expect(valid.ok).toBe(true);

    const invalid = decodeAntiDemoFinding(
      {
        severity: 'warning',
        category: 'invented_category',
        rel_path: 'Source/GameCore/Slot.cpp',
        line: 42,
        summary: 'Unknown category',
        reviewer_agent: 'codex',
      },
      'finding',
    );
    expect(invalid.ok).toBe(false);
  });

  it('decodes MetricsBundle.illegal_dependencies strictly as DependencyEdge[]', () => {
    const valid = decodeMetricsBundle(
      {
        workspace_id: 'ws_agame',
        captured_at: '2026-12-19T03:21:00Z',
        nodes: [
          {
            node_id: 'source/rendering',
            org_coupling: {
              orders_7d: 2,
              red_alerts_7d: 1,
              rejections_7d: 0,
              boundary_blocks_7d: 1,
              expired_waivers: 0,
            },
            code_delta: {
              max_function_lines_delta: 8,
              max_nesting_delta: 1,
              short_function_ratio: 0.1,
              todo_hack_demo_delta: 0,
              hotspots: [],
            },
            illegal_dependencies: [
              {
                from_node: 'source/rendering',
                to_node: 'source/experiments',
                declared: false,
                illegal: true,
                reason: 'Formal node includes Sandbox header ProtoFog.h',
                active_order_count: 0,
              },
            ],
            sandbox_reference_violations: ['Source/Rendering/Fog.cpp -> Source/Experiments/ProtoFog.h'],
            anti_demo_findings: [],
          },
        ],
      },
      'metrics',
    );
    expect(valid.ok).toBe(true);
    if (!valid.ok) return;
    const edge = valid.value.nodes[0]?.illegal_dependencies[0];
    expect(edge).toBeDefined();
    expect(edge?.from_node).toBe('source/rendering');
    expect(edge?.to_node).toBe('source/experiments');
    expect(edge?.illegal).toBe(true);
    expect(edge?.declared).toBe(false);

    const legacyStringPayload = decodeMetricsBundle(
      {
        workspace_id: 'ws_agame',
        captured_at: '2026-12-19T03:21:00Z',
        nodes: [
          {
            node_id: 'source/rendering',
            org_coupling: {
              orders_7d: 0,
              red_alerts_7d: 0,
              rejections_7d: 0,
              boundary_blocks_7d: 0,
              expired_waivers: 0,
            },
            code_delta: {
              max_function_lines_delta: 0,
              max_nesting_delta: 0,
              short_function_ratio: 0,
              todo_hack_demo_delta: 0,
              hotspots: [],
            },
            illegal_dependencies: ['source/rendering -> source/experiments'],
            sandbox_reference_violations: [],
            anti_demo_findings: [],
          },
        ],
      },
      'metrics',
    );
    expect(legacyStringPayload.ok).toBe(false);
  });

  it('aborts WebSocket connections without opening unauthenticated sockets on ticket failure', async () => {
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
      const failingClient = {
        baseUrl: 'http://127.0.0.1:47890',
        wsBaseUrl: 'ws://127.0.0.1:47890',
        issueWsTicket: vi.fn(async () =>
          err({ kind: 'http' as const, status: 401, code: 'UNAUTHORIZED', message: 'Bad key' }),
        ),
      } as unknown as DaemonClient;

      const ptyId = parsePtyId('pty_test_01');
      expect(ptyId.ok).toBe(true);
      if (!ptyId.ok) return;

      const ptyStatuses: string[] = [];
      const ptySocket = new DirectPtySocket(failingClient, ptyId.value, {
        onBinaryOutput: vi.fn(),
        onControlFrame: vi.fn(),
        onStatusChanged: (status) => ptyStatuses.push(status),
        onProtocolError: vi.fn(),
      });
      await ptySocket.connect();
      expect(wsConstructor).not.toHaveBeenCalled();
      expect(ptyStatuses).toContain('offline');
      ptySocket.dispose();

      const eventStatuses: string[] = [];
      const eventsSocket = new DaemonEventsSocket(failingClient, null, {
        onStatusChanged: (status) => eventStatuses.push(status),
        onEnvelope: vi.fn(),
        onDecodeError: vi.fn(),
        onReconnected: vi.fn(),
      });
      eventsSocket.start();
      await Promise.resolve();
      await Promise.resolve();
      expect(wsConstructor).not.toHaveBeenCalled();
      expect(eventStatuses).toContain('reconnecting');
      eventsSocket.dispose();
    } finally {
      globalThis.WebSocket = originalWebSocket;
      globalThis.window = originalWindow;
    }
  });

  it('decodes worktree merge metadata and terminal readiness fields with safe defaults', () => {
    const gate = decodeNodeDiffGateSnapshot(
      {
        node_id: 'source/game-core',
        changed_files: ['Source/GameCore/Combat/Hit.cpp'],
        scope_gate_passed: true,
        violations: [],
        sandbox_violations: [],
        worktree_branch: 'mellos/main/source__game-core',
        worktree_ahead_commits: 2,
        anti_demo_findings: [],
      },
      'diff_gate',
    );
    expect(gate.ok).toBe(true);
    if (gate.ok) {
      expect(gate.value.worktree_branch).toBe('mellos/main/source__game-core');
      expect(gate.value.worktree_ahead_commits).toBe(2);
    }

    const runtimeEvt = decodeServerEventEnvelope({
      seq: 9,
      timestamp: '2026-12-19T06:00:00Z',
      workspace_id: 'ws_agame',
      event: {
        type: 'NodeRuntimeChanged',
        node_id: 'source/game-core',
        branch: 'main',
        runtime_state: 'Working',
        gate_state: { kind: 'open' },
        agent: 'codex',
        active_pty_id: 'pty_01',
        awaiting_boss_key: true,
        queued_terminal_messages: 2,
        session_id: 'launch_01',
        failover_recommended: false,
        error_reason: null,
      },
    });
    expect(runtimeEvt.ok).toBe(true);
    if (
      runtimeEvt.ok &&
      'event' in runtimeEvt.value &&
      runtimeEvt.value.event.type === 'NodeRuntimeChanged'
    ) {
      expect(runtimeEvt.value.event.awaiting_boss_key).toBe(true);
      expect(runtimeEvt.value.event.queued_terminal_messages).toBe(2);
    }
  });
});
