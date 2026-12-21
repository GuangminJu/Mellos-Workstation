import { useState, type ReactNode } from 'react';
import { Check, Pencil, X } from 'lucide-react';
import { t } from '../i18n/translate';

export interface UnitTextPanelProps {
  readonly icon: ReactNode;
  readonly title: string;
  /** Who is shown this text and who is told when it changes. */
  readonly audience: string;
  /** Undefined while it loads, null when the unit has none. */
  readonly text: string | null | undefined;
  readonly emptyText: string;
  /** Resolves to whether the text was saved. */
  readonly onSave: (text: string) => Promise<boolean>;
}

/** Shows one of a unit's texts and lets the BOSS rewrite it. Remount it for another unit. */
export function UnitTextPanel({ icon, title, audience, text, emptyText, onSave }: UnitTextPanelProps) {
  const [draft, setDraft] = useState<string | null>(null);
  const [saving, setSaving] = useState(false);

  async function save(next: string) {
    setSaving(true);
    try {
      if (await onSave(next)) setDraft(null);
    } finally {
      setSaving(false);
    }
  }

  return (
    <section className="inspector-section grow">
      <div className="pane-header">
        <span className="pane-title" title={audience}>
          {icon}
          {title}
          <span className="pane-title-note">{audience}</span>
        </span>
        {draft === null ? (
          <button
            type="button"
            className="btn sm icon-only"
            disabled={text === undefined}
            title={t('Edit')}
            aria-label={t('Edit')}
            onClick={() => setDraft(text ?? '')}
          >
            <Pencil size={12} />
          </button>
        ) : (
          <span className="pane-actions">
            <button
              type="button"
              className="btn sm icon-only primary"
              disabled={saving || draft === (text ?? '')}
              title={t('Save')}
              aria-label={t('Save')}
              onClick={() => void save(draft)}
            >
              <Check size={12} />
            </button>
            <button
              type="button"
              className="btn sm icon-only"
              disabled={saving}
              title={t('Cancel')}
              aria-label={t('Cancel')}
              onClick={() => setDraft(null)}
            >
              <X size={12} />
            </button>
          </span>
        )}
      </div>
      {draft !== null ? (
        <textarea
          className="charter-editor"
          value={draft}
          spellCheck={false}
          autoFocus
          onChange={(event) => setDraft(event.target.value)}
        />
      ) : (
        <div className="pane-scroll">
          {text ? (
            <pre className="charter-text">{text}</pre>
          ) : (
            <div className="empty-state">
              <span>{text === undefined ? t('Loading…') : emptyText}</span>
            </div>
          )}
        </div>
      )}
    </section>
  );
}
