import type { NodeId } from '../domain/identifiers';
import type { PulseColor, TreeNode, TreeSnapshot, UnmanagedDir } from '../domain/topology';

export interface PulseMetrics {
  readonly effectivePulse: PulseColor;
  readonly descendantRedCount: number;
  readonly descendantYellowCount: number;
}

export interface ManagedTreeRow {
  readonly kind: 'managed';
  readonly node: TreeNode;
  readonly depth: number;
  readonly hasChildren: boolean;
  readonly isCollapsed: boolean;
  readonly isLastSibling: boolean;
  readonly railColors: readonly (PulseColor | null)[];
  readonly elbowColor: PulseColor;
  readonly bubbledRed: number;
  readonly bubbledYellow: number;
}

export interface UnmanagedTreeRow {
  readonly kind: 'unmanaged';
  readonly dir: UnmanagedDir;
  readonly displayName: string;
  readonly depth: number;
  readonly isLastSibling: boolean;
  readonly railColors: readonly (PulseColor | null)[];
  readonly elbowColor: PulseColor;
}

export type PulseTreeRow = ManagedTreeRow | UnmanagedTreeRow;

function pulseSeverity(color: PulseColor): number {
  switch (color) {
    case 'red':
      return 2;
    case 'yellow':
      return 1;
    case 'green':
      return 0;
  }
}

export function worsePulse(a: PulseColor, b: PulseColor): PulseColor {
  return pulseSeverity(a) >= pulseSeverity(b) ? a : b;
}

export function indexTreeNodes(nodes: readonly TreeNode[]): ReadonlyMap<NodeId, TreeNode> {
  const map = new Map<NodeId, TreeNode>();
  for (const node of nodes) {
    map.set(node.id, node);
  }
  return map;
}

export function computeSubtreePulseMap(
  snapshot: TreeSnapshot,
): ReadonlyMap<NodeId, PulseMetrics> {
  const byId = indexTreeNodes(snapshot.nodes);
  const cache = new Map<NodeId, PulseMetrics>();

  function visit(nodeId: NodeId, visiting: Set<NodeId>): PulseMetrics {
    const cached = cache.get(nodeId);
    if (cached) return cached;
    const node = byId.get(nodeId);
    if (!node || visiting.has(nodeId)) {
      return { effectivePulse: 'green', descendantRedCount: 0, descendantYellowCount: 0 };
    }
    visiting.add(nodeId);

    let effective = worsePulse(node.own_pulse, node.effective_pulse);
    let redCount = node.own_pulse === 'red' ? 1 : 0;
    let yellowCount = node.own_pulse === 'yellow' ? 1 : 0;

    for (const childId of node.children) {
      const childMetrics = visit(childId, visiting);
      effective = worsePulse(effective, childMetrics.effectivePulse);
      redCount += childMetrics.descendantRedCount;
      yellowCount += childMetrics.descendantYellowCount;
    }

    const metrics: PulseMetrics = {
      effectivePulse: effective,
      descendantRedCount: Math.max(redCount, node.bubbled_red_count),
      descendantYellowCount: Math.max(yellowCount, node.bubbled_yellow_count),
    };
    cache.set(nodeId, metrics);
    visiting.delete(nodeId);
    return metrics;
  }

  for (const node of snapshot.nodes) {
    visit(node.id, new Set<NodeId>());
  }
  return cache;
}

function basenameOfRelDir(relDir: string): string {
  const parts = relDir.split('/').filter((segment) => segment.length > 0);
  return parts[parts.length - 1] ?? relDir;
}

export function flattenPulseTree(
  snapshot: TreeSnapshot,
  collapsedIds: ReadonlySet<NodeId>,
): readonly PulseTreeRow[] {
  const byId = indexTreeNodes(snapshot.nodes);
  const pulseMap = computeSubtreePulseMap(snapshot);
  const unmanagedByOwner = new Map<NodeId, UnmanagedDir[]>();

  for (const dir of snapshot.unmanaged_dirs) {
    const list = unmanagedByOwner.get(dir.owner_node_id) ?? [];
    list.push(dir);
    unmanagedByOwner.set(dir.owner_node_id, list);
  }

  const rows: PulseTreeRow[] = [];

  function walk(
    nodeId: NodeId,
    depth: number,
    isLastSibling: boolean,
    parentRails: readonly (PulseColor | null)[],
  ): void {
    const node = byId.get(nodeId);
    if (!node) return;

    const metrics = pulseMap.get(nodeId) ?? {
      effectivePulse: node.effective_pulse,
      descendantRedCount: node.bubbled_red_count,
      descendantYellowCount: node.bubbled_yellow_count,
    };

    const managedChildren = node.children.filter((cid) => byId.has(cid));
    const unmanagedChildren = unmanagedByOwner.get(node.id) ?? [];
    const totalChildren = managedChildren.length + unmanagedChildren.length;
    const isCollapsed = collapsedIds.has(node.id);

    rows.push({
      kind: 'managed',
      node: {
        ...node,
        effective_pulse: metrics.effectivePulse,
        bubbled_red_count: metrics.descendantRedCount,
        bubbled_yellow_count: metrics.descendantYellowCount,
      },
      depth,
      hasChildren: totalChildren > 0,
      isCollapsed,
      isLastSibling,
      railColors: parentRails,
      elbowColor: metrics.effectivePulse,
      bubbledRed: metrics.descendantRedCount,
      bubbledYellow: metrics.descendantYellowCount,
    });

    if (isCollapsed || totalChildren === 0) {
      return;
    }

    const childCount = managedChildren.length + unmanagedChildren.length;
    for (let i = 0; i < managedChildren.length; i += 1) {
      const childId = managedChildren[i];
      if (!childId) continue;
      const isLast = i === childCount - 1;
      const remainingPulse = computeRemainingPulse(
        managedChildren.slice(i + 1),
        pulseMap,
        isLast ? null : metrics.effectivePulse,
      );
      const nextRails = [...parentRails, isLast ? null : remainingPulse];
      walk(childId, depth + 1, isLast, nextRails);
    }

    for (let j = 0; j < unmanagedChildren.length; j += 1) {
      const dir = unmanagedChildren[j];
      if (!dir) continue;
      const index = managedChildren.length + j;
      const isLast = index === childCount - 1;
      const nextRails = [...parentRails, isLast ? null : 'green' as PulseColor];
      rows.push({
        kind: 'unmanaged',
        dir,
        displayName: basenameOfRelDir(dir.rel_dir),
        depth: depth + 1,
        isLastSibling: isLast,
        railColors: nextRails,
        elbowColor: 'green',
      });
    }
  }

  walk(snapshot.root_node_id, 0, true, []);
  return rows;
}

function computeRemainingPulse(
  remainingChildIds: readonly NodeId[],
  pulseMap: ReadonlyMap<NodeId, PulseMetrics>,
  fallback: PulseColor | null,
): PulseColor {
  let worst: PulseColor = 'green';
  for (const childId of remainingChildIds) {
    const m = pulseMap.get(childId);
    if (m) {
      worst = worsePulse(worst, m.effectivePulse);
    }
  }
  if (remainingChildIds.length === 0 && fallback) {
    return fallback;
  }
  return worst;
}
