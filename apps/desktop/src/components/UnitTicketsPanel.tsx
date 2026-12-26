import { useEffect, useMemo, useState } from 'react';
import { ClipboardList, GitBranch, MessageSquare, Plus } from 'lucide-react';
import type { TranslationSession } from '../app/workstationSessionTypes';
import type { NodeId, TicketId } from '../domain/identifiers';
import {
  buildTicketTreeRows,
  collectSubtreeUnitIds,
  isTicketActive,
  type Ticket,
} from '../domain/ticket';
import { findUnit, type UnitNode, type UnitTree } from '../domain/tree';
import { t } from '../i18n/translate';
import { ticketPriorityLabel, ticketStatusLabel } from './ticketDisplay';

export interface UnitTicketsPanelProps {
  readonly tree: UnitTree;
  readonly node: UnitNode;
  readonly tickets: readonly Ticket[];
  readonly translation: TranslationSession;
  readonly onOpenTicketBoard: (options: {
    readonly ticketId?: TicketId;
    readonly createForAssignee?: NodeId;
  }) => void;
}

export function UnitTicketsPanel({
  tree,
  node,
  tickets,
  translation,
  onOpenTicketBoard,
}: UnitTicketsPanelProps) {
  const [scope, setScope] = useState<'unit' | 'subtree'>('unit');
  const [showClosed, setShowClosed] = useState(false);

  const subtreeIds = useMemo(() => collectSubtreeUnitIds(tree, node.id), [tree, node.id]);
  const hasSubordinates = node.children.length > 0;

  const visibleTickets = useMemo(() => {
    const filtered = tickets.filter((ticket) => {
      const matchesScope =
        scope === 'subtree' && hasSubordinates
          ? subtreeIds.has(ticket.assignee)
          : ticket.assignee === node.id;
      if (!matchesScope) return false;
      return showClosed || isTicketActive(ticket.status);
    });
    return buildTicketTreeRows(filtered);
  }, [tickets, scope, hasSubordinates, subtreeIds, node.id, showClosed]);

  useEffect(() => {
    if (!translation.enabled || visibleTickets.length === 0) return;
    translation.ensureTextsTranslated(
      visibleTickets.map((row) => row.ticket.title),
      'background',
    );
  }, [translation, visibleTickets]);

  const activeCount = useMemo(
    () =>
      tickets.filter(
        (ticket) =>
          (scope === 'subtree' && hasSubordinates
            ? subtreeIds.has(ticket.assignee)
            : ticket.assignee === node.id) && isTicketActive(ticket.status),
      ).length,
    [tickets, scope, hasSubordinates, subtreeIds, node.id],
  );

  return (
    <div className="translation-tab-body">
      <div className="translation-subbar ticket-unit-subbar">
        <div className="ticket-unit-scope">
          {hasSubordinates ? (
            <>
              <button
                type="button"
                className={`btn sm ${scope === 'unit' ? 'primary' : ''}`}
                onClick={() => setScope('unit')}
              >
                {t('This unit')}
              </button>
              <button
                type="button"
                className={`btn sm ${scope === 'subtree' ? 'primary' : ''}`}
                onClick={() => setScope('subtree')}
              >
                {t('With subordinates')}
              </button>
            </>
          ) : (
            <span className="pane-count tabular">
              {t('{count} active', { count: activeCount })}
            </span>
          )}
        </div>
        <div className="pane-actions">
          <label className="ticket-closed-toggle">
            <input
              type="checkbox"
              checked={showClosed}
              onChange={(event) => setShowClosed(event.target.checked)}
            />
            <span>{t('Closed')}</span>
          </label>
          <button
            type="button"
            className="btn sm primary"
            title={t('Create ticket for this unit')}
            onClick={() => onOpenTicketBoard({ createForAssignee: node.id })}
          >
            <Plus size={11} />
            {t('New')}
          </button>
        </div>
      </div>

      <div className="pane-scroll">
        {visibleTickets.length === 0 ? (
          <div className="empty-state">
            <ClipboardList size={18} />
            <span>{t('No tickets for this unit yet.')}</span>
            <button
              type="button"
              className="btn sm primary"
              onClick={() => onOpenTicketBoard({ createForAssignee: node.id })}
            >
              <Plus size={11} />
              {t('Create ticket')}
            </button>
          </div>
        ) : (
          <div className="unit-ticket-list">
            {visibleTickets.map(({ ticket, depth }) => {
              const translatedTitle = translation.enabled
                ? (translation.state.textCache.get(ticket.title.trim()) ?? null)
                : null;
              const assigneeName = findUnit(tree, ticket.assignee)?.display_name ?? ticket.assignee;
              return (
                <button
                  key={ticket.id}
                  type="button"
                  className={`unit-ticket-card status-${ticket.status}`}
                  style={{ marginLeft: Math.min(depth, 2) * 12 }}
                  onClick={() => onOpenTicketBoard({ ticketId: ticket.id })}
                >
                  <div className="unit-ticket-top">
                    <span className="mono ticket-number">#{ticket.number}</span>
                    <span className={`ticket-status-pill ${ticket.status}`}>
                      {ticketStatusLabel(ticket.status)}
                    </span>
                    <span className={`ticket-priority-tag ${ticket.priority}`}>
                      {ticketPriorityLabel(ticket.priority)}
                    </span>
                    {ticket.child_progress.total > 0 && (
                      <span className="ticket-progress-chip mono tabular">
                        <GitBranch size={10} />
                        {ticket.child_progress.done}/{ticket.child_progress.total}
                      </span>
                    )}
                  </div>
                  <div
                    className="unit-ticket-title"
                    title={translatedTitle ? ticket.title : undefined}
                  >
                    {translatedTitle ?? ticket.title}
                  </div>
                  <div className="unit-ticket-meta">
                    {scope === 'subtree' && <span>{assigneeName}</span>}
                    {ticket.comment_count > 0 && (
                      <span className="ticket-comment-count mono tabular">
                        <MessageSquare size={10} />
                        {ticket.comment_count}
                      </span>
                    )}
                  </div>
                </button>
              );
            })}
          </div>
        )}
      </div>
    </div>
  );
}
