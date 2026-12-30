import type {
  IsoTimestamp,
  MessageId,
  NodeId,
  PtyId,
  TicketCommentId,
  TicketId,
  WorkspaceId,
} from '../domain/identifiers';
import type { UnitMessage } from '../domain/message';
import type { Ticket, TicketComment } from '../domain/ticket';
import type { TreeSnapshot, UnitNode } from '../domain/tree';

const WS_ID = 'ws_agame_48a1' as WorkspaceId;
const N_ROOT = '.' as NodeId;
const N_SOURCE = 'source' as NodeId;
const N_SHARED = 'source/shared' as NodeId;
const N_GAMECORE = 'source/game-core' as NodeId;
const N_RENDERING = 'source/rendering' as NodeId;
const N_DOCS = 'docs' as NodeId;

export interface PreviewWorkstationData {
  readonly tree: TreeSnapshot;
  readonly initialNodeId: NodeId;
  readonly messages: readonly UnitMessage[];
  readonly tickets: readonly Ticket[];
  readonly ticketComments: ReadonlyMap<TicketId, readonly TicketComment[]>;
  readonly charters: ReadonlyMap<NodeId, string>;
  readonly instructions: ReadonlyMap<NodeId, string>;
  readonly transcripts: ReadonlyMap<NodeId, readonly string[]>;
}

function minutesAgo(now: number, minutes: number): IsoTimestamp {
  return new Date(now - minutes * 60_000).toISOString() as IsoTimestamp;
}

function dormantUnit(
  unit: Pick<UnitNode, 'id' | 'parent_id' | 'children' | 'rel_dir' | 'display_name' | 'agent'>,
): UnitNode {
  return {
    ...unit,
    role: 'standard',
    model: null,
    listed_in_codex_app: unit.parent_id === null,
    runtime_state: 'Dormant',
    status_summary: null,
    status_at: null,
    active_pty_id: null,
    awaiting_boss_key: false,
    queued_terminal_messages: 0,
    session_id: null,
  };
}

