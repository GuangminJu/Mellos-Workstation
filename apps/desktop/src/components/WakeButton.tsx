import { Play } from 'lucide-react';
import type { NodeId } from '../domain/identifiers';
import type { UnitNode } from '../domain/tree';
import { t } from '../i18n/translate';

export interface WakeButtonProps {
  readonly node: UnitNode;
  readonly onWakeNode: (nodeId: NodeId) => void;
}

/** Shown for a unit that has an agent and no terminal: only such a unit can be woken. */
export function WakeButton({ node, onWakeNode }: WakeButtonProps) {
  if (node.active_pty_id || !node.agent) return null;
  return (
    <button
      type="button"
      className="btn sm icon-only success"
      title={t('Wake')}
      aria-label={t('Wake')}
      onClick={() => onWakeNode(node.id)}
    >
      <Play size={12} />
    </button>
  );
}
