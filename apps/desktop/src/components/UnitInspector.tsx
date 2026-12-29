import { useEffect, useState } from 'react';
import {
  Activity,
  ArrowDown,
  ArrowLeftRight,
  ArrowUp,
  ClipboardList,
  FileText,
  Languages,
  MessagesSquare,
  ScrollText,
  ShieldAlert,
  UserRound,
  type LucideIcon,
} from 'lucide-react';
import type { TranslationSession } from '../app/workstationSessionTypes';
import type { NodeId } from '../domain/identifiers';
import type { MessageDirection, UnitMessage } from '../domain/message';
import { isTicketActive, type Ticket } from '../domain/ticket';
import {
  AGENT_KINDS,
  findUnit,
  isUnitRunning,
  type UnitCharter,
  type UnitNode,
  type UnitTree,
} from '../domain/tree';
import { t, uiLanguage } from '../i18n/translate';
import { formatMoment } from '../rules/timeDisplay';
import { documentRequestKey } from '../state/translationState';
import { DocTranslationPanel } from './DocTranslationPanel';
import { ReplyTranslationPanel } from './ReplyTranslationPanel';
import { RuntimeBadge } from './RuntimeBadge';
import type { TicketBoardLaunchState } from './TicketBoardOverlay';
import { UnitTextPanel } from './UnitTextPanel';
import { UnitTicketsPanel } from './UnitTicketsPanel';

export type InspectorTab = 'replies' | 'tickets' | 'messages' | 'charter' | 'docs';

const DIRECTION_ICON: Record<MessageDirection, LucideIcon> = {
  up: ArrowUp,
  down: ArrowDown,
  across: ArrowLeftRight,
  audit: ShieldAlert,
};

function directionTitle(direction: MessageDirection): string {
  switch (direction) {
    case 'up':
      return t('To its superior');
    case 'down':
      return t('To a subordinate');
    case 'across':
      return t('To a peer');
    case 'audit':
      return t('Auditor correction');
  }
}

function DirectionMark({ direction }: { readonly direction: MessageDirection }) {
  const Icon = DIRECTION_ICON[direction];
  return (
    <span className="message-direction" title={directionTitle(direction)}>
      <Icon size={12} />
    </span>
  );
}

interface AgentControlProps {
  readonly node: UnitNode;
  readonly onChangeAgent: (node: UnitNode, agent: string) => void;
}

function AgentControl({ node, onChangeAgent }: AgentControlProps) {
  const [pendingAgent, setPendingAgent] = useState<string | null>(null);
  const running = isUnitRunning(node);
  const options = [...new Set([...(node.agent ? [node.agent] : []), ...AGENT_KINDS])];

  function handleSelect(nextAgent: string) {
    if (!nextAgent || nextAgent === node.agent) {
      setPendingAgent(null);
      return;
    }
    if (running) {
      setPendingAgent(nextAgent);
      return;
    }
    onChangeAgent(node, nextAgent);
  }

  return (
    <div className="agent-control">
      <select
        className="control-select"
        aria-label={t('Agent')}
        title={t(
          'Which agent runs this unit. Changing it while the unit runs ends that conversation and starts the new agent.',
        )}
        value={pendingAgent ?? node.agent ?? ''}
        onChange={(event) => handleSelect(event.target.value)}
        onKeyDown={(event) => {
          if (event.key === 'Escape' && pendingAgent !== null) {
            setPendingAgent(null);
          }
        }}
      >
        {options.map((kind) => (
          <option key={kind} value={kind}>
            {kind}
          </option>
        ))}
      </select>
      {pendingAgent !== null && (
        <div className="agent-confirm" role="alert">
          <span className="agent-confirm-text">
            {t('Restart this unit with {agent}? Its current conversation will end.', {
              agent: pendingAgent,
            })}
          </span>
          <div className="agent-confirm-actions">
            <button
              type="button"
              className="btn sm danger"
              onClick={() => {
                const chosen = pendingAgent;
                setPendingAgent(null);
                onChangeAgent(node, chosen);
              }}
            >
              {t('Switch')}
            </button>
            <button type="button" className="btn sm" onClick={() => setPendingAgent(null)}>
              {t('Cancel')}
            </button>
          </div>
        </div>
      )}
    </div>
  );
}

