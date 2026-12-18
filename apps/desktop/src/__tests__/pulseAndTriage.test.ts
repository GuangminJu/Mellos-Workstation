import { describe, expect, it } from 'vitest';
import type { BuildRunId, IsoTimestamp, NodeId, WorkspaceId } from '../domain/identifiers';
import { createPreviewWorkstationBundle } from '../preview/previewWorkstationData';
import { flattenPulseTree } from '../rules/pulseTreeLayout';
import { computeTopologyLayout } from '../rules/topologyGraph';
import { deriveTriageQueue } from '../rules/triageDerivation';
import { projectServerEvent } from '../state/workstationState';

describe('Pure UI Derivation Core (Pulse Bubbling, Topology, Triage)', () => {
  it('bubbles child Red and Yellow badges onto collapsed parent rows', () => {
    const bundle = createPreviewWorkstationBundle();
    const tree = bundle.state.tree!;
    const collapsed = new Set<NodeId>(['source' as NodeId]);

    const rows = flattenPulseTree(tree, collapsed);
    const sourceRow = rows.find((row) => row.kind === 'managed' && row.node.id === 'source');

    expect(sourceRow).toBeDefined();
    if (!sourceRow || sourceRow.kind !== 'managed') return;
    expect(sourceRow.isCollapsed).toBe(true);
    expect(sourceRow.node.effective_pulse).toBe('red');
    expect(sourceRow.bubbledRed).toBeGreaterThanOrEqual(1);
    expect(sourceRow.bubbledYellow).toBeGreaterThanOrEqual(1);
    // Children under collapsed Source should not appear in flat rows.
    expect(rows.some((row) => row.kind === 'managed' && row.node.id === 'source/game-core')).toBe(
      false,
    );
  });

  it('derives War Room BOSS queue with Red conflict, Delete Approval, Waiver, and Sandbox Alarm', () => {
    const bundle = createPreviewWorkstationBundle();
    const s = bundle.state;
    const triage = deriveTriageQueue({
      nodes: s.tree!.nodes,
      thoughts: s.thoughts,
      deleteApprovals: s.deleteApprovals,
      waivers: s.waivers,
      dependencyEdges: s.tree!.dependency_edges,
      diffGatesByNode: s.diffGateByNode,
      metrics: s.metrics,
    });

    expect(triage.countsByCategory.red_alert).toBe(1);
    expect(triage.countsByCategory.yellow_review).toBe(1);
    expect(triage.countsByCategory.delete_approval).toBe(1);
    expect(triage.countsByCategory.waiver).toBe(1);
    expect(triage.countsByCategory.gate_alarm).toBe(1);
    expect(triage.totalPendingCount).toBe(5);
    expect(triage.totalOpenCount).toBe(6);
  });

  it('preserves existing build error counts when streaming BuildOutput chunks have empty diagnostics', () => {
    const bundle = createPreviewWorkstationBundle();
    const initial = bundle.state;
    const existingRun = initial.latestBuildRun!;
    expect(existingRun.self_error_count).toBe(1);
    expect(existingRun.cross_node_error_count).toBe(1);

    const updated = projectServerEvent(initial, {
      seq: 99,
      timestamp: '2026-12-19T03:12:00Z' as IsoTimestamp,
      workspace_id: initial.activeWorkspaceId as WorkspaceId,
      event: {
        type: 'BuildOutput',
        run_id: existingRun.run_id as BuildRunId,
        status: 'running',
        chunk: 'Compiling Combat/Rules.cpp...\n',
        diagnostics: [],
      },
    });

    expect(updated.latestBuildRun?.diagnostics.length).toBe(2);
    expect(updated.latestBuildRun?.self_error_count).toBe(1);
    expect(updated.latestBuildRun?.cross_node_error_count).toBe(1);
  });

  it('lays out Topology org nodes cleanly and highlights illegal sandbox dependency red', () => {
    const bundle = createPreviewWorkstationBundle();
    const layout = computeTopologyLayout(bundle.state.tree!);

    expect(layout.nodes.length).toBe(bundle.state.tree!.nodes.length);
    const illegalArc = layout.crossEdges.find((arc) => arc.heat === 'illegal');
    expect(illegalArc).toBeDefined();
    expect(illegalArc?.edge.from_node).toBe('source/rendering');
    expect(illegalArc?.edge.to_node).toBe('source/experiments');
  });
});
