import { useEffect, useMemo, useRef, useState, type FormEvent, type KeyboardEvent } from 'react';
import {
  CheckCircle2,
  ClipboardList,
  GitBranch,
  Languages,
  Loader2,
  MessageSquare,
  Plus,
  RotateCcw,
  Search,
  SendHorizontal,
  X,
} from 'lucide-react';
import type { TranslationSession } from '../app/workstationSessionTypes';
import type { NodeId, TicketId } from '../domain/identifiers';
import {
  TICKET_PRIORITIES,
  TICKET_STATUSES,
  buildTicketTreeRows,
  countActiveTickets,
  countInReviewTickets,
  type CreateTicketInput,
  type Ticket,
  type TicketComment,
  type TicketDetail,
  type TicketPriority,
  type TicketStatus,
  type UpdateTicketInput,
} from '../domain/ticket';
import { findUnit, rootUnit, type UnitTree } from '../domain/tree';
import { t, uiLanguage } from '../i18n/translate';
import { formatMoment } from '../rules/timeDisplay';
import { formatTicketActor, ticketPriorityLabel, ticketStatusLabel } from './ticketDisplay';

const IME_PROCESS_KEY_CODE = 229;

export interface TicketBoardLaunchState {
  readonly ticketId?: TicketId;
  readonly createForAssignee?: NodeId;
  readonly createUnderParentId?: TicketId;
}

export interface TicketBoardOverlayProps {
  readonly tree: UnitTree;
  readonly tickets: readonly Ticket[];
  readonly ticketCommentsById: ReadonlyMap<TicketId, readonly TicketComment[]>;
  readonly translation: TranslationSession;
  readonly initialLaunch: TicketBoardLaunchState;
  readonly onLoadDetail: (ticketId: TicketId) => Promise<TicketDetail | null>;
  readonly onCreateTicket: (request: CreateTicketInput) => Promise<Ticket | null>;
  readonly onUpdateTicket: (ticketId: TicketId, patch: UpdateTicketInput) => Promise<Ticket | null>;
  readonly onAddComment: (ticketId: TicketId, body: string) => Promise<boolean>;
  readonly onSelectUnit: (nodeId: NodeId) => void;
  readonly onClose: () => void;
}

type StatusFilter = 'all' | 'active' | TicketStatus;