interface ModelControlProps {
  readonly node: UnitNode;
  readonly onChangeModel: (node: UnitNode, model: string | null) => void;
}

function ModelControl({ node, onChangeModel }: ModelControlProps) {
  const currentModel = node.model ?? '';
  const [draft, setDraft] = useState(currentModel);
  const [pendingModel, setPendingModel] = useState<string | null | undefined>(undefined);
  const running = isUnitRunning(node);

  const normalizedDraft = draft.trim();
  const nextValue = normalizedDraft.length > 0 ? normalizedDraft : null;
  const isDirty = nextValue !== node.model;

  function requestChange(targetModel: string | null) {
    if (targetModel === node.model) {
      setPendingModel(undefined);
      setDraft(currentModel);
      return;
    }
    if (running) {
      setPendingModel(targetModel);
      return;
    }
    onChangeModel(node, targetModel);
  }

  return (
    <div className="agent-control">
      <div className="model-input-row">
        <input
          type="text"
          className="control-input"
          aria-label={t('Model')}
          title={t(
            'Optional model override for this unit only. Changing it while the unit runs restarts it in the same conversation without changing any other unit.',
          )}
          placeholder={t('Agent default')}
          value={draft}
          onChange={(event) => {
            setDraft(event.target.value);
            if (pendingModel !== undefined) setPendingModel(undefined);
          }}
          onKeyDown={(event) => {
            if (event.key === 'Enter' && isDirty) {
              event.preventDefault();
              requestChange(nextValue);
            } else if (event.key === 'Escape') {
              setDraft(currentModel);
              setPendingModel(undefined);
            }
          }}
        />
        {isDirty && (
          <button
            type="button"
            className="btn sm primary"
            onClick={() => requestChange(nextValue)}
          >
            {t('Apply')}
          </button>
        )}
        {!isDirty && node.model !== null && (
          <button
            type="button"
            className="btn sm"
            title={t('Reset to default')}
            onClick={() => {
              setDraft('');
              requestChange(null);
            }}
          >
            {t('Reset to default')}
          </button>
        )}
      </div>
      {pendingModel !== undefined && (
        <div className="agent-confirm" role="alert">
          <span className="agent-confirm-text">
            {pendingModel !== null
              ? t('Restart this unit with model {model}? Its conversation will continue.', {
                  model: pendingModel,
                })
              : t('Restart this unit with the default model? Its conversation will continue.')}
          </span>
          <div className="agent-confirm-actions">
            <button
              type="button"
              className="btn sm primary"
              onClick={() => {
                const chosen = pendingModel;
                setPendingModel(undefined);
                onChangeModel(node, chosen);
              }}
            >
              {t('Switch')}
            </button>
            <button
              type="button"
              className="btn sm"
              onClick={() => {
                setPendingModel(undefined);
                setDraft(currentModel);
              }}
            >
              {t('Cancel')}
            </button>
          </div>
        </div>
      )}
    </div>
  );
}

function MessageCard({
  message,
  translatedBody,
  translationEnabled,
  now,
  locale,
  unitLink,
}: {
  readonly message: UnitMessage;
  readonly translatedBody: string | null;
  readonly translationEnabled: boolean;
  readonly now: Date;
  readonly locale: string;
  readonly unitLink: (nodeId: NodeId) => React.ReactNode;
}) {
  const [showOriginal, setShowOriginal] = useState(false);
  const hasTranslation = translationEnabled && translatedBody !== null && translatedBody.length > 0;
  const displayBody = hasTranslation && !showOriginal ? translatedBody! : message.body;

  return (
    <article className={`message-item ${message.direction}`}>
      <header className="message-route">
        <DirectionMark direction={message.direction} />
        {unitLink(message.from_node)}
        <span className="message-arrow">→</span>
        {unitLink(message.to_node)}
        <time className="message-time" dateTime={message.created_at}>
          {formatMoment(message.created_at, now, locale)}
        </time>
        {hasTranslation && (
          <button
            type="button"
            className="btn sm icon-only"
            title={showOriginal ? t('Show translation') : t('Show original English')}
            aria-label={showOriginal ? t('Show translation') : t('Show original English')}
            onClick={() => setShowOriginal((prev) => !prev)}
          >
            <Languages size={11} />
          </button>
        )}
      </header>
      <p className="message-body" title={hasTranslation && !showOriginal ? message.body : undefined}>
        {displayBody}
      </p>
    </article>
  );
}

