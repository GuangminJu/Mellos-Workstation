import { AgentIcon } from './AgentIcon';
import { PictureInPicture2, Terminal as TerminalIcon } from 'lucide-react';
import type { NodeId } from '../domain/identifiers';
import type { UnitNode } from '../domain/tree';
import { t } from '../i18n/translate';
import { RuntimeBadge } from './RuntimeBadge';
import { UnitConversation, type UnitConversationProps } from './UnitConversation';
import { WakeButton } from './WakeButton';

export interface UnitTerminalPaneProps extends Omit<UnitConversationProps, 'slotId' | 'node'> {
  readonly node: UnitNode | null;
  readonly onWakeNode: (nodeId: NodeId) => void;
  readonly onOpenPopup: (node: UnitNode) => void;
}

export function UnitTerminalPane({ node, onWakeNode, onOpenPopup, ...conversation }: UnitTerminalPaneProps) {
  if (!node) {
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
