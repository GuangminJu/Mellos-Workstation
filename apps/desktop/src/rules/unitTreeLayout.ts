import { type UnitNode, type UnitTree, type UnmanagedDir } from '../domain/tree';
import type { WorkspaceDocFile } from '../domain/translation';

export type UnitTreeRow =
  | {
      readonly kind: 'unit';
      readonly relDir: string;
      readonly node: UnitNode;
      /** The name of the unit's directory; empty for the root unit. */
      readonly name: string;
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
    }
  | {
      readonly kind: 'doc';
      readonly relPath: string;
      readonly name: string;
      readonly depth: number;
      readonly sizeBytes: number;
    };

/** `units` shows only the units, each under its superior; `directories` shows every directory. */
export type UnitTreeMode = 'units' | 'directories';

export const UNIT_TREE_MODES: readonly UnitTreeMode[] = ['units', 'directories'];

/**
 * Which directories are open before any is toggled: `units-open` opens each unit and each folder
 * with a unit somewhere inside it; `all-closed` leaves only the root open.
 */
export type FoldRule = 'units-open' | 'all-open' | 'all-closed';

export interface TreeFolding {
  readonly rule: FoldRule;
  /** The directories whose state is the opposite of what `rule` gives them. */
  readonly toggled: ReadonlySet<string>;
}

export function foldedBy(rule: FoldRule): TreeFolding {
  return { rule, toggled: new Set() };
}

export function withToggledDir(folding: TreeFolding, relDir: string): TreeFolding {
  const toggled = new Set(folding.toggled);
  if (!toggled.delete(relDir)) toggled.add(relDir);
  return { rule: folding.rule, toggled };
}

export function directoryName(path: string): string {
  return path.split(/[\\/]/).filter(Boolean).pop() ?? path;
}

function parentDirectory(relDir: string): string {
  const cut = relDir.lastIndexOf('/');
  return cut < 0 ? '' : relDir.slice(0, cut);
}

type Directory =
  | { readonly kind: 'unit'; readonly relDir: string; readonly node: UnitNode }
  | { readonly kind: 'folder'; readonly relDir: string; readonly dir: UnmanagedDir };

/**
 * The rows of the tree. In `directories` mode they are the directories as they lie on disk: each
 * under its parent directory, whether it is a unit or a plain folder, with project Markdown docs
 * listed under their directory when provided. In `units` mode they are the units alone, each under
 * the nearest unit above its directory.
 */
export function flattenUnitTree(
  tree: UnitTree,
  folding: TreeFolding,
  mode: UnitTreeMode,
  docs: readonly WorkspaceDocFile[] = [],
): readonly UnitTreeRow[] {
  const standardNodes = tree.nodes.filter((node) => node.role !== 'auditor');
  const auditorNodes = tree.nodes.filter((node) => node.role === 'auditor');
  const units: Directory[] = standardNodes.map((node) => ({
    kind: 'unit' as const,
    relDir: node.rel_dir,
    node,
  }));
  const directories: Directory[] =
    mode === 'units'
      ? units
      : [
          ...units,
          ...tree.unmanaged_dirs.map((dir) => ({
            kind: 'folder' as const,
            relDir: dir.rel_dir,
            dir,
          })),
        ];
  const shown = new Set(directories.map((directory) => directory.relDir));
  const parentRow = (relDir: string): string => {
    let above = parentDirectory(relDir);
    while (above !== '' && !shown.has(above)) above = parentDirectory(above);
    return above;
  };
  const childrenOf = new Map<string, Directory[]>();
  const holdsUnit = new Set<string>();
  for (const directory of directories) {
    if (directory.relDir === '') continue;
    const parent = parentRow(directory.relDir);
    childrenOf.set(parent, [...(childrenOf.get(parent) ?? []), directory]);
    if (directory.kind === 'unit') {
      for (let above = parent; above !== ''; above = parentDirectory(above)) holdsUnit.add(above);
    }
  }

  const docsOf = new Map<string, WorkspaceDocFile[]>();
  if (mode === 'directories' && docs.length > 0) {
    for (const file of docs) {
      const normalized = file.rel_path.replace(/\\/g, '/');
      const dir = parentDirectory(normalized);
      const ownerDir = dir === '' || shown.has(dir) ? dir : parentRow(dir);
      docsOf.set(ownerDir, [...(docsOf.get(ownerDir) ?? []), file]);
    }
  }

  const rows: UnitTreeRow[] = [];
  function walk(directory: Directory, depth: number): void {
    const children = [...(childrenOf.get(directory.relDir) ?? [])].sort((a, b) =>
      a.relDir.localeCompare(b.relDir),
    );
    const dirDocs = [...(docsOf.get(directory.relDir) ?? [])].sort((a, b) =>
      a.rel_path.localeCompare(b.rel_path),
    );
    const hasChildren = children.length > 0 || dirDocs.length > 0;
    const openByRule: Record<FoldRule, boolean> = {
      'units-open': directory.kind === 'unit' || holdsUnit.has(directory.relDir),
      'all-open': true,
      'all-closed': directory.relDir === '',
    };
    const isOpen = openByRule[folding.rule] !== folding.toggled.has(directory.relDir);
    const shared = {
      relDir: directory.relDir,
      name: directoryName(directory.relDir),
      depth,
      hasChildren,
      isOpen,
    };
    rows.push(
      directory.kind === 'unit'
        ? { kind: 'unit', node: directory.node, ...shared }
        : { kind: 'folder', dir: directory.dir, ...shared },
    );
    if (!isOpen) return;
    for (const child of children) walk(child, depth + 1);
    for (const doc of dirDocs) {
      rows.push({
        kind: 'doc',
        relPath: doc.rel_path,
        name: directoryName(doc.rel_path),
        depth: depth + 1,
        sizeBytes: doc.size_bytes,
      });
    }
  }

  const root = directories.find((directory) => directory.relDir === '');
  if (root) walk(root, 0);
  for (const auditor of auditorNodes) {
    rows.push({
      kind: 'unit',
      relDir: auditor.rel_dir,
      node: auditor,
      name: auditor.display_name,
      depth: 0,
      hasChildren: false,
      isOpen: false,
    });
  }
  return rows;
}