export function TicketBoardOverlay({
  tree,
  tickets,
  ticketCommentsById,
  translation,
  initialLaunch,
  onLoadDetail,
  onCreateTicket,
  onUpdateTicket,
  onAddComment,
  onSelectUnit,
  onClose,
}: TicketBoardOverlayProps) {
  const [statusFilter, setStatusFilter] = useState<StatusFilter>('all');
  const [assigneeFilter, setAssigneeFilter] = useState<string>('all');
  const [searchQuery, setSearchQuery] = useState('');
  const [selectedId, setSelectedId] = useState<TicketId | null>(
    initialLaunch.ticketId ?? tickets[0]?.id ?? null,
  );
  const [creating, setCreating] = useState(
    Boolean(initialLaunch.createForAssignee || initialLaunch.createUnderParentId),
  );
  const [draftParentId, setDraftParentId] = useState<TicketId | null>(
    initialLaunch.createUnderParentId ?? null,
  );
  const [draftTitle, setDraftTitle] = useState('');
  const [draftDescription, setDraftDescription] = useState('');
  const [draftAssignee, setDraftAssignee] = useState<NodeId>(
    initialLaunch.createForAssignee ?? (rootUnit(tree) ?? tree.nodes[0])?.id ?? ('.' as NodeId),
  );
  const [draftPriority, setDraftPriority] = useState<TicketPriority>('normal');
  const [sendRaw, setSendRaw] = useState(false);
  const [submitting, setSubmitting] = useState(false);
  const [formError, setFormError] = useState<string | null>(null);
  const [showOriginal, setShowOriginal] = useState(false);
  const [commentDraft, setCommentDraft] = useState('');
  const [postingComment, setPostingComment] = useState(false);
  const [detailLoading, setDetailLoading] = useState(false);

  const locale = uiLanguage();
  const now = new Date();
  const translationEnabled = translation.enabled;

  const byId = useMemo(() => new Map(tickets.map((item) => [item.id, item])), [tickets]);

  useEffect(() => {
    function onWindowKeyDown(event: globalThis.KeyboardEvent) {
      if (event.key === 'Escape') {
        event.preventDefault();
        onClose();
      }
    }
    window.addEventListener('keydown', onWindowKeyDown);
    return () => window.removeEventListener('keydown', onWindowKeyDown);
  }, [onClose]);

  const loadDetailRef = useRef(onLoadDetail);
  loadDetailRef.current = onLoadDetail;

  useEffect(() => {
    setFormError(null);
    setCommentDraft('');
  }, [selectedId]);

  useEffect(() => {
    if (creating || !selectedId) return;
    let active = true;
    setDetailLoading(true);
    void loadDetailRef.current(selectedId).finally(() => {
      if (active) setDetailLoading(false);
    });
    return () => {
      active = false;
    };
  }, [creating, selectedId]);

  const selectedTicket = selectedId ? (byId.get(selectedId) ?? null) : null;
  const selectedComments = selectedTicket ? (ticketCommentsById.get(selectedTicket.id) ?? []) : [];
  const selectedChildren = useMemo(
    () =>
      selectedTicket ? tickets.filter((item) => item.parent_id === selectedTicket.id) : [],
    [tickets, selectedTicket],
  );
  const selectedParent =
    selectedTicket?.parent_id ? (byId.get(selectedTicket.parent_id) ?? null) : null;

  // Request background translations for visible ticket list titles and the selected ticket's text.
  useEffect(() => {
    if (!translationEnabled) return;
    const texts: (string | null | undefined)[] = tickets.map((item) => item.title);
    if (selectedTicket) {
      texts.push(selectedTicket.description);
      for (const comment of selectedComments) {
        texts.push(comment.body);
      }
    }
    translation.ensureTextsTranslated(texts, 'background');
  }, [translationEnabled, translation, tickets, selectedTicket, selectedComments]);

  const translatedText = (raw: string): string | null => {
    if (!translationEnabled) return null;
    const trimmed = raw.trim();
    if (!trimmed) return null;
    return translation.state.textCache.get(trimmed) ?? null;
  };

  const filteredRows = useMemo(() => {
    const q = searchQuery.trim().toLowerCase();
    const filtered = tickets.filter((ticket) => {
      if (statusFilter === 'active' && (ticket.status === 'done' || ticket.status === 'cancelled')) {
        return false;
      }
      if (statusFilter !== 'all' && statusFilter !== 'active' && ticket.status !== statusFilter) {
        return false;
      }
      if (assigneeFilter !== 'all' && ticket.assignee !== assigneeFilter) {
        return false;
      }
      if (q.length > 0) {
        const translated = translatedText(ticket.title)?.toLowerCase() ?? '';
        const numberText = `#${ticket.number}`;
        return (
          numberText.includes(q) ||
          ticket.title.toLowerCase().includes(q) ||
          translated.includes(q) ||
          ticket.assignee.toLowerCase().includes(q)
        );
      }
      return true;
    });
    return buildTicketTreeRows(filtered);
  }, [tickets, statusFilter, assigneeFilter, searchQuery, translationEnabled, translation.state.textCache]);

  const statusCounts = useMemo(() => {
    const counts: Record<TicketStatus, number> = {
      open: 0,
      in_progress: 0,
      in_review: 0,
      done: 0,
      cancelled: 0,
    };
    for (const item of tickets) {
      counts[item.status] += 1;
    }
    return counts;
  }, [tickets]);

  function openCreateForm(options?: { readonly assignee?: NodeId; readonly parentId?: TicketId }) {
    setCreating(true);
    setFormError(null);
    setDraftTitle('');
    setDraftDescription('');
    setDraftPriority('normal');
    setDraftParentId(options?.parentId ?? null);
    setDraftAssignee(
      options?.assignee ?? selectedTicket?.assignee ?? (rootUnit(tree) ?? tree.nodes[0])?.id ?? ('.' as NodeId),
    );
  }

  async function translateFieldIfNeeded(text: string): Promise<string | null> {
    const trimmed = text.trim();
    if (!trimmed) return '';
    if (!translationEnabled || sendRaw) return trimmed;
    const result = await translation.translateToEnglish(trimmed);
    if (!result.ok) {
      setFormError(t('Translation failed: {error}', { error: result.error }));
      return null;
    }
    return result.value;
  }

  async function handleCreateSubmit(event: FormEvent) {
    event.preventDefault();
    if (!draftTitle.trim() || submitting) return;
    setSubmitting(true);
    setFormError(null);
    try {
      const englishTitle = await translateFieldIfNeeded(draftTitle);
      if (!englishTitle) return;
      const englishDesc = draftDescription.trim()
        ? await translateFieldIfNeeded(draftDescription)
        : '';
      if (englishDesc === null) return;

      const created = await onCreateTicket({
        title: englishTitle,
        description: englishDesc,
        assignee: draftAssignee,
        priority: draftPriority,
        parent_id: draftParentId,
      });
      if (created) {
        setCreating(false);
        setSelectedId(created.id);
        setDraftTitle('');
        setDraftDescription('');
        setDraftParentId(null);
      }
    } finally {
      setSubmitting(false);
    }
  }

  async function submitComment(rawMode: boolean) {
    if (!selectedTicket || !commentDraft.trim() || postingComment) return;
    setPostingComment(true);
    setFormError(null);
    try {
      let bodyToSend = commentDraft.trim();
      if (translationEnabled && !rawMode) {
        const translated = await translation.translateToEnglish(bodyToSend);
        if (!translated.ok) {
          setFormError(t('Translation failed: {error}', { error: translated.error }));
          return;
        }
        bodyToSend = translated.value;
      }
      const ok = await onAddComment(selectedTicket.id, bodyToSend);
      if (ok) {
        setCommentDraft('');
      }
    } finally {
      setPostingComment(false);
    }
  }

  function handleCommentKeyDown(event: KeyboardEvent<HTMLTextAreaElement>) {
    if (event.nativeEvent.isComposing || event.keyCode === IME_PROCESS_KEY_CODE) return;
    if (event.key === 'Enter' && (event.ctrlKey || event.metaKey)) {
      event.preventDefault();
      void submitComment(true);
      return;
    }
    if (event.key === 'Enter' && !event.shiftKey && !event.altKey) {
      event.preventDefault();
      void submitComment(false);
    }
  }

  const activeCount = countActiveTickets(tickets);
  const inReviewCount = countInReviewTickets(tickets);
  const draftParent = draftParentId ? (byId.get(draftParentId) ?? null) : null;

  return (
    <div className="modal-backdrop" onClick={onClose}>
      <div
        className="modal-panel ticket-board-panel"
        role="dialog"
        aria-modal="true"
        aria-label={t('Tickets')}
        onClick={(event) => event.stopPropagation()}
      >
        <header className="modal-header ticket-board-header">
          <div className="ticket-board-heading">
            <ClipboardList size={15} />
            <span>{t('Tickets')}</span>
            <span className="ticket-summary-chip mono tabular">
              {t('{count} active', { count: activeCount })}
            </span>
            {inReviewCount > 0 && (
              <span className="ticket-summary-chip review mono tabular">
                {t('{count} in review', { count: inReviewCount })}
              </span>
            )}
          </div>
          <div className="pane-actions">
            <button
              type="button"
              className="btn primary"
              onClick={() => openCreateForm()}
            >
              <Plus size={13} />
              {t('New ticket')}
            </button>
            <button
              type="button"
              className="btn icon-only"
              aria-label={t('Close')}
              onClick={onClose}
            >
              <X size={14} />
            </button>
          </div>
        </header>

        <div className="ticket-filter-bar">
          <div className="ticket-status-filters" role="tablist">
            {(
              [
                ['all', t('All'), tickets.length],
                ['active', t('Active'), activeCount],
                ['open', ticketStatusLabel('open'), statusCounts.open],
                ['in_progress', ticketStatusLabel('in_progress'), statusCounts.in_progress],
                ['in_review', ticketStatusLabel('in_review'), statusCounts.in_review],
                ['done', ticketStatusLabel('done'), statusCounts.done],
                ['cancelled', ticketStatusLabel('cancelled'), statusCounts.cancelled],
              ] as const
            ).map(([key, label, count]) => (
              <button
                key={key}
                type="button"
                role="tab"
                aria-selected={statusFilter === key}
                className={`ticket-filter-pill ${statusFilter === key ? 'selected' : ''}`}
                onClick={() => setStatusFilter(key)}
              >
                <span>{label}</span>
                <span className="tab-count tabular">{count}</span>
              </button>
            ))}
          </div>

          <div className="ticket-filter-controls">
            <select
              className="control-select"
              aria-label={t('Filter by unit')}
              value={assigneeFilter}
              onChange={(event) => setAssigneeFilter(event.target.value)}
            >
              <option value="all">{t('All units')}</option>
              {tree.nodes.map((unit) => (
                <option key={unit.id} value={unit.id}>
                  {unit.display_name} ({unit.id})
                </option>
              ))}
            </select>
            <div className="ticket-search-box">
              <Search size={12} />
              <input
                type="text"
                className="ticket-search-input"
                placeholder={t('Search tickets…')}
                value={searchQuery}
                onChange={(event) => setSearchQuery(event.target.value)}
              />
            </div>
          </div>
        </div>

        <div className="ticket-board-body">
          <div className="ticket-list-pane">
            {filteredRows.length === 0 ? (
              <div className="empty-state">
                <ClipboardList size={20} />
                <span>{t('No tickets match the current filter.')}</span>
              </div>
            ) : (
              filteredRows.map(({ ticket, depth }) => {
                const displayTitle =
                  (!showOriginal ? translatedText(ticket.title) : null) ?? ticket.title;
                const assigneeName =
                  findUnit(tree, ticket.assignee)?.display_name ?? ticket.assignee;
                const progress = ticket.child_progress;
                const pct =
                  progress.total > 0 ? Math.round((progress.done / progress.total) * 100) : 0;

                return (
                  <button
                    key={ticket.id}
                    type="button"
                    className={`ticket-row ${!creating && selectedId === ticket.id ? 'selected' : ''} status-${ticket.status}`}
                    style={{ paddingLeft: 12 + Math.min(depth, 3) * 18 }}
                    onClick={() => {
                      setCreating(false);
                      setSelectedId(ticket.id);
                    }}
                  >
                    <div className="ticket-row-top">
                      <span className="mono ticket-number">#{ticket.number}</span>
                      <span className={`ticket-status-pill ${ticket.status}`}>
                        {ticketStatusLabel(ticket.status)}
                      </span>
                      <span className={`ticket-priority-tag ${ticket.priority}`}>
                        {ticketPriorityLabel(ticket.priority)}
                      </span>
                      <span className="ticket-row-assignee">{assigneeName}</span>
                    </div>
                    <div className="ticket-row-title" title={ticket.title}>
                      {displayTitle}
                    </div>
                    {(progress.total > 0 || ticket.comment_count > 0) && (
                      <div className="ticket-row-bottom">
                        {progress.total > 0 && (
                          <span className="ticket-progress-wrap">
                            <GitBranch size={11} />
                            <span className="mono tabular">
                              {progress.done}/{progress.total}
                            </span>
                            <span className="ticket-progress-bar">
                              <span
                                className="ticket-progress-fill"
                                style={{ width: `${pct}%` }}
                              />
                            </span>
                          </span>
                        )}
                        {ticket.comment_count > 0 && (
                          <span className="ticket-comment-count mono tabular">
                            <MessageSquare size={10} />
                            {ticket.comment_count}
                          </span>
                        )}
                      </div>
                    )}
                  </button>
                );
              })
            )}
          </div>

          <div className="ticket-detail-pane">
            {creating ? (
              <form className="ticket-create-form" onSubmit={(event) => void handleCreateSubmit(event)}>
                <div className="ticket-detail-header">
                  <h3>
                    {draftParent
                      ? t('New child ticket under #{number}', { number: draftParent.number })
                      : t('Create ticket')}
                  </h3>
                  <button
                    type="button"
                    className="btn sm"
                    onClick={() => setCreating(false)}
                  >
                    {t('Cancel')}
                  </button>
                </div>

                {draftParent && (
                  <div className="ticket-parent-banner">
                    <GitBranch size={12} />
                    <span>
                      #{draftParent.number} {translatedText(draftParent.title) ?? draftParent.title}
                    </span>
                    <button
                      type="button"
                      className="btn sm icon-only"
                      aria-label={t('Detach parent')}
                      onClick={() => setDraftParentId(null)}
                    >
                      <X size={11} />
                    </button>
                  </div>
                )}

                {formError && <div className="native-input-notice error">{formError}</div>}

                <label className="field-label">
                  <span>{t('Title')}</span>
                  <input
                    type="text"
                    className="studio-input"
                    required
                    maxLength={200}
                    placeholder={
                      translationEnabled
                        ? t('Describe the task in Chinese (auto-translated to English for the unit)')
                        : t('Short summary of the work order')
                    }
                    value={draftTitle}
                    onChange={(event) => setDraftTitle(event.target.value)}
                  />
                </label>

                <div className="ticket-form-grid">
                  <label className="field-label">
                    <span>{t('Assignee')}</span>
                    <select
                      className="control-select"
                      value={draftAssignee}
                      onChange={(event) => setDraftAssignee(event.target.value as NodeId)}
                    >
                      {tree.nodes.map((unit) => (
                        <option key={unit.id} value={unit.id}>
                          {unit.display_name} ({unit.id})
                        </option>
                      ))}
                    </select>
                  </label>
                  <label className="field-label">
                    <span>{t('Priority')}</span>
                    <select
                      className="control-select"
                      value={draftPriority}
                      onChange={(event) => setDraftPriority(event.target.value as TicketPriority)}
                    >
                      {TICKET_PRIORITIES.map((priority) => (
                        <option key={priority} value={priority}>
                          {ticketPriorityLabel(priority)}
                        </option>
                      ))}
                    </select>
                  </label>
                </div>

                <label className="field-label">
                  <span>{t('Description')}</span>
                  <textarea
                    className="studio-textarea ticket-desc-textarea"
                    rows={5}
                    placeholder={
                      translationEnabled
                        ? t('Optional details, acceptance criteria, or context in Chinese…')
                        : t('Optional details or acceptance criteria…')
                    }
                    value={draftDescription}
                    onChange={(event) => setDraftDescription(event.target.value)}
                  />
                </label>

                {translationEnabled && (
                  <label className="control-check ticket-raw-check">
                    <input
                      type="checkbox"
                      checked={sendRaw}
                      onChange={(event) => setSendRaw(event.target.checked)}
                    />
                    <span>{t('Submit original text without translating')}</span>
                  </label>
                )}

                <div className="ticket-form-actions">
                  <button
                    type="button"
                    className="btn"
                    onClick={() => setCreating(false)}
                  >
                    {t('Cancel')}
                  </button>
                  <button
                    type="submit"
                    className="btn primary"
                    disabled={!draftTitle.trim() || submitting}
                  >
                    {submitting ? (
                      <>
                        <Loader2 size={12} className="spin" />
                        {t('Creating…')}
                      </>
                    ) : (
                      <>
                        <Plus size={12} />
                        {t('Create ticket')}
                      </>
                    )}
                  </button>
                </div>
              </form>
            ) : selectedTicket ? (
              <div className="ticket-detail-view">
                <div className="ticket-detail-top">
                  <div className="ticket-detail-idrow">
                    <span className="mono ticket-number lg">#{selectedTicket.number}</span>
                    <span className={`ticket-status-pill ${selectedTicket.status}`}>
                      {ticketStatusLabel(selectedTicket.status)}
                    </span>
                    <span className={`ticket-priority-tag ${selectedTicket.priority}`}>
                      {ticketPriorityLabel(selectedTicket.priority)}
                    </span>
                    {selectedParent && (
                      <button
                        type="button"
                        className="ticket-parent-link"
                        onClick={() => setSelectedId(selectedParent.id)}
                      >
                        <GitBranch size={11} />
                        <span>
                          #{selectedParent.number}{' '}
                          {(!showOriginal ? translatedText(selectedParent.title) : null) ??
                            selectedParent.title}
                        </span>
                      </button>
                    )}
                  </div>

                  <div className="pane-actions">
                    {translationEnabled && (
                      <button
                        type="button"
                        className={`btn sm ${showOriginal ? 'primary' : ''}`}
                        onClick={() => setShowOriginal((prev) => !prev)}
                      >
                        <Languages size={12} />
                        {showOriginal ? t('Show translation') : t('Show original English')}
                      </button>
                    )}
                    {selectedTicket.status !== 'cancelled' && (
                      <button
                        type="button"
                        className="btn sm"
                        onClick={() =>
                          openCreateForm({
                            parentId: selectedTicket.id,
                            assignee: selectedTicket.assignee,
                          })
                        }
                      >
                        <GitBranch size={11} />
                        {t('Split child ticket')}
                      </button>
                    )}
                  </div>
                </div>

                <h3 className="ticket-detail-title" title={selectedTicket.title}>
                  {(!showOriginal ? translatedText(selectedTicket.title) : null) ??
                    selectedTicket.title}
                </h3>

                <div className="ticket-detail-controls">
                  <div className="ticket-control-field">
                    <span className="ticket-control-label">{t('Status')}</span>
                    <select
                      className="control-select"
                      aria-label={t('Status')}
                      value={selectedTicket.status}
                      onChange={(event) =>
                        void onUpdateTicket(selectedTicket.id, {
                          status: event.target.value as TicketStatus,
                        })
                      }
                    >
                      {TICKET_STATUSES.map((status) => (
                        <option key={status} value={status}>
                          {ticketStatusLabel(status)}
                        </option>
                      ))}
                    </select>
                  </div>

                  <div className="ticket-control-field">
                    <span className="ticket-control-label">{t('Priority')}</span>
                    <select
                      className="control-select"
                      aria-label={t('Priority')}
                      value={selectedTicket.priority}
                      onChange={(event) =>
                        void onUpdateTicket(selectedTicket.id, {
                          priority: event.target.value as TicketPriority,
                        })
                      }
                    >
                      {TICKET_PRIORITIES.map((priority) => (
                        <option key={priority} value={priority}>
                          {ticketPriorityLabel(priority)}
                        </option>
                      ))}
                    </select>
                  </div>

                  <div className="ticket-control-field">
                    <span className="ticket-control-label">{t('Assignee')}</span>
                    <select
                      className="control-select"
                      aria-label={t('Assignee')}
                      value={selectedTicket.assignee}
                      onChange={(event) =>
                        void onUpdateTicket(selectedTicket.id, {
                          assignee: event.target.value as NodeId,
                        })
                      }
                    >
                      {tree.nodes.map((unit) => (
                        <option key={unit.id} value={unit.id}>
                          {unit.display_name}
                        </option>
                      ))}
                    </select>
                  </div>

                  <button
                    type="button"
                    className="unit-link ticket-jump-unit"
                    onClick={() => {
                      onSelectUnit(selectedTicket.assignee);
                      onClose();
                    }}
                  >
                    {t('Open terminal')}
                  </button>
                </div>

                <div className="ticket-quick-actions">
                  {selectedTicket.status === 'in_review' && (
                    <>
                      <button
                        type="button"
                        className="btn sm success"
                        onClick={() => void onUpdateTicket(selectedTicket.id, { status: 'done' })}
                      >
                        <CheckCircle2 size={12} />
                        {t('Approve & close')}
                      </button>
                      <button
                        type="button"
                        className="btn sm"
                        onClick={() =>
                          void onUpdateTicket(selectedTicket.id, { status: 'in_progress' })
                        }
                      >
                        <RotateCcw size={12} />
                        {t('Return for changes')}
                      </button>
                    </>
                  )}
                  {selectedTicket.status === 'open' && (
                    <button
                      type="button"
                      className="btn sm primary"
                      onClick={() =>
                        void onUpdateTicket(selectedTicket.id, { status: 'in_progress' })
                      }
                    >
                      {t('Mark in progress')}
                    </button>
                  )}
                  {(selectedTicket.status === 'done' || selectedTicket.status === 'cancelled') && (
                    <button
                      type="button"
                      className="btn sm"
                      onClick={() => void onUpdateTicket(selectedTicket.id, { status: 'open' })}
                    >
                      <RotateCcw size={12} />
                      {t('Reopen')}
                    </button>
                  )}
                  <span className="ticket-created-meta">
                    {t('Created by {actor} · {time}', {
                      actor: formatTicketActor(tree, selectedTicket.created_by),
                      time: formatMoment(selectedTicket.created_at, now, locale),
                    })}
                  </span>
                </div>

                <div className="ticket-detail-scroll">
                  <section className="ticket-section">
                    <h4>{t('Description')}</h4>
                    {selectedTicket.description ? (
                      <p className="ticket-description-body">
                        {(!showOriginal ? translatedText(selectedTicket.description) : null) ??
                          selectedTicket.description}
                      </p>
                    ) : (
                      <p className="ticket-empty-note">{t('No description provided.')}</p>
                    )}
                  </section>

                  {(selectedChildren.length > 0 || selectedTicket.child_progress.total > 0) && (
                    <section className="ticket-section">
                      <div className="ticket-section-head">
                        <h4>
                          {t('Child tickets ({done}/{total})', {
                            done: selectedTicket.child_progress.done,
                            total: selectedTicket.child_progress.total,
                          })}
                        </h4>
                        <button
                          type="button"
                          className="btn sm"
                          onClick={() =>
                            openCreateForm({
                              parentId: selectedTicket.id,
                              assignee: selectedTicket.assignee,
                            })
                          }
                        >
                          <Plus size={11} />
                          {t('Add child')}
                        </button>
                      </div>
                      <div className="ticket-children-list">
                        {selectedChildren.map((child) => (
                          <button
                            key={child.id}
                            type="button"
                            className="ticket-child-item"
                            onClick={() => setSelectedId(child.id)}
                          >
                            <span className="mono ticket-number">#{child.number}</span>
                            <span className={`ticket-status-pill ${child.status}`}>
                              {ticketStatusLabel(child.status)}
                            </span>
                            <span className="ticket-child-title">
                              {(!showOriginal ? translatedText(child.title) : null) ?? child.title}
                            </span>
                            <span className="ticket-row-assignee">
                              {findUnit(tree, child.assignee)?.display_name ?? child.assignee}
                            </span>
                          </button>
                        ))}
                      </div>
                    </section>
                  )}

                  <section className="ticket-section">
                    <h4>
                      {t('Comments ({count})', {
                        count: Math.max(selectedComments.length, selectedTicket.comment_count),
                      })}
                    </h4>
                    {detailLoading && selectedComments.length === 0 ? (
                      <p className="ticket-empty-note">{t('Loading…')}</p>
                    ) : selectedComments.length === 0 ? (
                      <p className="ticket-empty-note">{t('No comments yet.')}</p>
                    ) : (
                      <div className="ticket-comment-list">
                        {selectedComments.map((comment) => (
                          <article key={comment.id} className="ticket-comment-card">
                            <header className="ticket-comment-header">
                              <strong>{formatTicketActor(tree, comment.author)}</strong>
                              <time className="message-time" dateTime={comment.created_at}>
                                {formatMoment(comment.created_at, now, locale)}
                              </time>
                            </header>
                            <p className="ticket-comment-body">
                              {(!showOriginal ? translatedText(comment.body) : null) ??
                                comment.body}
                            </p>
                          </article>
                        ))}
                      </div>
                    )}
                  </section>
                </div>

                <div className="ticket-comment-composer">
                  {formError && <div className="native-input-notice error">{formError}</div>}
                  <textarea
                    className="studio-textarea ticket-comment-input"
                    rows={2}
                    value={commentDraft}
                    readOnly={postingComment}
                    placeholder={
                      translationEnabled
                        ? t('Add a comment in Chinese — Enter translates & posts, Ctrl+Enter raw')
                        : t('Add a comment — Enter posts, Shift+Enter newline')
                    }
                    onChange={(event) => setCommentDraft(event.target.value)}
                    onKeyDown={handleCommentKeyDown}
                  />
                  <div className="ticket-comment-actions">
                    {translationEnabled && (
                      <button
                        type="button"
                        className="btn sm"
                        disabled={!commentDraft.trim() || postingComment}
                        onClick={() => void submitComment(true)}
                      >
                        {t('Send as typed')}
                      </button>
                    )}
                    <button
                      type="button"
                      className="btn sm primary"
                      disabled={!commentDraft.trim() || postingComment}
                      onClick={() => void submitComment(false)}
                    >
                      {postingComment ? (
                        <Loader2 size={11} className="spin" />
                      ) : (
                        <SendHorizontal size={11} />
                      )}
                      {t('Post comment')}
                    </button>
                  </div>
                </div>
              </div>
            ) : (
              <div className="empty-state ticket-empty-detail">
                <ClipboardList size={22} />
                <span>{t('Select a ticket or create a new one.')}</span>
                <button type="button" className="btn primary" onClick={() => openCreateForm()}>
                  <Plus size={13} />
                  {t('New ticket')}
                </button>
              </div>
            )}
          </div>
        </div>
      </div>
    </div>
  );
}
