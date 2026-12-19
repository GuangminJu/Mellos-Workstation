import {
  ChevronDown,
  ChevronRight,
  Cpu,
  Crown,
  FlaskConical,
  Folder,
  Lock,
  ShieldCheck,
  Volume2,
} from 'lucide-react';
import type { MouseEvent } from 'react';
import type { NodeId } from '../domain/identifiers';
import { nodeStanding } from '../domain/topology';
import type { NodeStanding, TreeNode, TreeSnapshot, UnmanagedDir } from '../domain/topology';
import { flattenPulseTree } from '../rules/pulseTreeLayout';

export interface PulseDirectoryTreeProps {
  readonly snapshot: TreeSnapshot | null;
  readonly selectedNodeId: NodeId | null;
  readonly collapsedIds: ReadonlySet<NodeId>;
  readonly onSelectNode: (nodeId: NodeId) => void;
  readonly onToggleCollapse: (nodeId: NodeId) => void;
  readonly onOpenNodeContextMenu: (
    event: MouseEvent,
    target:
      | { readonly kind: 'managed'; readonly node: TreeNode }
      | { readonly kind: 'unmanaged'; readonly dir: UnmanagedDir },
  ) => void;
}

const INDENT_STEP_PX = 16;

function renderModeIcon(mode: NodeStanding) {
  switch (mode) {
    case 'manager':
      return <Crown size={13} color="#38bdf8" aria-label="Manager" />;
    case 'leaf':
      return <Cpu size={13} color="#94a3b8" aria-label="Leaf" />;
    case 'contract':
      return <ShieldCheck size={13} color="#22d3ee" aria-label="Contract" />;
    case 'frozen':
      return <Lock size={13} color="#64748b" aria-label="Frozen" />;
    case 'sandbox':
      return <FlaskConical size={13} color="#a78bfa" aria-label="Sandbox" />;
  }
}

function runtimeClass(state: TreeNode['runtime_state']): string {
  switch (state) {
    case 'Working':
      return 'working';
    case 'Dormant':
      return 'dormant';
    case 'NeedsApproval':
      return 'needs_approval';
    case 'PausedForBoss':
    case 'Crashed':
      return 'paused_for_boss';
  }
}

export function PulseDirectoryTree(props: PulseDirectoryTreeProps) {
  const {
    snapshot,
    selectedNodeId,
    collapsedIds,
    onSelectNode,
    onToggleCollapse,
    onOpenNodeContextMenu,
  } = props;

  if (!snapshot) {
    return (
      <div className="empty-state">
        <span>No repository topology loaded.</span>
      </div>
    );
  }

  const rows = flattenPulseTree(snapshot, collapsedIds);

  return (
    <div className="pulse-tree" role="tree" aria-label="Living Pulse Directory Tree">
      {rows.map((row) => {
        if (row.kind === 'unmanaged') {
          const paddingLeft = 10 + row.depth * INDENT_STEP_PX;
          return (
            <div
              key={`unmanaged:${row.dir.rel_dir}`}
              className="tree-row"
              style={{ paddingLeft }}
              title={`Unmanaged folder inside ${row.dir.owner_node_id} — right-click to designate mode`}
              onClick={() => onSelectNode(row.dir.owner_node_id)}
              onContextMenu={(event) =>
                onOpenNodeContextMenu(event, { kind: 'unmanaged', dir: row.dir })
              }
            >
              {row.railColors.map((railColor, idx) =>
                railColor ? (
                  <span
                    key={idx}
                    className={`tree-rail-segment ${railColor}`}
                    style={{ left: 10 + idx * INDENT_STEP_PX + 7 }}
                  />
                ) : null,
              )}
              {row.depth > 0 && (
                <span
                  className={`tree-elbow ${row.elbowColor}`}
                  style={{ left: 10 + (row.depth - 1) * INDENT_STEP_PX + 7 }}
                />
              )}
              <span className="tree-chevron" />
              <Folder size={13} color="#64748b" />
              <span className="tree-name" style={{ color: 'var(--text-muted)' }}>
                {row.displayName}
              </span>
              <span className="agent-chip" style={{ opacity: 0.6 }}>
                free
              </span>
            </div>
          );
        }

        const { node } = row;
        const isSelected = node.id === selectedNodeId;
        const paddingLeft = 10 + row.depth * INDENT_STEP_PX;
        const pulseRowClass =
          row.node.effective_pulse === 'red'
            ? 'pulse-red'
            : row.node.effective_pulse === 'yellow'
              ? 'pulse-yellow'
              : '';

        return (
          <div
            key={node.id}
            role="treeitem"
            aria-selected={isSelected}
            className={`tree-row ${isSelected ? 'selected' : ''} ${pulseRowClass}`}
            style={{ paddingLeft }}
            title={`${node.rel_dir || snapshot.workspace.name} · ${nodeStanding(node).toUpperCase()} · ${node.runtime_state}${node.agent ? ` · ${node.agent}` : ' · no AI'}`}
            onClick={() => onSelectNode(node.id)}
            onContextMenu={(event) => onOpenNodeContextMenu(event, { kind: 'managed', node })}
          >
            {row.railColors.map((railColor, idx) =>
              railColor ? (
                <span
                  key={idx}
                  className={`tree-rail-segment ${railColor}`}
                  style={{ left: 10 + idx * INDENT_STEP_PX + 7 }}
                />
              ) : null,
            )}
            {row.depth > 0 && (
              <span
                className={`tree-elbow ${row.elbowColor}`}
                style={{ left: 10 + (row.depth - 1) * INDENT_STEP_PX + 7 }}
              />
            )}

            <button
              type="button"
              className="tree-chevron"
              aria-label={row.isCollapsed ? 'Expand' : 'Collapse'}
              onClick={(event) => {
                event.stopPropagation();
                if (row.hasChildren) {
                  onToggleCollapse(node.id);
                }
              }}
            >
              {row.hasChildren ? (
                row.isCollapsed ? (
                  <ChevronRight size={13} />
                ) : (
                  <ChevronDown size={13} />
                )
              ) : null}
            </button>

            <span
              className={`pulse-dot ${node.effective_pulse}`}
              title={`Pulse: ${node.effective_pulse}`}
            />
            {renderModeIcon(nodeStanding(node))}

            <span className="tree-name">{node.display_name}</span>

            {node.watch_voice && (
              <span title="Voice watch enabled (Yellow alerts announce)" style={{ display: 'inline-flex' }}>
                <Volume2 size={11} color="#f59e0b" />
              </span>
            )}

            <span
              className={`runtime-dot ${runtimeClass(node.runtime_state)}`}
              title={`Runtime: ${node.runtime_state}`}
            />

            {node.agent && <span className="agent-chip">{node.agent}</span>}

            {row.isCollapsed && row.bubbledRed > 0 && (
              <span
                className="bubble-count red tabular"
                title={`${row.bubbledRed} red alert(s) inside collapsed subtree`}
              >
                {row.bubbledRed}
              </span>
            )}
            {row.isCollapsed && row.bubbledYellow > 0 && (
              <span
                className="bubble-count yellow tabular"
                title={`${row.bubbledYellow} yellow alert(s) inside collapsed subtree`}
              >
                {row.bubbledYellow}
              </span>
            )}
            {!row.isCollapsed && node.unread_thoughts > 0 && (
              <span
                className="bubble-count unread tabular"
                title={`${node.unread_thoughts} unread thought(s)`}
              >
                {node.unread_thoughts}
              </span>
            )}
          </div>
        );
      })}
    </div>
  );
}
