import type { TicketActor, TicketPriority, TicketStatus } from '../domain/ticket';
import { findUnit, type UnitTree } from '../domain/tree';
import { t } from '../i18n/translate';

export function ticketStatusLabel(status: TicketStatus): string {
  switch (status) {
    case 'open':
      return t('Open');
    case 'in_progress':
      return t('In progress');
    case 'in_review':
      return t('In review');
    case 'done':
      return t('Done');
    case 'cancelled':
      return t('Cancelled');
  }
}

export function ticketPriorityLabel(priority: TicketPriority): string {
  switch (priority) {
    case 'urgent':
      return t('Urgent');
    case 'high':
      return t('High');
    case 'normal':
      return t('Normal');
    case 'low':
      return t('Low');
  }
}

export function formatTicketActor(tree: UnitTree, actor: TicketActor): string {
  if (actor.kind === 'boss') return t('BOSS');
  return findUnit(tree, actor.node_id)?.display_name ?? actor.node_id;
}
