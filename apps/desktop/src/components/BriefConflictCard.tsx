import { useState, type ClipboardEvent } from 'react';
import {
  AlertOctagon,
  AlertTriangle,
  Bookmark,
  ChevronDown,
  ChevronUp,
  Columns2,
  Compass,
  ImagePlus,
  Send,
  ShieldCheck,
  X,
} from 'lucide-react';
import type { Thought } from '../domain/governance';
import { t } from '../i18n/translate';
import {
  extractClipboardImageFile,
  formatByteSize,
  readFileAsScreenshotDraft,
  type PastedScreenshotDraft,
} from '../rules/screenshotClipboard';

export interface BriefConflictCardProps {
  readonly thought: Thought;
  readonly splitActive: boolean;
  readonly onRuleAndNotifyBoth: (
    thought: Thought,
    rulingText: string,
    screenshots: readonly PastedScreenshotDraft[],
  ) => Promise<boolean>;
  readonly onApproveWaiver: (
    thought: Thought,
    rulingText: string,
    screenshots: readonly PastedScreenshotDraft[],
  ) => Promise<boolean>;
  readonly onTrackInWatchlist: (thought: Thought, note: string) => Promise<void>;
  readonly onToggleSplitTerminal: () => void;
  readonly onError: (text: string) => void;
}

