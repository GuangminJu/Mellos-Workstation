import { AgentIcon } from './AgentIcon';
import { ChevronDown, ChevronRight, Folder, Plus } from 'lucide-react';
import type { MouseEvent } from 'react';
import type { NodeId } from '../domain/identifiers';
import type { TreeSnapshot, UnitNode, UnmanagedDir } from '../domain/tree';
import { t } from '../i18n/translate';
import {
  directoryName,
  flattenUnitTree,
  type TreeFolding,
  type UnitTreeMode,
} from '../rules/unitTreeLayout';
import { RuntimeDot, runtimeLabel } from './RuntimeBadge';

export interface UnitTreeProps {
  readonly tree: TreeSnapshot | null;
  readonly selectedNodeId: NodeId | null;
  readonly mode: UnitTreeMode;
  readonly folding: TreeFolding;
  readonly onSelectNode: (nodeId: NodeId) => void;
  readonly onToggleDir: (relDir: string) => void;
  readonly onOpenUnitMenu: (event: MouseEvent, node: UnitNode) => void;
  readonly onMakeUnit: (dir: UnmanagedDir) => void;
}

const INDENT_STEP_PX = 14;
const ROW_INSET_PX = 6;

export function UnitTree(props: UnitTreeProps) {
  const { tree, selectedNodeId, mode, folding, onSelectNode, onToggleDir, onOpenUnitMenu, onMakeUnit } = props;

  if (!tree) {
    return (
      <div className="empty-state">
        <span>{t('No workspace is open.')}</span>
      </div>
    );
  }

  const rootFolder = directoryName(tree.workspace.repo_root);

  return (
    <div className="unit-tree" role="tree" aria-label={t('Units')}>
      {flattenUnitTree(tree, folding, mode).map((row) => {
        const guides = Array.from({ length: row.depth }, (_, level) => (
          <span key={level} className="tree-guide" style={{ left: ROW_INSET_PX + level * INDENT_STEP_PX + 7 }} />
        ));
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
            {row.hasChildren && (row.isOpen ? <ChevronDown size={12} /> : <ChevronRight size={12} />)}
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
              {guides}
              {chevron}
              <Folder size={12} />
              <span className="tree-folder">{row.name}</span>
              <button
                type="button"
                className="btn sm icon-only"
                title={t('Make unit')}
                aria-label={t('Make unit')}
                onClick={() => onMakeUnit(row.dir)}
              >
                <Plus size={12} />
              </button>
            </div>
          );
        }

        const { node } = row;
        const state = runtimeLabel(node.runtime_state);
        const folder = row.name || rootFolder;
        return (
          <div
            key={node.id}
            role="treeitem"
            aria-selected={node.id === selectedNodeId}
            className={`tree-row unit ${node.runtime_state.toLowerCase()} ${node.id === selectedNodeId ? 'selected' : ''}`}
            style={{ paddingLeft }}
            title={[node.rel_dir || tree.workspace.repo_root, state, node.status_summary]
              .filter(Boolean)
              .join(' · ')}
            onClick={() => onSelectNode(node.id)}
            onContextMenu={(event) => onOpenUnitMenu(event, node)}
          >
            {guides}
            {chevron}
            <RuntimeDot state={node.runtime_state} />
            <div className="tree-unit-text">
              <div className="tree-unit-heading">
                <span className="tree-folder">{folder}</span>
                {node.display_name.toLowerCase() !== folder.toLowerCase() && (
                  <span className="tree-name">{node.display_name}</span>
                )}
                <span className="tree-unit-tags">
                  {node.queued_terminal_messages > 0 && (
                    <span className="queue-chip tabular" title={t('Messages waiting in its inbox')}>
                      {node.queued_terminal_messages}
                    </span>
                  )}
                  <AgentIcon agent={node.agent} />
                </span>
              </div>
              <div className="tree-unit-status">
                {node.status_summary ?? <span className="tree-unit-state">{state}</span>}
              </div>
            </div>
          </div>
        );
      })}
    </div>
  );
}
