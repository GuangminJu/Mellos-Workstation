import { useState } from 'react';
import {
  AlertTriangle,
  Bot,
  Copy,
  Info,
  Languages,
  RefreshCw,
  UserRound,
} from 'lucide-react';
import type { BossExchange, UnitRepliesSnapshot, UnitReply } from '../domain/translation';
import { t, uiLanguage } from '../i18n/translate';
import { formatMoment } from '../rules/timeDisplay';
import { MarkdownContent } from './MarkdownContent';

export interface ReplyTranslationPanelProps {
  readonly snapshot: UnitRepliesSnapshot | null;
  readonly exchanges: readonly BossExchange[];
  readonly onRefresh: () => void;
  readonly onError: (text: string) => void;
}

type TimelineEntry =
  | { readonly kind: 'boss'; readonly created_at: BossExchange['created_at']; readonly exchange: BossExchange }
  | { readonly kind: 'assistant'; readonly created_at: UnitReply['created_at']; readonly reply: UnitReply };

function mergeTimeline(
  exchanges: readonly BossExchange[],
  replies: readonly UnitReply[],
): readonly TimelineEntry[] {
  const entries: TimelineEntry[] = [
    ...exchanges.map((exchange) => ({
      kind: 'boss' as const,
      created_at: exchange.created_at,
      exchange,
    })),
    ...replies.map((reply) => ({
      kind: 'assistant' as const,
      created_at: reply.created_at,
      reply,
    })),
  ];
  return entries.sort((a, b) => Date.parse(b.created_at) - Date.parse(a.created_at));
}

function ReplyCard({
  reply,
  now,
  locale,
  onError,
}: {
  readonly reply: UnitReply;
  readonly now: Date;
  readonly locale: string;
  readonly onError: (text: string) => void;
}) {
  const [showOriginal, setShowOriginal] = useState(false);
  const hasTranslation = reply.translated_text !== null && reply.translated_text.length > 0;
  const showingTranslation = hasTranslation && !showOriginal;
  const displayedText = showingTranslation ? reply.translated_text! : reply.original_text;

  return (
    <article className="reply-card assistant">
      <header className="reply-card-header">
        <span className="reply-role">
          <Bot size={12} />
          {t('Assistant')}
        </span>
        {reply.translation_status === 'pending' && (
          <span className="reply-badge pending">{t('Translating…')}</span>
        )}
        {reply.translation_status === 'failed' && (
          <span className="reply-badge failed" title={reply.translation_error ?? undefined}>
            {t('Original shown')}
          </span>
        )}
        <time className="message-time" dateTime={reply.created_at}>
          {formatMoment(reply.created_at, now, locale)}
        </time>
        <span className="pane-actions">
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
          <button
            type="button"
            className="btn sm icon-only"
            title={t('Copy text')}
            aria-label={t('Copy text')}
            onClick={() => void navigator.clipboard?.writeText(displayedText)}
          >
            <Copy size={11} />
          </button>
        </span>
      </header>
      <div className="reply-card-body">
        <MarkdownContent text={displayedText} onError={onError} />
      </div>
    </article>
  );
}

function BossExchangeCard({
  exchange,
  now,
  locale,
}: {
  readonly exchange: BossExchange;
  readonly now: Date;
  readonly locale: string;
}) {
  return (
    <article className="reply-card boss">
      <header className="reply-card-header">
        <span className="reply-role">
          <UserRound size={12} />
          {t('You')}
        </span>
        {exchange.interrupted_wait && (
          <span className="reply-badge failed" title={t('Waiting for direct terminal input')}>
            <AlertTriangle size={10} />
          </span>
        )}
        <time className="message-time" dateTime={exchange.created_at}>
          {formatMoment(exchange.created_at, now, locale)}
        </time>
        <button
          type="button"
          className="btn sm icon-only"
          title={t('Copy sent English')}
          aria-label={t('Copy sent English')}
          onClick={() => void navigator.clipboard?.writeText(exchange.english_text)}
        >
          <Copy size={11} />
        </button>
      </header>
      <div className="reply-card-body">
        <p className="reply-native-echo">{exchange.native_text}</p>
        <p className="reply-english-echo mono">{exchange.english_text}</p>
      </div>
    </article>
  );
}

export function ReplyTranslationPanel({
  snapshot,
  exchanges,
  onRefresh,
  onError,
}: ReplyTranslationPanelProps) {
  const now = new Date();
  const locale = uiLanguage();
  const entries = mergeTimeline(exchanges, snapshot?.replies ?? []);

  return (
    <div className="translation-tab-body">
      <div className="translation-subbar">
        <span className="pane-count tabular">
          {t('{count} item(s)', { count: entries.length })}
        </span>
        <button
          type="button"
          className="btn sm icon-only"
          title={t('Refresh replies')}
          aria-label={t('Refresh replies')}
          onClick={onRefresh}
        >
          <RefreshCw size={12} />
        </button>
      </div>

      {snapshot && !snapshot.supported && (
        <div className="translation-inline-banner info">
          <Info size={13} />
          <span>
            {t(
              'This agent does not provide structured reply extraction. Native input and charter/document translation remain available.',
            )}
          </span>
        </div>
      )}

      <div className="pane-scroll">
        {entries.length === 0 ? (
          <div className="empty-state">
            <span>{t('No translated replies for this unit yet.')}</span>
          </div>
        ) : (
          entries.map((entry) =>
            entry.kind === 'boss' ? (
              <BossExchangeCard
                key={entry.exchange.id}
                exchange={entry.exchange}
                now={now}
                locale={locale}
              />
            ) : (
              <ReplyCard
                key={entry.reply.id}
                reply={entry.reply}
                now={now}
                locale={locale}
                onError={onError}
              />
            ),
          )
        )}
      </div>
    </div>
  );
}
