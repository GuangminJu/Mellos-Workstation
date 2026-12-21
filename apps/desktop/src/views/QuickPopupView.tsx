import { AgentIcon } from '../components/AgentIcon';
import { WindowControls } from '../components/WindowControls';
import { useState } from 'react';
import { ExternalLink, Pin } from 'lucide-react';
import { focusMainStudioWindow, setPopupAlwaysOnTop } from '../api/tauriBridge';
import { RuntimeBadge } from '../components/RuntimeBadge';
import { UnitConversation, type UnitConversationProps } from '../components/UnitConversation';
import { WakeButton } from '../components/WakeButton';
import type { NodeId, WorkspaceId } from '../domain/identifiers';
import type { UnitNode } from '../domain/tree';
import { t } from '../i18n/translate';

export interface QuickPopupViewProps extends Omit<UnitConversationProps, 'slotId' | 'node'> {
  readonly workspaceId: WorkspaceId;
  readonly nodeId: NodeId;
  readonly clickedPath: string | null;
  readonly node: UnitNode | null;
  readonly onWakeNode: (nodeId: NodeId) => void;
}

export function QuickPopupView(props: QuickPopupViewProps) {
  const { workspaceId, nodeId, clickedPath, node, onWakeNode, ...conversation } = props;
  const [pinned, setPinned] = useState(true);

  function togglePin() {
    setPinned(!pinned);
    void setPopupAlwaysOnTop(!pinned);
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
      {node && (
        <UnitConversation slotId={`popup:${workspaceId}:${nodeId}`} node={node} {...conversation} />
      )}
    </div>
  );
}
