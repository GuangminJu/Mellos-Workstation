import type { NodeId } from '../domain/identifiers';
import { rootUnit, type UnitNode, type UnitTree, type UnmanagedDir } from '../domain/tree';

export type UnitTreeRow =
  | {
      readonly kind: 'unit';
      readonly node: UnitNode;
      readonly depth: number;
      readonly hasChildren: boolean;
      readonly isCollapsed: boolean;
    }
  | {
      readonly kind: 'unmanaged';
      readonly dir: UnmanagedDir;
      readonly name: string;
      readonly depth: number;
    };

export function directoryName(relDir: string): string {
  return relDir.split('/').filter(Boolean).pop() ?? relDir;
}

/** The rows of the tree from the root down: each unit, then its subordinate units, then its unmanaged directories. */
export function flattenUnitTree(
  tree: UnitTree,
  collapsedIds: ReadonlySet<NodeId>,
): readonly UnitTreeRow[] {
  const byId = new Map(tree.nodes.map((node) => [node.id, node]));
  const rows: UnitTreeRow[] = [];
  const visited = new Set<NodeId>();

  function walk(node: UnitNode, depth: number): void {
    if (visited.has(node.id)) return;
    visited.add(node.id);
    const subordinates = node.children.flatMap((id) => byId.get(id) ?? []);
    const unmanaged = tree.unmanaged_dirs.filter((dir) => dir.owner_node_id === node.id);
    const isCollapsed = collapsedIds.has(node.id);
    rows.push({
      kind: 'unit',
      node,
      depth,
      hasChildren: subordinates.length + unmanaged.length > 0,
      isCollapsed,
    });
    if (isCollapsed) return;
    for (const subordinate of subordinates) {
      walk(subordinate, depth + 1);
    }
    for (const dir of unmanaged) {
      rows.push({ kind: 'unmanaged', dir, name: directoryName(dir.rel_dir), depth: depth + 1 });
    }
  }

  const root = rootUnit(tree);
  if (root) walk(root, 0);
  return rows;
}
