import { describe, expect, it } from 'vitest';
import type { ServerEvent } from '../domain/events';
import type { IsoTimestamp, MessageId, NodeId, WorkspaceId } from '../domain/identifiers';
import type { UnitMessage } from '../domain/message';
import {
  auditorUnit,
  countWorkingDescendantsByUnit,
  isUnitRunning,
  resolveTreeUnitDisplayState,
  rootUnit,
  type TreeSnapshot,
  type UnitNode,
} from '../domain/tree';
import { flattenUnitTree, foldedBy, withToggledDir } from '../rules/unitTreeLayout';
import {
  INITIAL_WORKSTATION_STATE,
  projectServerEvent,
  selectUnit,
  showMessages,
  showTree,
  type WorkstationState,
} from '../state/workstationState';

const WS = 'ws_1' as WorkspaceId;
const ROOT = '.' as NodeId;
const SOURCE = 'source' as NodeId;
const CORE = 'source/core' as NodeId;

function unit(
  id: NodeId,
  parent: NodeId | null,
  children: readonly NodeId[],
  role: UnitNode['role'] = 'standard',
): UnitNode {
  return {
    id,
    parent_id: parent,
    children,
    rel_dir: role === 'auditor' ? '.mellos/auditor' : id === ROOT ? '' : id,
    display_name: id,
    role,
    listed_in_codex_app: false,
    agent: 'claude',
    model: null,
    runtime_state: 'Dormant',
    status_summary: null,
    status_at: null,
    active_pty_id: null,
    awaiting_boss_key: false,
    queued_terminal_messages: 0,
    session_id: null,
  };
}

const TREE: TreeSnapshot = {
  workspace: {
    id: WS,
    name: 'GTA7',
    repo_root: 'C:/GTA7',
    emergency_brake_active: false,
    emergency_brake_reason: null,
  },
  nodes: [unit(ROOT, null, [SOURCE]), unit(SOURCE, ROOT, [CORE]), unit(CORE, SOURCE, [])],
  unmanaged_dirs: [{ rel_dir: 'source/tools', owner_node_id: SOURCE }],
  topology_error: null,
};

function message(id: string, from: NodeId, to: NodeId, minute: number): UnitMessage {
  return {
    id: id as MessageId,
    from_node: from,
    to_node: to,
    direction: 'up',
    body: id,
    created_at: `2026-12-19T08:${String(minute).padStart(2, '0')}:00Z` as IsoTimestamp,
  };
}

function opened(selected: NodeId): WorkstationState {
  return showTree({ ...INITIAL_WORKSTATION_STATE, activeWorkspaceId: WS }, TREE, selected);
}

function apply(state: WorkstationState, event: ServerEvent, workspaceId = WS): WorkstationState {
  return projectServerEvent(state, { workspace_id: workspaceId, event });
}

