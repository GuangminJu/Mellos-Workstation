import { ChevronDown, ChevronRight, Folder, Plus } from 'lucide-react';
import type { MouseEvent } from 'react';
import type { NodeId } from '../domain/identifiers';
import type { UnitNode, UnitTree as UnitTreeData, UnmanagedDir } from '../domain/tree';
import { t } from '../i18n/translate';
import { flattenUnitTree } from '../rules/unitTreeLayout';
import { RuntimeDot, runtimeLabel } from './RuntimeBadge';

export interface UnitTreeProps {
  readonly tree: UnitTreeData | null;
  readonly selectedNodeId: NodeId | null;
  readonly collapsedIds: ReadonlySet<NodeId>;
  readonly onSelectNode: (nodeId: NodeId) => void;
  readonly onToggleCollapse: (nodeId: NodeId) => void;
  readonly onOpenUnitMenu: (event: MouseEvent, node: UnitNode) => void;
  readonly onMakeUnit: (dir: UnmanagedDir) => void;
}

const INDENT_STEP_PX = 16;
const ROW_INSET_PX = 8;

export function UnitTree(props: UnitTreeProps) {
  const { tree, selectedNodeId, collapsedIds, onSelectNode, onToggleCollapse, onOpenUnitMenu, onMakeUnit } =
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
      {flattenUnitTree(tree, collapsedIds).map((row) => {
        const paddingLeft = ROW_INSET_PX + row.depth * INDENT_STEP_PX;

        if (row.kind === 'unmanaged') {
          return (
            <div
              key={`unmanaged:${row.dir.rel_dir}`}
              className="tree-row unmanaged"
              style={{ paddingLeft }}
              title={t('{path} belongs to no unit of its own', { path: row.dir.rel_dir })}
            >
              <span className="tree-chevron" />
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
            <button
              type="button"
              className="tree-chevron"
              disabled={!row.hasChildren}
              aria-label={row.isCollapsed ? t('Expand') : t('Collapse')}
              onClick={(event) => {
                event.stopPropagation();
                onToggleCollapse(node.id);
              }}
            >
              {row.hasChildren &&
                (row.isCollapsed ? <ChevronRight size={13} /> : <ChevronDown size={13} />)}
            </button>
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