export interface UnitInspectorProps {
  readonly tree: UnitTree;
  readonly node: UnitNode;
  readonly messages: readonly UnitMessage[];
  readonly tickets: readonly Ticket[];
  readonly charter: UnitCharter | null;
  readonly translation: TranslationSession;
  readonly activeTab: InspectorTab;
  readonly onChangeTab: (tab: InspectorTab) => void;
  readonly onOpenTicketBoard: (launch: TicketBoardLaunchState) => void;
  readonly selectedDocPath: string | null;
  readonly onSelectDocPath: (relPath: string) => void;
  readonly onSelectNode: (nodeId: NodeId) => void;
  readonly onChangeAgent: (node: UnitNode, agent: string) => void;
  readonly onChangeModel: (node: UnitNode, model: string | null) => void;
  readonly onChangeCodexAppListing: (node: UnitNode, listed: boolean) => void;
  readonly onSaveCharter: (node: UnitNode, charterMd: string) => Promise<boolean>;
  readonly onSaveInstructions: (node: UnitNode, instructionsMd: string) => Promise<boolean>;
  readonly onError: (text: string) => void;
}

export function UnitInspector({
  tree,
  node,
  messages,
  tickets,
  charter,
  translation,
  activeTab,
  onChangeTab,
  onOpenTicketBoard,
  selectedDocPath,
  onSelectDocPath,
  onSelectNode,
  onChangeAgent,
  onChangeModel,
  onChangeCodexAppListing,
  onSaveCharter,
  onSaveInstructions,
  onError,
}: UnitInspectorProps) {
  const now = new Date();
  const locale = uiLanguage();
  const superior = findUnit(tree, node.parent_id);
  const translationEnabled = translation.enabled;

  // On-demand translation for messages only when the Messages tab is visible in translation mode.
  useEffect(() => {
    if (!translationEnabled || activeTab !== 'messages' || messages.length === 0) return;
    translation.ensureTextsTranslated(
      messages.map((message) => message.body),
      'background',
    );
  }, [translationEnabled, activeTab, messages, translation]);

  // On-demand translation for charter and instructions when the Charter tab is visible.
  const charterKey = documentRequestKey({ kind: 'charter', node_id: node.id });
  const instructionsKey = documentRequestKey({ kind: 'instructions', node_id: node.id });
  const charterTranslated = translation.state.documentsByKey.get(charterKey) ?? null;
  const instructionsTranslated = translation.state.documentsByKey.get(instructionsKey) ?? null;
  const charterLoading = translation.state.loadingDocumentKeys.has(charterKey);
  const instructionsLoading = translation.state.loadingDocumentKeys.has(instructionsKey);
  const charterError = translation.state.documentErrorsByKey.get(charterKey) ?? null;
  const instructionsError = translation.state.documentErrorsByKey.get(instructionsKey) ?? null;

  useEffect(() => {
    if (!translationEnabled || activeTab !== 'charter' || !charter) return;
    if (charter.charter_md && !charterTranslated && !charterLoading && !charterError) {
      translation.requestDocumentTranslation({ kind: 'charter', node_id: node.id });
    }
    if (
      charter.instructions_md &&
      !instructionsTranslated &&
      !instructionsLoading &&
      !instructionsError
    ) {
      translation.requestDocumentTranslation({ kind: 'instructions', node_id: node.id });
    }
  }, [
    translationEnabled,
    activeTab,
    charter,
    node.id,
    charterTranslated,
    instructionsTranslated,
    charterLoading,
    instructionsLoading,
    charterError,
    instructionsError,
    translation,
  ]);

  const docKey = selectedDocPath
    ? documentRequestKey({ kind: 'file', rel_path: selectedDocPath })
    : null;
  const selectedDoc = docKey ? (translation.state.documentsByKey.get(docKey) ?? null) : null;
  const selectedDocLoading = docKey ? translation.state.loadingDocumentKeys.has(docKey) : false;
  const selectedDocError = docKey
    ? (translation.state.documentErrorsByKey.get(docKey) ?? null)
    : null;

  useEffect(() => {
    if (!translationEnabled || activeTab !== 'docs' || !selectedDocPath) return;
    if (!selectedDoc && !selectedDocLoading && !selectedDocError) {
      translation.requestDocumentTranslation({ kind: 'file', rel_path: selectedDocPath });
    }
  }, [
    translationEnabled,
    activeTab,
    selectedDocPath,
    selectedDoc,
    selectedDocLoading,
    selectedDocError,
    translation,
  ]);

  function unitLink(nodeId: NodeId) {
    const unit = findUnit(tree, nodeId);
    if (!unit) return <span className="mono">{nodeId}</span>;
    return (
      <button type="button" className="unit-link" onClick={() => onSelectNode(unit.id)}>
        {unit.display_name}
      </button>
    );
  }

  const originalSummary = node.status_summary;
  const translatedSummary =
    translationEnabled && originalSummary
      ? (translation.state.textCache.get(originalSummary.trim()) ?? null)
      : null;

  const statusSection = (
    <section className="inspector-section">
      <div className="pane-header">
        <span className="pane-title">
          <Activity size={12} />
          {t('Status')}
        </span>
        <RuntimeBadge state={node.runtime_state} />
      </div>
      <div className="status-body">
        <p
          className={originalSummary ? 'status-summary' : 'status-summary none'}
          title={translatedSummary && originalSummary ? originalSummary : undefined}
        >
          {translatedSummary ?? originalSummary ?? t('This unit has not reported what it is doing.')}
        </p>
        {node.status_at && (
          <span className="status-meta">
            {t('Reported {time}', { time: formatMoment(node.status_at, now, locale) })}
          </span>
        )}
        <dl className="status-facts">
          <dt>{t('ID')}</dt>
          <dd className="mono">{node.id}</dd>
          <dt>{t('Directory')}</dt>
          <dd className="mono">{node.rel_dir ? `${node.rel_dir}/` : './'}</dd>
          <dt>{t('PTY')}</dt>
          <dd className="mono">{node.active_pty_id ?? '—'}</dd>
          <dt>{t('Session')}</dt>
          <dd className="mono">{node.session_id ?? '—'}</dd>
          <dt>{t('Inbox')}</dt>
          <dd className="mono tabular">{node.queued_terminal_messages}</dd>
          <dt>{t('Agent')}</dt>
          <dd>
            <AgentControl
              key={`${node.id}:${node.agent ?? ''}`}
              node={node}
              onChangeAgent={onChangeAgent}
            />
          </dd>
          <dt>{t('Model')}</dt>
          <dd>
            <ModelControl
              key={`${node.id}:${node.agent ?? ''}:${node.model ?? ''}`}
              node={node}
              onChangeModel={onChangeModel}
            />
          </dd>
          {node.agent === 'codex' && (
            <>
              <dt>{t('Codex app')}</dt>
              <dd>
                <label
                  className="control-check"
                  title={t(
                    "Whether this unit's conversation shows in your own Codex app, which also carries it to your other devices. Takes effect when the unit next starts; a conversation the app already shows stays there.",
                  )}
                >
                  <input
                    type="checkbox"
                    checked={node.listed_in_codex_app}
                    onChange={(event) => onChangeCodexAppListing(node, event.target.checked)}
                  />
                  {t('Show there')}
                </label>
              </dd>
            </>
          )}
          {node.role === 'auditor' ? (
            <>
              <dt>{t('Role')}</dt>
              <dd>{t('Independent auditor (BOSS only)')}</dd>
            </>
          ) : (
            <>
              <dt>{t('Superior')}</dt>
              <dd>{superior ? unitLink(superior.id) : t('BOSS')}</dd>
              <dt>{t('Subordinates')}</dt>
              <dd>
                {node.children.length === 0
                  ? t('none')
                  : node.children.map((childId) => <span key={childId}>{unitLink(childId)}</span>)}
              </dd>
            </>
          )}
        </dl>
      </div>
    </section>
  );

  const unitActiveTicketCount = tickets.filter(
    (ticket) => ticket.assignee === node.id && isTicketActive(ticket.status),
  ).length;

  // English mode: clean 3-tab inspector with zero translation residue.
  if (!translationEnabled) {
    const englishTab =
      activeTab === 'tickets' || activeTab === 'charter' ? activeTab : 'messages';
    return (
      <aside className="right-pane">
        {statusSection}

        <div className="inspector-tabs" role="tablist" aria-label={t('Inspector views')}>
          <button
            type="button"
            role="tab"
            aria-selected={englishTab === 'messages'}
            className={`inspector-tab ${englishTab === 'messages' ? 'selected' : ''}`}
            onClick={() => onChangeTab('messages')}
          >
            <MessagesSquare size={12} />
            {t('Messages')}
            {messages.length > 0 && <span className="tab-count tabular">{messages.length}</span>}
          </button>
          <button
            type="button"
            role="tab"
            aria-selected={englishTab === 'tickets'}
            className={`inspector-tab ${englishTab === 'tickets' ? 'selected' : ''}`}
            onClick={() => onChangeTab('tickets')}
          >
            <ClipboardList size={12} />
            {t('Tickets')}
            {unitActiveTicketCount > 0 && (
              <span className="tab-count tabular">{unitActiveTicketCount}</span>
            )}
          </button>
          <button
            type="button"
            role="tab"
            aria-selected={englishTab === 'charter'}
            className={`inspector-tab ${englishTab === 'charter' ? 'selected' : ''}`}
            onClick={() => onChangeTab('charter')}
          >
            <ScrollText size={12} />
            {t('Charter')}
          </button>
        </div>

        {englishTab === 'messages' && (
          <div className="translation-tab-body">
            <div className="pane-scroll">
              {messages.length === 0 ? (
                <div className="empty-state">
                  <span>{t('No messages from or to this unit yet.')}</span>
                </div>
              ) : (
                messages.map((message) => (
                  <MessageCard
                    key={message.id}
                    message={message}
                    translatedBody={null}
                    translationEnabled={false}
                    now={now}
                    locale={locale}
                    unitLink={unitLink}
                  />
                ))
              )}
            </div>
          </div>
        )}

        {englishTab === 'tickets' && (
          <UnitTicketsPanel
            tree={tree}
            node={node}
            tickets={tickets}
            translation={translation}
            onOpenTicketBoard={onOpenTicketBoard}
          />
        )}

        {englishTab === 'charter' && (
          <div className="translation-tab-body charter-stack">
            <UnitTextPanel
              key={`charter:${node.id}`}
              icon={<ScrollText size={12} />}
              title={t('Charter')}
              audience={t('what it is responsible for; shown to it and the units below it')}
              text={charter ? charter.charter_md : undefined}
              emptyText={t('This unit has no charter.')}
              onSave={(charterMd) => onSaveCharter(node, charterMd)}
            />
            <UnitTextPanel
              key={`instructions:${node.id}`}
              icon={<UserRound size={12} />}
              title={t('Instructions')}
              audience={t('what you ask of this unit; shown to it alone')}
              text={charter ? charter.instructions_md : undefined}
              emptyText={t('Nothing is asked of this unit alone.')}
              onSave={(instructionsMd) => onSaveInstructions(node, instructionsMd)}
            />
          </div>
        )}
      </aside>
    );
  }

  const repliesSnapshot = translation.state.repliesByNode.get(node.id) ?? null;
  const bossExchanges = translation.state.bossExchangesByNode.get(node.id) ?? [];

  return (
    <aside className="right-pane">
      {statusSection}

      <div className="inspector-tabs" role="tablist" aria-label={t('Inspector views')}>
        <button
          type="button"
          role="tab"
          aria-selected={activeTab === 'replies'}
          className={`inspector-tab ${activeTab === 'replies' ? 'selected' : ''}`}
          onClick={() => onChangeTab('replies')}
        >
          <Languages size={12} />
          {t('Translations')}
        </button>
        <button
          type="button"
          role="tab"
          aria-selected={activeTab === 'tickets'}
          className={`inspector-tab ${activeTab === 'tickets' ? 'selected' : ''}`}
          onClick={() => onChangeTab('tickets')}
        >
          <ClipboardList size={12} />
          {t('Tickets')}
          {unitActiveTicketCount > 0 && (
            <span className="tab-count tabular">{unitActiveTicketCount}</span>
          )}
        </button>
        <button
          type="button"
          role="tab"
          aria-selected={activeTab === 'messages'}
          className={`inspector-tab ${activeTab === 'messages' ? 'selected' : ''}`}
          onClick={() => onChangeTab('messages')}
        >
          <MessagesSquare size={12} />
          {t('Messages')}
          {messages.length > 0 && <span className="tab-count tabular">{messages.length}</span>}
        </button>
        <button
          type="button"
          role="tab"
          aria-selected={activeTab === 'charter'}
          className={`inspector-tab ${activeTab === 'charter' ? 'selected' : ''}`}
          onClick={() => onChangeTab('charter')}
        >
          <ScrollText size={12} />
          {t('Charter')}
        </button>
        <button
          type="button"
          role="tab"
          aria-selected={activeTab === 'docs'}
          className={`inspector-tab ${activeTab === 'docs' ? 'selected' : ''}`}
          onClick={() => onChangeTab('docs')}
        >
          <FileText size={12} />
          {t('Docs')}
        </button>
      </div>

      {activeTab === 'replies' && (
        <ReplyTranslationPanel
          snapshot={repliesSnapshot}
          exchanges={bossExchanges}
          onRefresh={() => translation.loadReplies(node.id)}
          onError={onError}
        />
      )}

      {activeTab === 'tickets' && (
        <UnitTicketsPanel
          tree={tree}
          node={node}
          tickets={tickets}
          translation={translation}
          onOpenTicketBoard={onOpenTicketBoard}
        />
      )}

      {activeTab === 'messages' && (
        <div className="translation-tab-body">
          <div className="pane-scroll">
            {messages.length === 0 ? (
              <div className="empty-state">
                <span>{t('No messages from or to this unit yet.')}</span>
              </div>
            ) : (
              messages.map((message) => (
                <MessageCard
                  key={message.id}
                  message={message}
                  translatedBody={translation.state.textCache.get(message.body.trim()) ?? null}
                  translationEnabled={true}
                  now={now}
                  locale={locale}
                  unitLink={unitLink}
                />
              ))
            )}
          </div>
        </div>
      )}

      {activeTab === 'charter' && (
        <div className="translation-tab-body charter-stack">
          <UnitTextPanel
            key={`charter:${node.id}`}
            icon={<ScrollText size={12} />}
            title={t('Charter')}
            audience={t('what it is responsible for; shown to it and the units below it')}
            text={charter ? charter.charter_md : undefined}
            emptyText={t('This unit has no charter.')}
            onSave={(charterMd) => onSaveCharter(node, charterMd)}
            translationEnabled={true}
            translatedDoc={charterTranslated}
            translationLoading={charterLoading}
            translationError={charterError}
            onRefreshTranslation={() =>
              translation.requestDocumentTranslation({
                kind: 'charter',
                node_id: node.id,
                refresh: true,
              })
            }
            onTranslateToEnglish={(nativeText) => translation.translateToEnglish(nativeText)}
            onError={onError}
          />
          <UnitTextPanel
            key={`instructions:${node.id}`}
            icon={<UserRound size={12} />}
            title={t('Instructions')}
            audience={t('what you ask of this unit; shown to it alone')}
            text={charter ? charter.instructions_md : undefined}
            emptyText={t('Nothing is asked of this unit alone.')}
            onSave={(instructionsMd) => onSaveInstructions(node, instructionsMd)}
            translationEnabled={true}
            translatedDoc={instructionsTranslated}
            translationLoading={instructionsLoading}
            translationError={instructionsError}
            onRefreshTranslation={() =>
              translation.requestDocumentTranslation({
                kind: 'instructions',
                node_id: node.id,
                refresh: true,
              })
            }
            onTranslateToEnglish={(nativeText) => translation.translateToEnglish(nativeText)}
            onError={onError}
          />
        </div>
      )}

      {activeTab === 'docs' && (
        <DocTranslationPanel
          docs={translation.state.docs}
          docsLoaded={translation.state.docsLoaded}
          selectedPath={selectedDocPath}
          onSelectPath={(relPath) => {
            onSelectDocPath(relPath);
            translation.requestDocumentTranslation({ kind: 'file', rel_path: relPath });
          }}
          document={selectedDoc}
          loading={selectedDocLoading}
          error={selectedDocError}
          onRefreshDoc={(relPath) =>
            translation.requestDocumentTranslation({
              kind: 'file',
              rel_path: relPath,
              refresh: true,
            })
          }
          onRefreshList={translation.loadWorkspaceDocs}
          onError={onError}
        />
      )}
    </aside>
  );
}
