import { useState } from 'react';
import {
  Activity,
  ArrowDown,
  ArrowLeftRight,
  ArrowUp,
  MessagesSquare,
  ScrollText,
  UserRound,
  type LucideIcon,
} from 'lucide-react';
import type { NodeId } from '../domain/identifiers';
import type { MessageDirection, UnitMessage } from '../domain/message';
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
import { RuntimeBadge } from './RuntimeBadge';
import { UnitTextPanel } from './UnitTextPanel';

const DIRECTION_ICON: Record<MessageDirection, LucideIcon> = {
  up: ArrowUp,
  down: ArrowDown,
  across: ArrowLeftRight,
};

function directionTitle(direction: MessageDirection): string {
  switch (direction) {
    case 'up':
      return t('To its superior');
    case 'down':
      return t('To a subordinate');
    case 'across':
      return t('To a peer');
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

export interface UnitInspectorProps {
  readonly tree: UnitTree;
  readonly node: UnitNode;
  readonly messages: readonly UnitMessage[];
  readonly charter: UnitCharter | null;
  readonly onSelectNode: (nodeId: NodeId) => void;
  readonly onChangeAgent: (node: UnitNode, agent: string) => void;
  readonly onChangeCodexAppListing: (node: UnitNode, listed: boolean) => void;
  readonly onSaveCharter: (node: UnitNode, charterMd: string) => Promise<boolean>;
  readonly onSaveInstructions: (node: UnitNode, instructionsMd: string) => Promise<boolean>;
}

export function UnitInspector({
  tree,
  node,
  messages,
  charter,
  onSelectNode,
  onChangeAgent,
  onChangeCodexAppListing,
  onSaveCharter,
  onSaveInstructions,
}: UnitInspectorProps) {
  const now = new Date();
  const locale = uiLanguage();
  const superior = findUnit(tree, node.parent_id);

  function unitLink(nodeId: NodeId) {
    const unit = findUnit(tree, nodeId);
    if (!unit) return <span className="mono">{nodeId}</span>;
    return (
      <button type="button" className="unit-link" onClick={() => onSelectNode(unit.id)}>
        {unit.display_name}
      </button>
    );
  }

  return (
    <aside className="right-pane">
      <section className="inspector-section">
        <div className="pane-header">
          <span className="pane-title">
            <Activity size={12} />
            {t('Status')}
          </span>
          <RuntimeBadge state={node.runtime_state} />
        </div>
        <div className="status-body">
          <p className={node.status_summary ? 'status-summary' : 'status-summary none'}>
            {node.status_summary ?? t('This unit has not reported what it is doing.')}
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
              <AgentControl key={`${node.id}:${node.agent ?? ''}`} node={node} onChangeAgent={onChangeAgent} />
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
            <dt>{t('Superior')}</dt>
            <dd>{superior ? unitLink(superior.id) : t('BOSS')}</dd>
            <dt>{t('Subordinates')}</dt>
            <dd>
              {node.children.length === 0
                ? t('none')
                : node.children.map((childId) => <span key={childId}>{unitLink(childId)}</span>)}
            </dd>
          </dl>
        </div>
      </section>

      <section className="inspector-section grow">
        <div className="pane-header">
          <span className="pane-title">
            <MessagesSquare size={12} />
            {t('Recent messages')}
          </span>
          <span className="pane-count tabular">{messages.length}</span>
        </div>
        <div className="pane-scroll">
          {messages.length === 0 ? (
            <div className="empty-state">
              <span>{t('No messages from or to this unit yet.')}</span>
            </div>
          ) : (
            messages.map((message) => (
              <article key={message.id} className={`message-item ${message.direction}`}>
                <header className="message-route">
                  <DirectionMark direction={message.direction} />
                  {unitLink(message.from_node)}
                  <span className="message-arrow">→</span>
                  {unitLink(message.to_node)}
                  <time className="message-time" dateTime={message.created_at}>
                    {formatMoment(message.created_at, now, locale)}
                  </time>
                </header>
                <p className="message-body">{message.body}</p>
              </article>
            ))
          )}
        </div>
      </section>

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
    </aside>
  );
}
