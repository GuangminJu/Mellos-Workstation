import { useState } from 'react';
import { Check, Pencil, ScrollText, X } from 'lucide-react';
import type { UnitCharter } from '../domain/tree';
import { t } from '../i18n/translate';

export interface UnitCharterPanelProps {
  /** Null while it loads. */
  readonly charter: UnitCharter | null;
  /** Resolves to whether the charter was saved. */
  readonly onSave: (charterMd: string) => Promise<boolean>;
}

/** Shows the charter of one unit and lets the BOSS rewrite it. Remount it for another unit. */
export function UnitCharterPanel({ charter, onSave }: UnitCharterPanelProps) {
  const [draft, setDraft] = useState<string | null>(null);
  const [saving, setSaving] = useState(false);

  async function save(text: string) {
    setSaving(true);
    try {
      if (await onSave(text)) setDraft(null);
    } finally {
      setSaving(false);
    }
  }

  return (
    <section className="inspector-section grow">
      <div className="pane-header">
        <span className="pane-title">
          <ScrollText size={12} />
          {t('Charter')}
        </span>
        {draft === null ? (
          <button
            type="button"
            className="btn sm icon-only"
            disabled={!charter}
            title={t('Edit the charter. The running agents under it are told of the change.')}
            aria-label={t('Edit')}
            onClick={() => setDraft(charter?.charter_md ?? '')}
          >
            <Pencil size={12} />
          </button>
        ) : (
          <span className="pane-actions">
            <button
              type="button"
              className="btn sm icon-only primary"
              disabled={saving || draft === (charter?.charter_md ?? '')}
              title={t('Save, and tell the running agents under this charter')}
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
          {charter?.charter_md ? (
            <pre className="charter-text">{charter.charter_md}</pre>
          ) : (
            <div className="empty-state">
              <span>{charter ? t('This unit has no charter.') : t('Loading…')}</span>
            </div>
          )}
        </div>
      )}
    </section>
  );
}