export function createPreviewWorkstationData(now: number): PreviewWorkstationData {
  const nodes: readonly UnitNode[] = [
    {
      ...dormantUnit({
        id: N_ROOT,
        parent_id: null,
        children: [N_SOURCE, N_DOCS],
        rel_dir: '',
        display_name: 'AGame',
        agent: 'claude',
      }),
      runtime_state: 'Waiting',
      status_summary: 'Waiting for the BOSS to choose between a slot table and a third special case',
      status_at: minutesAgo(now, 4),
      active_pty_id: 'pty_root_01' as PtyId,
      session_id: 'sess_root_01',
    },
    {
      ...dormantUnit({
        id: N_SOURCE,
        parent_id: N_ROOT,
        children: [N_SHARED, N_GAMECORE, N_RENDERING],
        rel_dir: 'Source',
        display_name: 'Source',
        agent: 'codex',
      }),
      runtime_state: 'Working',
      status_summary: 'Splitting the dual-wield work between Shared and GameCore',
      status_at: minutesAgo(now, 9),
      active_pty_id: 'pty_source_02' as PtyId,
      session_id: 'sess_source_02',
    },
    {
      ...dormantUnit({
        id: N_SHARED,
        parent_id: N_SOURCE,
        children: [],
        rel_dir: 'Source/Shared',
        display_name: 'Shared',
        agent: 'claude',
      }),
      runtime_state: 'Working',
      status_summary: 'Drafting IAttributeSet v2 with a 64-bit modifier mask',
      status_at: minutesAgo(now, 2),
      active_pty_id: 'pty_shared_03' as PtyId,
      session_id: 'sess_shared_03',
    },
    {
      ...dormantUnit({
        id: N_GAMECORE,
        parent_id: N_SOURCE,
        children: [],
        rel_dir: 'Source/GameCore',
        display_name: 'GameCore',
        agent: 'agy',
      }),
      runtime_state: 'Waiting',
      status_summary:
        'Asked Source whether to add a third weapon-slot special case or build the slot table first; holding the damage pipeline change until it answers',
      status_at: minutesAgo(now, 6),
      active_pty_id: 'pty_gamecore_04' as PtyId,
      awaiting_boss_key: true,
      queued_terminal_messages: 1,
      session_id: 'sess_gamecore_04',
    },
    {
      ...dormantUnit({
        id: N_RENDERING,
        parent_id: N_SOURCE,
        children: [],
        rel_dir: 'Source/Rendering',
        display_name: 'Rendering',
        agent: 'codex',
      }),
      runtime_state: 'Crashed',
      status_summary: 'Benchmarking the fog reprojection pass',
      status_at: minutesAgo(now, 95),
    },
    dormantUnit({
      id: N_DOCS,
      parent_id: N_ROOT,
      children: [],
      rel_dir: 'Docs',
      display_name: 'Docs',
      agent: 'claude',
    }),
  ];

  const messages: readonly UnitMessage[] = [
    {
      id: 'msg_05' as MessageId,
      from_node: N_SOURCE,
      to_node: N_ROOT,
      direction: 'up',
      body: 'GameCore asks: a third weapon-slot special case ships today, a slot table takes two days and removes all three. I would build the table. Which does the BOSS want?',
      created_at: minutesAgo(now, 5),
    },
    {
      id: 'msg_04' as MessageId,
      from_node: N_GAMECORE,
      to_node: N_SOURCE,
      direction: 'up',
      body: 'Dual-wield needs a third special case in EquipSlot.cpp (lines 74 and 96 already have two). Add it, or replace all three with a slot table first?',
      created_at: minutesAgo(now, 7),
    },
    {
      id: 'msg_03' as MessageId,
      from_node: N_SOURCE,
      to_node: N_SHARED,
      direction: 'down',
      body: 'Extend IAttributeSet so a modifier can name the hand it applies to. Tell me when the header is ready.',
      created_at: minutesAgo(now, 11),
    },
    {
      id: 'msg_02' as MessageId,
      from_node: N_SOURCE,
      to_node: N_GAMECORE,
      direction: 'down',
      body: 'Add the offhand critical-hit bonus for dual-wield. Shared is extending IAttributeSet for it.',
      created_at: minutesAgo(now, 12),
    },
    {
      id: 'msg_01' as MessageId,
      from_node: N_ROOT,
      to_node: N_SOURCE,
      direction: 'down',
      body: 'The BOSS wants dual-wield with an offhand critical-hit bonus in the milestone build. Plan it and assign the parts.',
      created_at: minutesAgo(now, 26 * 60),
    },
  ];

  const tkt1 = 'tkt_01' as TicketId;
  const tkt2 = 'tkt_02' as TicketId;
  const tkt3 = 'tkt_03' as TicketId;
  const tkt4 = 'tkt_04' as TicketId;

  const tickets: readonly Ticket[] = [
    {
      id: tkt1,
      workspace_id: WS_ID,
      number: 1,
      parent_id: null,
      title: 'Dual-wield weapon slot table and offhand critical bonus',
      description:
        'Replace the special cases in EquipSlot.cpp with a unified slot table and wire the offhand crit modifier.',
      status: 'in_progress',
      priority: 'high',
      assignee: N_SOURCE,
      created_by: { kind: 'boss' },
      created_at: minutesAgo(now, 90),
      updated_at: minutesAgo(now, 5),
      closed_at: null,
      child_progress: {
        total: 2,
        done: 1,
        in_review: 1,
        in_progress: 0,
        open: 0,
        cancelled: 0,
      },
      comment_count: 1,
    },
    {
      id: tkt2,
      workspace_id: WS_ID,
      number: 2,
      parent_id: tkt1,
      title: 'Extend IAttributeSet v2 with 64-bit hand modifier mask',
      description: 'Expose hand selector bits so GameCore can apply offhand-only crit bonuses.',
      status: 'done',
      priority: 'normal',
      assignee: N_SHARED,
      created_by: { kind: 'unit', node_id: N_SOURCE },
      created_at: minutesAgo(now, 60),
      updated_at: minutesAgo(now, 15),
      closed_at: minutesAgo(now, 15),
      child_progress: { total: 0, done: 0, in_review: 0, in_progress: 0, open: 0, cancelled: 0 },
      comment_count: 1,
    },
    {
      id: tkt3,
      workspace_id: WS_ID,
      number: 3,
      parent_id: tkt1,
      title: 'Migrate EquipSlot.cpp to table-driven slot descriptors',
      description: 'Remove hard-coded special cases at lines 74 and 96 and cover with unit tests.',
      status: 'in_review',
      priority: 'high',
      assignee: N_GAMECORE,
      created_by: { kind: 'unit', node_id: N_SOURCE },
      created_at: minutesAgo(now, 55),
      updated_at: minutesAgo(now, 4),
      closed_at: null,
      child_progress: { total: 0, done: 0, in_review: 0, in_progress: 0, open: 0, cancelled: 0 },
      comment_count: 1,
    },
    {
      id: tkt4,
      workspace_id: WS_ID,
      number: 4,
      parent_id: null,
      title: 'Investigate fog reprojection frame-time spike on high preset',
      description: 'GPU timing jumped by 1.4ms after the temporal clamp change.',
      status: 'open',
      priority: 'urgent',
      assignee: N_RENDERING,
      created_by: { kind: 'boss' },
      created_at: minutesAgo(now, 30),
      updated_at: minutesAgo(now, 30),
      closed_at: null,
      child_progress: { total: 0, done: 0, in_review: 0, in_progress: 0, open: 0, cancelled: 0 },
      comment_count: 0,
    },
  ];

  const ticketComments = new Map<TicketId, readonly TicketComment[]>([
    [
      tkt1,
      [
        {
          id: 'tcmt_01' as TicketCommentId,
          ticket_id: tkt1,
          author: { kind: 'unit', node_id: N_SOURCE },
          body: 'Split into #2 (Shared interface) and #3 (GameCore slot table).',
          created_at: minutesAgo(now, 50),
        },
      ],
    ],
    [
      tkt2,
      [
        {
          id: 'tcmt_02' as TicketCommentId,
          ticket_id: tkt2,
          author: { kind: 'unit', node_id: N_SHARED },
          body: 'Header merged and verified by attribute mask unit tests.',
          created_at: minutesAgo(now, 15),
        },
      ],
    ],
    [
      tkt3,
      [
        {
          id: 'tcmt_03' as TicketCommentId,
          ticket_id: tkt3,
          author: { kind: 'unit', node_id: N_GAMECORE },
          body: 'Slot table implemented and all combat tests pass. Ready for review.',
          created_at: minutesAgo(now, 4),
        },
      ],
    ],
  ]);

  return {
    tree: {
      workspace: {
        id: WS_ID,
        name: 'AGame',
        repo_root: 'C:/Projects/AGame',
        emergency_brake_active: false,
        emergency_brake_reason: null,
      },
      nodes,
      unmanaged_dirs: [
        { rel_dir: 'Source/Tools', owner_node_id: N_SOURCE },
        { rel_dir: 'ThirdParty', owner_node_id: N_ROOT },
      ],
      topology_error: null,
    },
    initialNodeId: N_GAMECORE,
    messages,
    tickets,
    ticketComments,
    instructions: new Map([[N_ROOT, 'Ask me before a milestone date moves.']]),
    charters: new Map([
      [N_ROOT, '# AGame\n\nShip the milestone build. Decide what the game does; leave how to the units.'],
      [
        N_SOURCE,
        '# Source\n\nOwns everything under Source/. Splits work between Shared, GameCore and Rendering and keeps their interfaces consistent.',
      ],
      [N_SHARED, '# Shared\n\nOwns the interfaces other units build on. Changes here are announced to Source first.'],
      [
        N_GAMECORE,
        '# GameCore\n\nOwns combat, inventory and attributes.\n\n- Prefer one general mechanism over special cases.\n- Ask Source before changing anything under Source/Shared.',
      ],
      [N_RENDERING, '# Rendering\n\nOwns the frame: passes, materials and their performance budget.'],
    ]),
    transcripts: new Map([
      [
        N_ROOT,
        [
          '\x1b[90mclaude (AGame) >\x1b[0m Source reports a design choice for dual-wield.',
          'A third special case ships today; a slot table takes two days and removes all three.',
          '\x1b[38;5;214mWhich do you want?\x1b[0m',
        ],
      ],
      [
        N_SOURCE,
        [
          '\x1b[90mcodex (Source) >\x1b[0m Assigned the attribute interface to Shared and the bonus to GameCore.',
          '\x1b[38;5;114m[message from GameCore]\x1b[0m Add a third special case, or build a slot table first?',
          'Passed up to AGame with my view: build the table.',
        ],
      ],
      [
        N_SHARED,
        [
          '\x1b[90mclaude (Source/Shared) >\x1b[0m Drafting Public/IAttributeSet.h v2.',
          'ModifierMask widened to 64 bits; hand selector takes the top two.',
        ],
      ],
      [
        N_GAMECORE,
        [
          '\x1b[90magy (Source/GameCore) >\x1b[0m Reading Inventory/EquipSlot.cpp and Combat/DamagePipeline.cpp.',
          'Found two slot special cases already (lines 74 and 96).',
          '\x1b[38;5;114m[tell_superior]\x1b[0m Asked Source: third special case, or slot table first?',
          '\x1b[38;5;244mWaiting for the answer.\x1b[0m',
        ],
      ],
    ]),
  };
}
