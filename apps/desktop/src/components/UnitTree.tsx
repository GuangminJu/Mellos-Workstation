import { ChevronDown, ChevronRight, Folder, Plus } from 'lucide-react';
import type { MouseEvent } from 'react';
import type { NodeId } from '../domain/identifiers';
import type { UnitNode, UnitTree as UnitTreeData, UnmanagedDir } from '../domain/tree';
import { t } from '../i18n/translate';
import { flattenUnitTree, type UnitTreeMode } from '../rules/unitTreeLayout';
import { RuntimeDot, runtimeLabel } from './RuntimeBadge';

export interface UnitTreeProps {
  readonly tree: UnitTreeData | null;
  readonly selectedNodeId: NodeId | null;
  readonly mode: UnitTreeMode;
  readonly toggledDirs: ReadonlySet<string>;
  readonly onSelectNode: (nodeId: NodeId) => void;
  readonly onToggleDir: (relDir: string) => void;
  readonly onOpenUnitMenu: (event: MouseEvent, node: UnitNode) => void;
  readonly onMakeUnit: (dir: UnmanagedDir) => void;
}

const INDENT_STEP_PX = 16;
const ROW_INSET_PX = 8;

export function UnitTree(props: UnitTreeProps) {
  const { tree, selectedNodeId, mode, toggledDirs, onSelectNode, onToggleDir, onOpenUnitMenu, onMakeUnit } =
    props;

  if (!tree) {
    return (
      <div className="empty-state">
        <span>{t('No workspace is open.')}</span>
      </div>
    );
  }

  return (
    <div className="unit-tree" role="tree" aria-label={t('Units')}>
      {flattenUnitTree(tree, toggledDirs, mode).map((row) => {
        const paddingLeft = ROW_INSET_PX + row.depth * INDENT_STEP_PX;

        const chevron = (
          <button
            type="button"
            className="tree-chevron"
            disabled={!row.hasChildren}
            aria-label={row.isOpen ? t('Collapse') : t('Expand')}
            onClick={(event) => {
              event.stopPropagation();
              onToggleDir(row.relDir);
            }}
          >
            {row.hasChildren && (row.isOpen ? <ChevronDown size={13} /> : <ChevronRight size={13} />)}
          </button>
        );

        if (row.kind === 'folder') {
          return (
            <div
              key={`folder:${row.dir.rel_dir}`}
              className="tree-row folder"
              style={{ paddingLeft }}
              title={t('{path} belongs to no unit of its own', { path: row.dir.rel_dir })}
            >
              {chevron}
              <Folder size={13} />
              <span className="tree-name">{row.name}</span>
              <button type="button" className="btn sm" onClick={() => onMakeUnit(row.dir)}>
                <Plus size={11} />
                {t('Make unit')}
              </button>
            </div>
          );
        }

        const { node } = row;
        const state = runtimeLabel(node.runtime_state);
        return (
          <div
            key={node.id}
            role="treeitem"
            aria-selected={node.id === selectedNodeId}
            className={`tree-row unit ${node.runtime_state.toLowerCase()} ${node.id === selectedNodeId ? 'selected' : ''}`}
            style={{ paddingLeft }}
            title={node.status_summary ? `${state} · ${node.status_summary}` : state}
            onClick={() => onSelectNode(node.id)}
            onContextMenu={(event) => onOpenUnitMenu(event, node)}
          >
            {chevron}
            <RuntimeDot state={node.runtime_state} />
            <div className="tree-unit-text">
              <div className="tree-unit-heading">
                <span className="tree-name">{node.display_name}</span>
                <span className="agent-chip">{node.agent ?? t('no Agent')}</span>
              </div>
              <div className="tree-unit-status">
                <span className="tree-unit-state">{state}</span>
                {node.status_summary && <span> · {node.status_summary}</span>}
              </div>
            </div>
          </div>
        );
      })}
    </div>
  );
}