export function BriefConflictCard(props: BriefConflictCardProps) {
  const {
    thought,
    splitActive,
    onRuleAndNotifyBoth,
    onApproveWaiver,
    onTrackInWatchlist,
    onToggleSplitTerminal,
    onError,
  } = props;

  const [collapsed, setCollapsed] = useState(false);
  const [rulingText, setRulingText] = useState('');
  const [screenshots, setScreenshots] = useState<readonly PastedScreenshotDraft[]>([]);
  const [submitting, setSubmitting] = useState(false);

  const isRed = thought.level === 'red';
  const conflict = thought.conflict_context;

  async function handlePaste(event: ClipboardEvent<HTMLInputElement>) {
    const imageFile = extractClipboardImageFile(event.clipboardData);
    if (!imageFile) return;
    event.preventDefault();
    try {
      const draft = await readFileAsScreenshotDraft(imageFile);
      setScreenshots((prev) => [...prev, draft]);
    } catch (error) {
      onError(t('Pasted screenshot is unreadable: {error}', { error: error instanceof Error ? error.message : String(error) }));
    }
  }

  async function submitRuling() {
    const text =
      rulingText.trim() ||
      (thought.options[0] ? `${thought.options[0].label} — ${thought.options[0].tradeoff}` : '');
    if (!text) return;
    setSubmitting(true);
    try {
      if (await onRuleAndNotifyBoth(thought, text, screenshots)) {
        setRulingText('');
        setScreenshots([]);
      }
    } finally {
      setSubmitting(false);
    }
  }

  async function submitWaiver() {
    const text = rulingText.trim() || t('Temporary BOSS waiver granted for {category}', { category: thought.category });
    setSubmitting(true);
    try {
      if (await onApproveWaiver(thought, text, screenshots)) {
        setRulingText('');
        setScreenshots([]);
      }
    } finally {
      setSubmitting(false);
    }
  }

  async function submitWatchlist() {
    setSubmitting(true);
    try {
      await onTrackInWatchlist(
        thought,
        rulingText.trim() || t('Tracked in non-blocking watchlist by BOSS'),
      );
      setRulingText('');
    } finally {
      setSubmitting(false);
    }
  }

  return (
    <section
      className={`brief-card ${isRed ? 'red' : 'yellow'}`}
      aria-label={t('3-Second Brief and Conflict Comparison Card')}
    >
      <div style={{ display: 'flex', alignItems: 'center', justifyContent: 'space-between', gap: 10 }}>
        <div style={{ display: 'flex', alignItems: 'center', gap: 8, minWidth: 0 }}>
          <span className={`pill ${isRed ? 'red' : 'yellow'}`}>
            {isRed ? <AlertOctagon size={12} /> : <AlertTriangle size={12} />}
            {isRed ? t('RED · SOFT-PAUSED') : t('YELLOW · REVIEW')}
          </span>
          <span className="pill slate mono">{thought.category}</span>
          <span style={{ fontWeight: 600, fontSize: 13, color: 'var(--text-primary)' }}>
            {thought.node_display_name}
          </span>
          {thought.status === 'watchlist' && <span className="pill yellow">{t('Watchlist')}</span>}
        </div>

        <button
          type="button"
          className="btn sm"
          onClick={() => setCollapsed((prev) => !prev)}
          aria-label={collapsed ? t('Expand brief card') : t('Collapse brief card')}
        >
          {collapsed ? <ChevronDown size={12} /> : <ChevronUp size={12} />}
          {collapsed ? t('Expand Brief') : t('Collapse')}
        </button>
      </div>

      <div style={{ fontSize: 13.5, fontWeight: 500, color: 'var(--text-primary)', lineHeight: 1.42 }}>
        {thought.summary}
      </div>

      {!collapsed && (
        <>
          {thought.evidence.length > 0 && (
            <div className="evidence-list">
              {thought.evidence.map((item) => (
                <span key={item} className="evidence-tag">
                  {item}
                </span>
              ))}
            </div>
          )}

          {conflict && (
            <div className="conflict-grid">
              <div className="conflict-column parent">
                <div className="conflict-column-title" style={{ color: '#7dd3fc' }}>
                  <span style={{ display: 'inline-flex', alignItems: 'center', gap: 5 }}>
                    <Compass size={12} />
                    {t('Parent Order · {name}', { name: conflict.parent_display_name })}
                  </span>
                  <span className="mono" style={{ fontSize: 10.5, opacity: 0.85 }}>
                    {conflict.work_order_id}
                  </span>
                </div>
                <div style={{ fontWeight: 600, fontSize: 12.5 }}>{conflict.work_order_title}</div>
                <div style={{ color: 'var(--text-secondary)', fontSize: 12 }}>
                  {conflict.parent_intent}
                </div>
                {conflict.parent_acceptance_criteria.length > 0 && (
                  <div style={{ display: 'flex', flexWrap: 'wrap', gap: 4, marginTop: 2 }}>
                    {conflict.parent_acceptance_criteria.map((criterion) => (
                      <span key={criterion} className="evidence-tag">
                        {criterion}
                      </span>
                    ))}
                  </div>
                )}
              </div>

              <div className="conflict-column child">
                <div className="conflict-column-title" style={{ color: '#fca5a5' }}>
                  <span style={{ display: 'inline-flex', alignItems: 'center', gap: 5 }}>
                    <AlertOctagon size={12} />
                    {t('Child Red Reason · {name}', { name: thought.node_display_name })}
                  </span>
                  <span className="mono" style={{ fontSize: 10.5, opacity: 0.85 }}>
                    {thought.id}
                  </span>
                </div>
                <div style={{ color: '#fecaca', fontSize: 12.2, lineHeight: 1.45 }}>
                  {conflict.child_reason}
                </div>
              </div>
            </div>
          )}

          {thought.options.length > 0 && (
            <div style={{ display: 'flex', flexWrap: 'wrap', gap: 6 }}>
              {thought.options.map((opt) => (
                <button
                  key={opt.id}
                  type="button"
                  className="btn sm"
                  title={t('Tradeoff: {tradeoff}', { tradeoff: opt.tradeoff })}
                  onClick={() => setRulingText(`${opt.label}: ${opt.tradeoff}`)}
                >
                  <span style={{ fontWeight: 600 }}>{opt.label}</span>
                  <span style={{ color: 'var(--text-muted)' }}>· {opt.tradeoff}</span>
                </button>
              ))}
            </div>
          )}

          {screenshots.length > 0 && (
            <div className="screenshot-strip">
              {screenshots.map((shot) => (
                <span key={shot.localId} className="screenshot-chip">
                  <img
                    src={shot.previewDataUrl}
                    alt={shot.filename}
                    className="screenshot-thumb"
                  />
                  <span className="mono">{shot.filename}</span>
                  <span style={{ opacity: 0.75 }}>{formatByteSize(shot.sizeBytes)}</span>
                  <button
                    type="button"
                    aria-label={t('Remove screenshot')}
                    style={{
                      border: 'none',
                      background: 'transparent',
                      padding: 0,
                      display: 'inline-flex',
                      color: 'inherit',
                    }}
                    onClick={() =>
                      setScreenshots((prev) => prev.filter((item) => item.localId !== shot.localId))
                    }
                  >
                    <X size={12} />
                  </button>
                </span>
              ))}
            </div>
          )}

          <div className="ruling-input-row">
            <input
              type="text"
              className="studio-input"
              placeholder={t('One-line BOSS ruling… (Ctrl+V to attach screenshot)')}
              value={rulingText}
              onChange={(event) => setRulingText(event.target.value)}
              onPaste={handlePaste}
              onKeyDown={(event) => {
                if (event.key === 'Enter' && !event.shiftKey) {
                  event.preventDefault();
                  void submitRuling();
                }
              }}
            />
            <span
              className="pill slate"
              title={t('Paste image from clipboard directly into the BOSS ruling input')}
            >
              <ImagePlus size={11} />
              Ctrl+V
            </span>
          </div>

          <div style={{ display: 'flex', alignItems: 'center', gap: 6, flexWrap: 'wrap' }}>
            <button
              type="button"
              className="btn sm primary"
              disabled={submitting}
              onClick={() => void submitRuling()}
            >
              <Send size={12} />
              {t('Rule & Notify Both')}
            </button>
            <button
              type="button"
              className="btn sm warning"
              disabled={submitting}
              onClick={() => void submitWaiver()}
            >
              <ShieldCheck size={12} />
              {t('Approve Waiver')}
            </button>
            <button
              type="button"
              className="btn sm"
              disabled={submitting}
              onClick={() => void submitWatchlist()}
            >
              <Bookmark size={12} />
              {t('Track in Watchlist')}
            </button>
            <button
              type="button"
              className={`btn sm ${splitActive ? 'primary' : ''}`}
              onClick={onToggleSplitTerminal}
            >
              <Columns2 size={12} />
              {splitActive ? t('Single Terminal') : t('Split Terminal')}
            </button>
          </div>
        </>
      )}
    </section>
  );
}