describe('workstation state', () => {
  it('applies a runtime change to its unit and leaves the fields it does not carry', () => {
    const working = apply(opened(CORE), {
      type: 'NodeRuntimeChanged',
      node_id: CORE,
      patch: { runtime_state: 'Working', status_summary: 'Reading the damage pipeline' },
    });
    const core = working.tree?.nodes.find((node) => node.id === CORE);
    expect(core?.runtime_state).toBe('Working');
    expect(core?.status_summary).toBe('Reading the damage pipeline');
    expect(core?.agent).toBe('claude');
    expect(working.tree?.nodes.find((node) => node.id === SOURCE)?.runtime_state).toBe('Dormant');
  });

  it('keeps the selected unit\u2019s messages newest first, once each, across fetch and live events', () => {
    const live = apply(opened(CORE), { type: 'MessageSent', message: message('m3', CORE, SOURCE, 3) });
    const fetched = showMessages(live, CORE, [
      message('m3', CORE, SOURCE, 3),
      message('m1', SOURCE, CORE, 1),
    ]);
    const later = apply(fetched, { type: 'MessageSent', message: message('m4', SOURCE, CORE, 4) });
    expect(later.selectedMessages.map((entry) => entry.id)).toEqual(['m4', 'm3', 'm1']);

    const elsewhere = apply(later, { type: 'MessageSent', message: message('m5', SOURCE, ROOT, 5) });
    expect(elsewhere.selectedMessages).toBe(later.selectedMessages);

    const stale = showMessages(selectUnit(later, SOURCE), CORE, [message('m0', CORE, SOURCE, 0)]);
    expect(stale.selectedMessages).toEqual([]);
  });

  it('moves the selection to the root when a tree update removes the selected unit', () => {
    const { workspace: _workspace, ...tree } = TREE;
    const pruned = apply(opened(CORE), {
      type: 'TreeUpdated',
      tree: { ...tree, nodes: [unit(ROOT, null, [SOURCE]), unit(SOURCE, ROOT, [])] },
    });
    expect(pruned.selectedNodeId).toBe(ROOT);
    expect(pruned.tree?.workspace.name).toBe('GTA7');

    const kept = apply(opened(SOURCE), { type: 'TreeUpdated', tree });
    expect(kept.selectedNodeId).toBe(SOURCE);
  });

  it('ignores an emergency stop of another workspace', () => {
    const other = 'ws_2' as WorkspaceId;
    const stop: ServerEvent = { type: 'EmergencyBrakeChanged', active: true, reason: null };
    expect(apply(opened(ROOT), stop, other).tree?.workspace.emergency_brake_active).toBe(false);
    expect(apply(opened(ROOT), stop).tree?.workspace.emergency_brake_active).toBe(true);
  });
});

