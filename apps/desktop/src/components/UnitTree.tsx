import { ChevronDown, ChevronRight, FileText, Folder, Plus, Shield } from 'lucide-react';
import { useMemo, type MouseEvent } from 'react';
import type { NodeId } from '../domain/identifiers';
import {
  countWorkingDescendantsByUnit,
  resolveTreeUnitDisplayState,
  type TreeSnapshot,
  type UnitNode,
  type UnmanagedDir,
} from '../domain/tree';
import type { WorkspaceDocFile } from '../domain/translation';
import { t } from '../i18n/translate';
import {
  directoryName,
  flattenUnitTree,
  type TreeFolding,
  type UnitTreeMode,
} from '../rules/unitTreeLayout';
import { AgentIcon } from './AgentIcon';
import {
  TreeUnitDot,
  runtimeLabel,
  subordinatesWorkingLabel,
  treeUnitStateClass,
} from './RuntimeBadge';

export interface UnitTreeProps {
  readonly tree: TreeSnapshot | null;
  readonly selectedNodeId: NodeId | null;
  readonly mode: UnitTreeMode;
  readonly folding: TreeFolding;
  readonly translatedTexts?: ReadonlyMap<string, string>;
  readonly docs?: readonly WorkspaceDocFile[];
  readonly selectedDocPath?: string | null;
  readonly onSelectNode: (nodeId: NodeId) => void;
  readonly onToggleDir: (relDir: string) => void;
  readonly onOpenUnitMenu: (event: MouseEvent, node: UnitNode) => void;
  readonly onMakeUnit: (dir: UnmanagedDir) => void;
  readonly onOpenDoc?: (relPath: string) => void;
}

const INDENT_STEP_PX = 14;
const ROW_INSET_PX = 6;

export function UnitTree(props: UnitTreeProps) {
  const {
    tree,
    selectedNodeId,
    mode,
    folding,
    translatedTexts,
    docs,
    selectedDocPath,
    onSelectNode,
    onToggleDir,
    onOpenUnitMenu,
    onMakeUnit,
    onOpenDoc,
  } = props;

  const workingDescendants = useMemo(
    () => (tree ? countWorkingDescendantsByUnit(tree) : new Map<NodeId, number>()),
    [tree],
  );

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
      {flattenUnitTree(tree, folding, mode, docs).map((row) => {
        const guides = Array.from({ length: row.depth }, (_, level) => (
          <span
            key={level}
            className="tree-guide"
            style={{ left: ROW_INSET_PX + level * INDENT_STEP_PX + 7 }}
          />
        ));
        const paddingLeft = ROW_INSET_PX + row.depth * INDENT_STEP_PX;

        if (row.kind === 'doc') {
          const isSelectedDoc = selectedDocPath === row.relPath;
          return (
            <button
              key={`doc:${row.relPath}`}
              type="button"
              className={`tree-row doc ${isSelectedDoc ? 'selected' : ''}`}
              style={{ paddingLeft }}
              title={t('Read local translation of {path}', { path: row.relPath })}
              onClick={() => onOpenDoc?.(row.relPath)}
            >
              {guides}
              <span className="tree-chevron" />
              <FileText size={12} />
              <span className="tree-folder">{row.name}</span>
            </button>
          );
        }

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
            {row.hasChildren &&
              (row.isOpen ? <ChevronDown size={12} /> : <ChevronRight size={12} />)}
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
        const isAuditor = node.role === 'auditor';
        const workingSubordinates = workingDescendants.get(node.id) ?? 0;
        const displayState = resolveTreeUnitDisplayState(node.runtime_state, workingSubordinates);
        const ownStateLabel = runtimeLabel(node.runtime_state);
        const subWorkingLabel =
          workingSubordinates > 0 ? subordinatesWorkingLabel(workingSubordinates) : null;
        const fallbackStateLabel =
          displayState === 'SubordinatesWorking' && subWorkingLabel
            ? subWorkingLabel
            : ownStateLabel;
        const stateClass = treeUnitStateClass(displayState);
        const folder = isAuditor ? node.display_name : row.name || rootFolder;
        const originalSummary = node.status_summary;
        const displaySummary = originalSummary
          ? (translatedTexts?.get(originalSummary.trim()) ?? originalSummary)
          : null;

        return (
          <div
            key={node.id}
            role="treeitem"
            aria-selected={node.id === selectedNodeId}
            className={`tree-row unit ${isAuditor ? 'auditor' : ''} ${stateClass} ${node.id === selectedNodeId ? 'selected' : ''}`}
            style={{ paddingLeft }}
            title={[
              node.rel_dir || tree.workspace.repo_root,
              displayState === 'SubordinatesWorking' ? subWorkingLabel : ownStateLabel,
              displayState === 'SubordinatesWorking' ? ownStateLabel : subWorkingLabel,
              originalSummary,
            ]
              .filter(Boolean)
              .join(' · ')}
            onClick={() => onSelectNode(node.id)}
            onContextMenu={(event) => onOpenUnitMenu(event, node)}
          >
            {guides}
            {chevron}
            <TreeUnitDot
              displayState={displayState}
              ownState={node.runtime_state}
              workingSubordinates={workingSubordinates}
            />
            <div className="tree-unit-text">
              <div className="tree-unit-heading">
                {isAuditor && <Shield size={12} className="auditor-icon" />}
                <span className="tree-folder">{folder}</span>
                {!isAuditor && node.display_name.toLowerCase() !== folder.toLowerCase() && (
                  <span className="tree-name">{node.display_name}</span>
                )}
                <span className="tree-unit-tags">
                  {isAuditor && <span className="auditor-chip">{t('Auditor')}</span>}
                  {node.queued_terminal_messages > 0 && (
                    <span className="queue-chip tabular" title={t('Messages waiting in its inbox')}>
                      {node.queued_terminal_messages}
                    </span>
                  )}
                  <AgentIcon agent={node.agent} />
                </span>
              </div>
              <div className="tree-unit-status">
                {displaySummary ?? <span className="tree-unit-state">{fallbackStateLabel}</span>}
              </div>
            </div>
          </div>
        );
      })}
    </div>
  );
}
