import { useState, type ReactNode } from 'react';
import { Check, Eye, Languages, Pencil, RefreshCw, X } from 'lucide-react';
import type { Result } from '../domain/result';
import type { TranslatedDocument } from '../domain/translation';
import { t } from '../i18n/translate';
import { MarkdownContent } from './MarkdownContent';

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
  /** Present only when bidirectional translation mode is active. */
  readonly translationEnabled?: boolean;
  readonly translatedDoc?: TranslatedDocument | null;
  readonly translationLoading?: boolean;
  readonly translationError?: string | null;
  readonly onRefreshTranslation?: () => void;
  readonly onTranslateToEnglish?: (nativeText: string) => Promise<Result<string, string>>;
  readonly onError?: (text: string) => void;
}

type EditMode = 'native' | 'english';

/** Shows one of a unit's texts and lets the BOSS rewrite it. Remount it for another unit. */
export function UnitTextPanel({
  icon,
  title,
  audience,
  text,
  emptyText,
  onSave,
  translationEnabled = false,
  translatedDoc = null,
  translationLoading = false,
  translationError = null,
  onRefreshTranslation,
  onTranslateToEnglish,
  onError,
}: UnitTextPanelProps) {
  const [draft, setDraft] = useState<string | null>(null);
  const [editMode, setEditMode] = useState<EditMode>('english');
  const [englishPreview, setEnglishPreview] = useState<string | null>(null);
  const [translatingDraft, setTranslatingDraft] = useState(false);
  const [translateError, setTranslateError] = useState<string | null>(null);
  const [showOriginal, setShowOriginal] = useState(false);
  const [saving, setSaving] = useState(false);

  const hasTranslation =
    translationEnabled &&
    translatedDoc !== null &&
    translatedDoc.translated_md !== null &&
    translatedDoc.translated_md.length > 0;
  const showingTranslation = hasTranslation && !showOriginal;
  const isTranslatingDoc =
    translationEnabled &&
    (translationLoading ||
      translatedDoc?.status === 'pending' ||
      (translatedDoc !== null &&
        translatedDoc.blocks_total > 0 &&
        translatedDoc.blocks_ready < translatedDoc.blocks_total));

  function openEditor() {
    setTranslateError(null);
    setEnglishPreview(null);
    if (translationEnabled && onTranslateToEnglish) {
      setEditMode('native');
      setDraft(translatedDoc?.translated_md ?? text ?? '');
    } else {
      setEditMode('english');
      setDraft(text ?? '');
    }
  }

  function switchEditMode(nextMode: EditMode) {
    setEditMode(nextMode);
    setEnglishPreview(null);
    setTranslateError(null);
    if (nextMode === 'english') {
      setDraft(text ?? '');
    } else {
      setDraft(translatedDoc?.translated_md ?? text ?? '');
    }
  }

  function closeEditor() {
    setDraft(null);
    setEnglishPreview(null);
    setTranslateError(null);
  }

  async function saveEnglish(nextEnglish: string) {
    setSaving(true);
    try {
      if (await onSave(nextEnglish)) {
        closeEditor();
      }
    } finally {
      setSaving(false);
    }
  }

  async function requestEnglishPreview(nativeText: string) {
    if (!onTranslateToEnglish) return;
    setTranslatingDraft(true);
    setTranslateError(null);
    try {
      if (nativeText.trim().length === 0) {
        setEnglishPreview('');
        return;
      }
      const translated = await onTranslateToEnglish(nativeText);
      if (translated.ok) {
        setEnglishPreview(translated.value);
      } else {
        setTranslateError(translated.error);
      }
    } finally {
      setTranslatingDraft(false);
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
          <span className="pane-actions">
            {translationEnabled && isTranslatingDoc && (
              <span className="reply-badge pending">
                {translatedDoc && translatedDoc.blocks_total > 0
                  ? `${translatedDoc.blocks_ready}/${translatedDoc.blocks_total}`
                  : t('Translating…')}
              </span>
            )}
            {hasTranslation && (
              <button
                type="button"
                className={`btn sm icon-only ${showOriginal ? 'primary' : ''}`}
                title={showOriginal ? t('Show translation') : t('Show original English')}
                aria-label={showOriginal ? t('Show translation') : t('Show original English')}
                onClick={() => setShowOriginal((prev) => !prev)}
              >
                <Languages size={12} />
              </button>
            )}
            {translationEnabled && onRefreshTranslation && text && (
              <button
                type="button"
                className="btn sm icon-only"
                disabled={translationLoading}
                title={t('Re-translate')}
                aria-label={t('Re-translate')}
                onClick={onRefreshTranslation}
              >
                <RefreshCw size={12} />
              </button>
            )}
            <button
              type="button"
              className="btn sm icon-only"
              disabled={text === undefined}
              title={t('Edit')}
              aria-label={t('Edit')}
              onClick={openEditor}
            >
              <Pencil size={12} />
            </button>
          </span>
        ) : (
          <span className="pane-actions">
            {editMode === 'english' && (
              <button
                type="button"
                className="btn sm icon-only primary"
                disabled={saving || draft === (text ?? '')}
                title={t('Save')}
                aria-label={t('Save')}
                onClick={() => void saveEnglish(draft)}
              >
                <Check size={12} />
              </button>
            )}
            {editMode === 'native' && englishPreview === null && (
              <button
                type="button"
                className="btn sm primary"
                disabled={saving || translatingDraft}
                title={t('Preview English before saving')}
                onClick={() => void requestEnglishPreview(draft)}
              >
                <Eye size={11} />
                {translatingDraft ? t('Translating…') : t('Preview English')}
              </button>
            )}
            <button
              type="button"
              className="btn sm icon-only"
              disabled={saving || translatingDraft}
              title={t('Cancel')}
              aria-label={t('Cancel')}
              onClick={closeEditor}
            >
              <X size={12} />
            </button>
          </span>
        )}
      </div>

      {draft !== null ? (
        <div className="unit-text-editor-wrap">
          {translationEnabled && onTranslateToEnglish && (
            <div className="unit-text-modebar">
              <button
                type="button"
                className={`btn sm ${editMode === 'native' ? 'primary' : ''}`}
                disabled={saving || translatingDraft}
                onClick={() => switchEditMode('native')}
              >
                {t('Edit in Chinese')}
              </button>
              <button
                type="button"
                className={`btn sm ${editMode === 'english' ? 'primary' : ''}`}
                disabled={saving || translatingDraft}
                onClick={() => switchEditMode('english')}
              >
                {t('Edit English')}
              </button>
            </div>
          )}

          {translateError && (
            <div className="translation-inline-banner warning">
              <span>{t('Translation failed: {error}', { error: translateError })}</span>
            </div>
          )}

          {editMode === 'native' && englishPreview !== null ? (
            <div className="unit-text-preview-confirm">
              <div className="unit-text-preview-note">
                {t('Review the English text before writing it to disk and notifying agents.')}
              </div>
              <textarea
                className="charter-editor"
                value={englishPreview}
                spellCheck={false}
                autoFocus
                onChange={(event) => setEnglishPreview(event.target.value)}
              />
              <div className="unit-text-preview-footer">
                <button
                  type="button"
                  className="btn sm"
                  disabled={saving}
                  onClick={() => setEnglishPreview(null)}
                >
                  {t('Back')}
                </button>
                <button
                  type="button"
                  className="btn sm primary"
                  disabled={saving}
                  onClick={() => void saveEnglish(englishPreview)}
                >
                  <Check size={12} />
                  {t('Confirm & save')}
                </button>
              </div>
            </div>
          ) : (
            <textarea
              className="charter-editor"
              value={draft}
              spellCheck={false}
              autoFocus
              onChange={(event) => setDraft(event.target.value)}
            />
          )}
        </div>
      ) : (
        <div className="pane-scroll">
          {text ? (
            showingTranslation ? (
              <div className="charter-translated-body">
                <MarkdownContent text={translatedDoc!.translated_md!} {...(onError ? { onError } : {})} />
              </div>
            ) : (
              <>
                {translationEnabled &&
                  (translatedDoc?.status === 'failed' || (!translatedDoc && translationError)) && (
                    <div className="translation-inline-banner warning">
                      <span>
                        {translatedDoc?.status === 'failed'
                          ? translatedDoc.error
                            ? t('Translation failed, showing English original: {error}', {
                                error: translatedDoc.error,
                              })
                            : t('Translation failed, showing English original.')
                          : t('Translation failed, showing English original: {error}', {
                              error: translationError!,
                            })}
                      </span>
                    </div>
                  )}
                <pre className="charter-text">{text}</pre>
              </>
            )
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