describe('unit tree rows', () => {
  it('lays directories out as they lie on disk, with plain folders closed until opened', () => {
    const tree = {
      ...TREE,
      unmanaged_dirs: [
        { rel_dir: 'docs', owner_node_id: ROOT },
        { rel_dir: 'docs/img', owner_node_id: ROOT },
        { rel_dir: 'source/tools', owner_node_id: SOURCE },
        { rel_dir: 'source/tools/scripts', owner_node_id: SOURCE },
      ],
    };
    const describeRow = (row: ReturnType<typeof flattenUnitTree>[number]) =>
      row.kind === 'unit' ? `${row.depth}:${row.node.id}` : `${row.depth}:[${row.name}]`;
    const untouched = foldedBy('units-open');
    expect(flattenUnitTree(tree, untouched, 'units').map(describeRow)).toEqual([
      '0:.',
      '1:source',
      '2:source/core',
    ]);
    expect(flattenUnitTree(tree, untouched, 'directories').map(describeRow)).toEqual([
      '0:.',
      '1:[docs]',
      '1:source',
      '2:source/core',
      '2:[tools]',
    ]);
    expect(
      flattenUnitTree(
        tree,
        withToggledDir(withToggledDir(untouched, 'source/tools'), 'source'),
        'directories',
      ).map(describeRow),
    ).toEqual([
      '0:.',
      '1:[docs]',
      '1:source',
    ]);
    expect(flattenUnitTree(tree, withToggledDir(untouched, 'docs'), 'directories').map(describeRow)).toContain(
      '2:[img]',
    );
  });

  it('opens every directory at once, or closes all but the root, until one is toggled', () => {
    const tree = {
      ...TREE,
      unmanaged_dirs: [
        { rel_dir: 'docs', owner_node_id: ROOT },
        { rel_dir: 'docs/img', owner_node_id: ROOT },
      ],
    };
    const dirs = (folding: Parameters<typeof flattenUnitTree>[1]) =>
      flattenUnitTree(tree, folding, 'directories').map((row) =>
        row.kind === 'doc' ? row.relPath : row.relDir,
      );

    expect(dirs(foldedBy('all-open'))).toEqual(['', 'docs', 'docs/img', 'source', 'source/core']);
    expect(dirs(foldedBy('all-closed'))).toEqual(['', 'docs', 'source']);
    expect(dirs(withToggledDir(foldedBy('all-closed'), 'source'))).toEqual(['', 'docs', 'source', 'source/core']);
  });

  it('names each unit row by the directory the unit is responsible for', () => {
    const names = flattenUnitTree(TREE, foldedBy('units-open'), 'units').map((row) => row.name);
    expect(names).toEqual(['', 'source', 'core']);
  });

  it('identifies whether a unit is running for agent-switch confirmation', () => {
    const dormant = unit(CORE, SOURCE, []);
    expect(isUnitRunning(dormant)).toBe(false);
    expect(isUnitRunning({ ...dormant, runtime_state: 'Crashed' })).toBe(false);
    expect(isUnitRunning({ ...dormant, runtime_state: 'Working' })).toBe(true);
    expect(isUnitRunning({ ...dormant, runtime_state: 'Waiting' })).toBe(true);
    expect(isUnitRunning({ ...dormant, active_pty_id: 'pty_1' as UnitNode['active_pty_id'] })).toBe(true);
  });

  it('counts working descendants across all depths and resolves left-tree display status', () => {
    const deepWorkingTree: TreeSnapshot = {
      ...TREE,
      nodes: [
        { ...unit(ROOT, null, [SOURCE]), runtime_state: 'Waiting' },
        { ...unit(SOURCE, ROOT, [CORE]), runtime_state: 'Dormant' },
        { ...unit(CORE, SOURCE, []), runtime_state: 'Working' },
      ],
    };

    const counts = countWorkingDescendantsByUnit(deepWorkingTree);
    expect(counts.get(ROOT)).toBe(1);
    expect(counts.get(SOURCE)).toBe(1);
    expect(counts.get(CORE)).toBeUndefined();

    expect(resolveTreeUnitDisplayState('Waiting', 1)).toBe('SubordinatesWorking');
    expect(resolveTreeUnitDisplayState('Dormant', 1)).toBe('SubordinatesWorking');
    expect(resolveTreeUnitDisplayState('Working', 2)).toBe('Working');
    expect(resolveTreeUnitDisplayState('Blocked', 1)).toBe('Blocked');
    expect(resolveTreeUnitDisplayState('Failed', 1)).toBe('Failed');
    expect(resolveTreeUnitDisplayState('Crashed', 1)).toBe('Crashed');
    expect(resolveTreeUnitDisplayState('Waiting', 0)).toBe('Waiting');
    expect(resolveTreeUnitDisplayState('Dormant', 0)).toBe('Dormant');

    const multiWorkingTree: TreeSnapshot = {
      ...TREE,
      nodes: [
        { ...unit(ROOT, null, [SOURCE]), runtime_state: 'Waiting' },
        { ...unit(SOURCE, ROOT, [CORE]), runtime_state: 'Working' },
        { ...unit(CORE, SOURCE, []), runtime_state: 'Working' },
      ],
    };
    const multiCounts = countWorkingDescendantsByUnit(multiWorkingTree);
    expect(multiCounts.get(ROOT)).toBe(2);
    expect(multiCounts.get(SOURCE)).toBe(1);
  });

  it('keeps the auditor outside rootUnit and renders it as a top-level standalone row', () => {
    const AUDITOR = 'auditor' as NodeId;
    const withAuditor: TreeSnapshot = {
      ...TREE,
      nodes: [unit(AUDITOR, null, [], 'auditor'), ...TREE.nodes],
    };
    expect(rootUnit(withAuditor)?.id).toBe(ROOT);
    expect(auditorUnit(withAuditor)?.id).toBe(AUDITOR);

    const describeRow = (row: ReturnType<typeof flattenUnitTree>[number]) =>
      row.kind === 'unit' ? `${row.depth}:${row.node.id}` : `${row.depth}:[${row.name}]`;
    expect(flattenUnitTree(withAuditor, foldedBy('units-open'), 'units').map(describeRow)).toEqual([
      '0:.',
      '1:source',
      '2:source/core',
      '0:auditor',
    ]);
    expect(
      flattenUnitTree(withAuditor, foldedBy('all-closed'), 'directories').map(describeRow),
    ).toEqual(['0:.', '1:source', '0:auditor']);
  });
});
