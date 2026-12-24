import { useState, type ReactNode } from 'react';
import { ExternalLink, Pin, Terminal as TerminalIcon } from 'lucide-react';
import { focusMainStudioWindow, setPopupAlwaysOnTop } from '../api/tauriBridge';
import { AgentIcon } from '../components/AgentIcon';
import { RuntimeBadge } from '../components/RuntimeBadge';
import { UnitConversation, type UnitConversationProps } from '../components/UnitConversation';
import { WakeButton } from '../components/WakeButton';
import { WindowControls } from '../components/WindowControls';
import type { NodeId, WorkspaceId } from '../domain/identifiers';
import type { UnitNode } from '../domain/tree';
import { t } from '../i18n/translate';
import type { WorkstationState } from '../state/workstationState';

export interface QuickPopupViewProps extends Omit<UnitConversationProps, 'slotId' | 'node'> {
  readonly workspaceId: WorkspaceId;
  readonly nodeId: NodeId;
  readonly clickedPath: string | null;
  readonly node: UnitNode | null;
  readonly connectionPhase: WorkstationState['connectionPhase'];
  readonly treeLoaded: boolean;
  readonly banners?: ReactNode;
  readonly onWakeNode: (nodeId: NodeId) => void;
}

export function QuickPopupView(props: QuickPopupViewProps) {
  const {
    workspaceId,
    nodeId,
    clickedPath,
    node,
    connectionPhase,
    treeLoaded,
    banners,
    onWakeNode,
    ...conversation
  } = props;
  const [pinned, setPinned] = useState(true);

  function togglePin() {
    setPinned(!pinned);
    void setPopupAlwaysOnTop(!pinned);
  }

  function missingNodeMessage(): string {
    if (connectionPhase === 'offline') {
      return t('Waiting for mellosd to reconnect.');
    }
    if (!treeLoaded) {
      return t('Loading unit…');
    }
    return t('Unit {id} was not found in this workspace.', { id: nodeId });
  }

  return (
    <div className="popup-shell">
      <header className="terminal-header" data-tauri-drag-region>
        <div className="terminal-heading" data-tauri-drag-region>
          {node && <RuntimeBadge state={node.runtime_state} />}
          <strong>{node?.display_name ?? nodeId}</strong>
          {node && <AgentIcon agent={node.agent} />}
          {clickedPath && <span className="mono terminal-path">{clickedPath}</span>}
        </div>
        <div className="terminal-actions">
          {node && <WakeButton node={node} onWakeNode={onWakeNode} />}
          <button
            type="button"
            className={`btn sm icon-only ${pinned ? 'primary' : ''}`}
            title={t('Keep this window on top')}
            aria-label={pinned ? t('Pinned') : t('Pin')}
            aria-pressed={pinned}
            onClick={togglePin}
          >
            <Pin size={12} />
          </button>
          <button
            type="button"
            className="btn sm icon-only"
            title={t('Show this unit in the main window')}
            aria-label={t('Main window')}
            onClick={() => void focusMainStudioWindow(workspaceId, nodeId, clickedPath)}
          >
            <ExternalLink size={12} />
          </button>
          <WindowControls />
        </div>
      </header>
      {banners}
      {node ? (
        <UnitConversation slotId={`popup:${workspaceId}:${nodeId}`} node={node} {...conversation} />
      ) : (
        <div className="empty-state popup-empty">
          <TerminalIcon size={22} />
          <span>{missingNodeMessage()}</span>
        </div>
      )}
    </div>
  );
}
