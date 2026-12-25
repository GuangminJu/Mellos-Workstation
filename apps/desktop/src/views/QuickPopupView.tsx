import { useState, type ReactNode } from 'react';
import { ExternalLink, Languages, Pin, Terminal as TerminalIcon } from 'lucide-react';
import { focusMainStudioWindow, setPopupAlwaysOnTop } from '../api/tauriBridge';
import type { TranslationSession } from '../app/workstationSessionTypes';
import { AgentIcon } from '../components/AgentIcon';
import { ReplyTranslationPanel } from '../components/ReplyTranslationPanel';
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
  readonly translation?: TranslationSession;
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
    translation,
    onWakeNode,
    ...conversation
  } = props;
  const [pinned, setPinned] = useState(true);
  const [drawerOpen, setDrawerOpen] = useState(false);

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

  const translationEnabled = translation?.enabled ?? false;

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
          {translationEnabled && node && (
            <button
              type="button"
              className={`btn sm icon-only ${drawerOpen ? 'primary' : ''}`}
              title={drawerOpen ? t('Hide reply translations') : t('Show reply translations')}
              aria-label={drawerOpen ? t('Hide reply translations') : t('Show reply translations')}
              aria-pressed={drawerOpen}
              onClick={() => setDrawerOpen((prev) => !prev)}
            >
              <Languages size={12} />
            </button>
          )}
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
        <div className="popup-body">
          <div className="popup-terminal-wrap">
            <UnitConversation
              slotId={`popup:${workspaceId}:${nodeId}`}
              node={node}
              {...(translation ? { translation } : {})}
              {...conversation}
            />
          </div>
          {translationEnabled && translation && drawerOpen && (
            <aside className="popup-drawer">
              <ReplyTranslationPanel
                snapshot={translation.state.repliesByNode.get(node.id) ?? null}
                exchanges={translation.state.bossExchangesByNode.get(node.id) ?? []}
                onRefresh={() => translation.loadReplies(node.id)}
                onError={conversation.onError}
              />
            </aside>
          )}
        </div>
      ) : (
        <div className="empty-state popup-empty">
          <TerminalIcon size={22} />
          <span>{missingNodeMessage()}</span>
        </div>
      )}
    </div>
  );
}
