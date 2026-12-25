import { AgentIcon } from './AgentIcon';
import { FolderGit2, PictureInPicture2, Terminal as TerminalIcon } from 'lucide-react';
import type { NodeId, WorkspaceId } from '../domain/identifiers';
import type { UnitNode } from '../domain/tree';
import type { WorkspaceSummary } from '../domain/workspace';
import { t } from '../i18n/translate';
import { RuntimeBadge } from './RuntimeBadge';
import { UnitConversation, type UnitConversationProps } from './UnitConversation';
import { WakeButton } from './WakeButton';

export interface UnitTerminalPaneProps extends Omit<UnitConversationProps, 'slotId' | 'node'> {
  readonly node: UnitNode | null;
  readonly workspaces?: readonly WorkspaceSummary[];
  readonly onOpenWorkspace?: (workspaceId: WorkspaceId) => void;
  readonly onWakeNode: (nodeId: NodeId) => void;
  readonly onOpenPopup: (node: UnitNode) => void;
}

export function UnitTerminalPane({
  node,
  workspaces = [],
  onOpenWorkspace,
  onWakeNode,
  onOpenPopup,
  ...conversation
}: UnitTerminalPaneProps) {
  if (!node) {
    if (workspaces.length > 0 && onOpenWorkspace) {
      return (
        <main className="center-pane">
          <div className="workspace-picker">
            <div className="workspace-picker-header">
              <FolderGit2 size={18} />
              <div>
                <h2>{t('Choose a project to open')}</h2>
                <p>{t('Only the projects you open here will be restored next time.')}</p>
              </div>
            </div>
            <div className="workspace-picker-list">
              {workspaces.map((workspace) => (
                <button
                  key={workspace.id}
                  type="button"
                  className="workspace-picker-item"
                  onClick={() => onOpenWorkspace(workspace.id)}
                >
                  <span className="workspace-picker-name">{workspace.name}</span>
                  <span className="mono workspace-picker-path">{workspace.repo_root}</span>
                </button>
              ))}
            </div>
          </div>
        </main>
      );
    }

    return (
      <main className="center-pane">
        <div className="empty-state">
          <TerminalIcon size={24} />
          <span>{t('Select a unit to see its terminal.')}</span>
        </div>
      </main>
    );
  }

  return (
    <main className="center-pane">
      <div className="terminal-header">
        <div className="terminal-heading">
          <RuntimeBadge state={node.runtime_state} />
          <strong>{node.display_name}</strong>
          <span className="mono terminal-path">{node.rel_dir ? `${node.rel_dir}/` : './'}</span>
          <AgentIcon agent={node.agent} />
          {node.active_pty_id && <span className="mono terminal-path">{node.active_pty_id}</span>}
        </div>
        <div className="terminal-actions">
          <WakeButton node={node} onWakeNode={onWakeNode} />
          <button
            type="button"
            className="btn sm icon-only"
            title={t('Open this unit in a small window that stays on top')}
            aria-label={t('Popup')}
            onClick={() => onOpenPopup(node)}
          >
            <PictureInPicture2 size={12} />
          </button>
        </div>
      </div>
      <UnitConversation key={node.id} slotId={`main:${node.id}`} node={node} {...conversation} />
    </main>
  );
}
