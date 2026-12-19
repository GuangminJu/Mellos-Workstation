import { type UnitNode, type UnitTree, type UnmanagedDir } from '../domain/tree';

export type UnitTreeRow =
  | {
      readonly kind: 'unit';
      readonly relDir: string;
      readonly node: UnitNode;
      readonly depth: number;
      readonly hasChildren: boolean;
      readonly isOpen: boolean;
    }
  | {
      readonly kind: 'folder';
      readonly relDir: string;
      readonly dir: UnmanagedDir;
      readonly name: string;
      readonly depth: number;
      readonly hasChildren: boolean;
      readonly isOpen: boolean;
    };

export function directoryName(relDir: string): string {
  return relDir.split('/').filter(Boolean).pop() ?? relDir;
}

function parentDirectory(relDir: string): string {
  const cut = relDir.lastIndexOf('/');
  return cut < 0 ? '' : relDir.slice(0, cut);
}

type Directory =
  | { readonly kind: 'unit'; readonly relDir: string; readonly node: UnitNode }
  | { readonly kind: 'folder'; readonly relDir: string; readonly dir: UnmanagedDir };

/**
 * The rows of the tree as the directories lie on disk: each directory under its parent directory,
 * whether it is a unit or a plain folder. A unit, and a folder with a unit somewhere inside it,
 * is open unless toggled; any other folder is closed unless toggled.
 */
export function flattenUnitTree(
  tree: UnitTree,
  toggledDirs: ReadonlySet<string>,
): readonly UnitTreeRow[] {
  const directories: Directory[] = [
    ...tree.nodes.map((node) => ({ kind: 'unit' as const, relDir: node.rel_dir, node })),
    ...tree.unmanaged_dirs.map((dir) => ({ kind: 'folder' as const, relDir: dir.rel_dir, dir })),
  ];
  const childrenOf = new Map<string, Directory[]>();
  const holdsUnit = new Set<string>();
  for (const directory of directories) {
    if (directory.relDir === '') continue;
    const parent = parentDirectory(directory.relDir);
    childrenOf.set(parent, [...(childrenOf.get(parent) ?? []), directory]);
    if (directory.kind === 'unit') {
      for (let above = parent; above !== ''; above = parentDirectory(above)) holdsUnit.add(above);
    }
  }

  const rows: UnitTreeRow[] = [];
  function walk(directory: Directory, depth: number): void {
    const children = [...(childrenOf.get(directory.relDir) ?? [])].sort((a, b) =>
      a.relDir.localeCompare(b.relDir),
    );
    const openByDefault = directory.kind === 'unit' || holdsUnit.has(directory.relDir);
    const isOpen = openByDefault !== toggledDirs.has(directory.relDir);
    const shared = { relDir: directory.relDir, depth, hasChildren: children.length > 0, isOpen };
    rows.push(
      directory.kind === 'unit'
        ? { kind: 'unit', node: directory.node, ...shared }
        : { kind: 'folder', dir: directory.dir, name: directoryName(directory.relDir), ...shared },
    );
    if (!isOpen) return;
    for (const child of children) walk(child, depth + 1);
  }

  const root = directories.find((directory) => directory.relDir === '');
  if (root) walk(root, 0);
  return rows;
}
