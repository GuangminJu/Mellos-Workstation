import type { NodeId } from '../domain/identifiers';
import type { DependencyEdge, PulseColor, TreeNode, TreeSnapshot } from '../domain/topology';
import { computeSubtreePulseMap, indexTreeNodes } from './pulseTreeLayout';

export const TOPO_NODE_WIDTH = 178;
export const TOPO_NODE_HEIGHT = 82;
const HORIZONTAL_GAP = 20;
const VERTICAL_GAP = 84;
const CANVAS_PADDING = 36;

export interface TopologyNodeBox {
  readonly node: TreeNode;
  readonly x: number;
  readonly y: number;
  readonly width: number;
  readonly height: number;
  readonly depth: number;
  readonly effectivePulse: PulseColor;
  readonly bubbledRed: number;
  readonly bubbledYellow: number;
}

export interface StructuralEdge {
  readonly id: string;
  readonly fromId: NodeId;
  readonly toId: NodeId;
  readonly pathD: string;
  readonly pulse: PulseColor;
}

export interface CrossNodeArc {
  readonly id: string;
  readonly edge: DependencyEdge;
  readonly pathD: string;
  readonly labelX: number;
  readonly labelY: number;
  readonly heat: 'declared' | 'warm' | 'hot' | 'illegal';
}

export interface TopologyGraphLayout {
  readonly width: number;
  readonly height: number;
  readonly nodes: readonly TopologyNodeBox[];
  readonly structuralEdges: readonly StructuralEdge[];
  readonly crossEdges: readonly CrossNodeArc[];
}

export function computeTopologyLayout(snapshot: TreeSnapshot): TopologyGraphLayout {
  const byId = indexTreeNodes(snapshot.nodes);
  const pulseMap = computeSubtreePulseMap(snapshot);
  const subtreeLeaves = new Map<NodeId, number>();

  function measure(nodeId: NodeId, seen: Set<NodeId>): number {
    const existing = subtreeLeaves.get(nodeId);
    if (existing !== undefined) return existing;
    const node = byId.get(nodeId);
    if (!node || seen.has(nodeId)) return 1;
    seen.add(nodeId);
    const validChildren = node.children.filter((cid) => byId.has(cid));
    if (validChildren.length === 0) {
      subtreeLeaves.set(nodeId, 1);
      seen.delete(nodeId);
      return 1;
    }
    let total = 0;
    for (const cid of validChildren) {
      total += measure(cid, seen);
    }
    subtreeLeaves.set(nodeId, Math.max(1, total));
    seen.delete(nodeId);
    return Math.max(1, total);
  }

  measure(snapshot.root_node_id, new Set<NodeId>());

  const boxes = new Map<NodeId, TopologyNodeBox>();
  const unitSlot = TOPO_NODE_WIDTH + HORIZONTAL_GAP;
  let maxX = 0;
  let maxY = 0;

  function place(nodeId: NodeId, depth: number, startSlot: number, seen: Set<NodeId>): void {
    const node = byId.get(nodeId);
    if (!node || seen.has(nodeId)) return;
    seen.add(nodeId);

    const span = subtreeLeaves.get(nodeId) ?? 1;
    const centerSlot = startSlot + (span - 1) / 2;
    const x = CANVAS_PADDING + centerSlot * unitSlot;
    const y = CANVAS_PADDING + depth * (TOPO_NODE_HEIGHT + VERTICAL_GAP);
    const metrics = pulseMap.get(nodeId);

    boxes.set(nodeId, {
      node,
      x,
      y,
      width: TOPO_NODE_WIDTH,
      height: TOPO_NODE_HEIGHT,
      depth,
      effectivePulse: metrics?.effectivePulse ?? node.effective_pulse,
      bubbledRed: metrics?.descendantRedCount ?? node.bubbled_red_count,
      bubbledYellow: metrics?.descendantYellowCount ?? node.bubbled_yellow_count,
    });

    maxX = Math.max(maxX, x + TOPO_NODE_WIDTH);
    maxY = Math.max(maxY, y + TOPO_NODE_HEIGHT);

    let cursor = startSlot;
    for (const cid of node.children) {
      if (!byId.has(cid)) continue;
      const childSpan = subtreeLeaves.get(cid) ?? 1;
      place(cid, depth + 1, cursor, seen);
      cursor += childSpan;
    }
    seen.delete(nodeId);
  }

  place(snapshot.root_node_id, 0, 0, new Set<NodeId>());

  const structuralEdges: StructuralEdge[] = [];
  for (const box of boxes.values()) {
    for (const cid of box.node.children) {
      const childBox = boxes.get(cid);
      if (!childBox) continue;
      const sx = box.x + box.width / 2;
      const sy = box.y + box.height;
      const tx = childBox.x + childBox.width / 2;
      const ty = childBox.y;
      const midY = sy + (ty - sy) * 0.5;
      const pathD = `M ${sx} ${sy} C ${sx} ${midY}, ${tx} ${midY}, ${tx} ${ty}`;
      structuralEdges.push({
        id: `struct:${box.node.id}->${childBox.node.id}`,
        fromId: box.node.id,
        toId: childBox.node.id,
        pathD,
        pulse: childBox.effectivePulse,
      });
    }
  }

  const crossEdges: CrossNodeArc[] = [];
  snapshot.dependency_edges.forEach((edge, idx) => {
    const fromBox = boxes.get(edge.from_node);
    const toBox = boxes.get(edge.to_node);
    if (!fromBox || !toBox) return;

    const sx = fromBox.x + fromBox.width / 2;
    const sy = fromBox.y + fromBox.height / 2;
    const tx = toBox.x + toBox.width / 2;
    const ty = toBox.y + toBox.height / 2;

    const sameRow = Math.abs(fromBox.y - toBox.y) < 10;
    const arcLift = sameRow ? 66 + (idx % 3) * 34 : 38 + (idx % 2) * 20;
    const midX = (sx + tx) / 2;
    const controlY = sameRow
      ? Math.max(fromBox.y + fromBox.height, toBox.y + toBox.height) + arcLift
      : Math.min(sy, ty) - arcLift;

    const startY = sameRow ? fromBox.y + fromBox.height : sy;
    const endY = sameRow ? toBox.y + toBox.height : ty;

    const pathD = `M ${sx} ${startY} Q ${midX} ${controlY}, ${tx} ${endY}`;
    const labelX = midX;
    const labelY = 0.25 * startY + 0.5 * controlY + 0.25 * endY + (sameRow ? 14 : -10);

    let heat: CrossNodeArc['heat'] = 'declared';
    if (edge.illegal) {
      heat = 'illegal';
    } else if (edge.active_order_count >= 2) {
      heat = 'hot';
    } else if (edge.active_order_count === 1) {
      heat = 'warm';
    }

    crossEdges.push({
      id: `dep:${edge.from_node}->${edge.to_node}:${idx}`,
      edge,
      pathD,
      labelX,
      labelY,
      heat,
    });

    maxY = Math.max(maxY, controlY + 26);
  });

  return {
    width: Math.max(920, maxX + CANVAS_PADDING),
    height: Math.max(540, maxY + CANVAS_PADDING),
    nodes: Array.from(boxes.values()),
    structuralEdges,
    crossEdges,
  };
}
