import { useEffect, useRef, useState, type ClipboardEvent, type KeyboardEvent } from 'react';
import {
  AlertTriangle,
  ChevronDown,
  ChevronUp,
  CornerDownLeft,
  Eye,
  Languages,
  Loader2,
  SendHorizontal,
  X,
} from 'lucide-react';
import type { TranslationSession } from '../app/workstationSessionTypes';
import type { UnitNode } from '../domain/tree';
import { t } from '../i18n/translate';

const IME_PROCESS_KEY_CODE = 229;
const MAX_INPUT_HEIGHT_PX = 160;

export interface NativeInputBarProps {
  readonly node: UnitNode;
  readonly translation: TranslationSession;
  readonly onSaveScreenshot: (node: UnitNode, image: File) => Promise<string | null>;
  readonly onReturnFocusToTerminal: () => void;
}

interface TranslationPreview {
  readonly nativeText: string;
  readonly englishText: string;
}

export function NativeInputBar({
  node,
  translation,
  onSaveScreenshot,
  onReturnFocusToTerminal,
}: NativeInputBarProps) {
  const [collapsed, setCollapsed] = useState(false);
  const [draft, setDraft] = useState('');
  const [translating, setTranslating] = useState(false);
  const [sending, setSending] = useState(false);
  const [preview, setPreview] = useState<TranslationPreview | null>(null);
  const [inlineError, setInlineError] = useState<string | null>(null);
  const [interruptedNotice, setInterruptedNotice] = useState(false);

  const textareaRef = useRef<HTMLTextAreaElement | null>(null);
  const previewTextareaRef = useRef<HTMLTextAreaElement | null>(null);
  const abortRef = useRef<AbortController | null>(null);
  const hasPreview = preview !== null;

  useEffect(() => {
    return () => {
      abortRef.current?.abort();
    };
  }, []);

  useEffect(() => {
    const el = textareaRef.current;
    if (!el) return;
    el.style.height = 'auto';
    el.style.height = `${Math.min(el.scrollHeight, MAX_INPUT_HEIGHT_PX)}px`;
  }, [draft, collapsed]);

  useEffect(() => {
    if (hasPreview) {
      const previewEl = previewTextareaRef.current;
      if (previewEl) {
        previewEl.focus();
        const end = previewEl.value.length;
        previewEl.setSelectionRange(end, end);
      }
    }
  }, [hasPreview]);

  function focusComposer() {
    window.requestAnimationFrame(() => {
      textareaRef.current?.focus();
    });
  }

  function abortInFlightTranslation() {
    if (abortRef.current) {
      abortRef.current.abort();
      abortRef.current = null;
    }
    setTranslating(false);
  }

  function cancelTranslation() {
    abortInFlightTranslation();
    focusComposer();
  }

  function updateDraft(next: string) {
    if (abortRef.current) {
      abortInFlightTranslation();
    }
    setDraft(next);
    if (preview !== null) {
      setPreview(null);
    }
    if (inlineError !== null) {
      setInlineError(null);
    }
  }

  async function deliverEnglish(nativeText: string, englishText: string) {
    if (!englishText.trim() || sending) return;
    setSending(true);
    setInlineError(null);
    setInterruptedNotice(false);
    try {
      const sent = await translation.sendNativeMessage(node, nativeText, englishText);
      if (!sent.ok) {
        setInlineError(sent.error);
        return;
      }
      setDraft('');
      setPreview(null);
      if (sent.value.interrupted_wait) {
        setInterruptedNotice(true);
      }
      focusComposer();
    } finally {
      setSending(false);
    }
  }

  async function runTranslate(mode: 'send' | 'preview') {
    const trimmed = draft.trim();
    if (!trimmed || translating || sending) return;
    setInlineError(null);
    setInterruptedNotice(false);
    const controller = new AbortController();
    abortRef.current = controller;
    setTranslating(true);
    try {
      const translated = await translation.translateToEnglish(trimmed, controller.signal);
      if (controller.signal.aborted || abortRef.current !== controller) return;
      if (!translated.ok) {
        setInlineError(translated.error);
        return;
      }
      if (mode === 'preview') {
        setPreview({ nativeText: trimmed, englishText: translated.value });
      } else {
        await deliverEnglish(trimmed, translated.value);
      }
    } finally {
      if (abortRef.current === controller) {
        abortRef.current = null;
        setTranslating(false);
      }
    }
  }

  function handleKeyDown(event: KeyboardEvent<HTMLTextAreaElement>) {
    if (event.nativeEvent.isComposing || event.keyCode === IME_PROCESS_KEY_CODE) {
      return;
    }
    if (event.key === 'Escape') {
      event.preventDefault();
      if (translating) {
        cancelTranslation();
      } else if (preview !== null) {
        setPreview(null);
        focusComposer();
      } else if (draft.trim().length === 0) {
        onReturnFocusToTerminal();
      }
      return;
    }
    if (event.key === 'Enter' && (event.ctrlKey || event.metaKey) && !event.altKey) {
      event.preventDefault();
      const trimmed = draft.trim();
      if (trimmed && !translating && !sending) {
        void deliverEnglish(trimmed, trimmed);
      }
      return;
    }
    if (event.key === 'Enter' && event.altKey && !event.ctrlKey && !event.metaKey) {
      event.preventDefault();
      void runTranslate('preview');
      return;
    }
    if (
      event.key === 'Enter' &&
      !event.shiftKey &&
      !event.altKey &&
      !event.ctrlKey &&
      !event.metaKey
    ) {
      event.preventDefault();
      if (preview !== null) {
        void deliverEnglish(preview.nativeText, preview.englishText.trim());
      } else {
        void runTranslate('send');
      }
    }
  }

  function handlePreviewKeyDown(event: KeyboardEvent<HTMLTextAreaElement>) {
    if (event.nativeEvent.isComposing || event.keyCode === IME_PROCESS_KEY_CODE) {
      return;
    }
    if (event.key === 'Escape') {
      event.preventDefault();
      setPreview(null);
      focusComposer();
      return;
    }
    if (
      event.key === 'Enter' &&
      !event.shiftKey &&
      !event.altKey &&
      preview !== null &&
      preview.englishText.trim().length > 0 &&
      !busy
    ) {
      event.preventDefault();
      void deliverEnglish(preview.nativeText, preview.englishText.trim());
    }
  }

  function handlePaste(event: ClipboardEvent<HTMLTextAreaElement>) {
    const items = event.clipboardData?.items;
    if (!items) return;
    for (const item of Array.from(items)) {
      if (item.type.startsWith('image/')) {
        const file = item.getAsFile();
        if (!file) continue;
        event.preventDefault();
        const el = textareaRef.current;
        const start = el?.selectionStart ?? draft.length;
        const end = el?.selectionEnd ?? draft.length;
        void onSaveScreenshot(node, file).then((savedPath) => {
          if (!savedPath) return;
          if (abortRef.current) {
            abortInFlightTranslation();
          }
          setDraft((prev) => {
            const before = prev.slice(0, start);
            const after = prev.slice(end);
            const leadingBreak = before.length > 0 && !before.endsWith('\n') ? '\n' : '';
            const trailingBreak = after.length > 0 && !after.startsWith('\n') ? '\n' : '';
            return `${before}${leadingBreak}${savedPath}${trailingBreak}${after}`;
          });
          if (preview !== null) {
            setPreview(null);
          }
          focusComposer();
        });
        return;
      }
    }
  }

  if (collapsed) {
    return (
      <div className="native-input-collapsed">
        <button
          type="button"
          className="native-input-expand-trigger"
          title={t('Expand native input bar')}
          aria-label={t('Expand native input bar')}
          onClick={() => {
            setCollapsed(false);
            focusComposer();
          }}
        >
          <span className="native-input-expand-left">
            <Languages size={13} />
            <span>{t('Expand native input bar')}</span>
          </span>
          <ChevronUp size={13} />
        </button>
      </div>
    );
  }

  const busy = translating || sending;
  const hasDraft = draft.trim().length > 0;

  return (
    <div className="native-input-shell">
      {interruptedNotice && (
        <div className="native-input-notice warning">
          <span className="banner-text">
            <AlertTriangle size={13} />
            {t(
              'This unit was interrupted with Esc and is waiting for direct terminal input. Send a key or reply in its terminal to resume.',
            )}
          </span>
          <button
            type="button"
            className="btn sm icon-only"
            aria-label={t('Dismiss notification')}
            onClick={() => setInterruptedNotice(false)}
          >
            <X size={11} />
          </button>
        </div>
      )}

      {inlineError && (
        <div className="native-input-notice error">
          <span className="banner-text">
            <AlertTriangle size={13} />
            {t('Translation failed: {error}', { error: inlineError })}
          </span>
          <span className="pane-actions">
            {hasDraft && (
              <button
                type="button"
                className="btn sm"
                disabled={busy}
                onClick={() => void deliverEnglish(draft.trim(), draft.trim())}
              >
                {t('Send as typed')}
              </button>
            )}
            <button
              type="button"
              className="btn sm icon-only"
              aria-label={t('Dismiss notification')}
              onClick={() => setInlineError(null)}
            >
              <X size={11} />
            </button>
          </span>
        </div>
      )}

      {preview !== null && (
        <div className="native-input-preview">
          <div className="native-input-preview-header">
            <span className="native-input-preview-title">
              <Eye size={12} />
              <span>{t('English preview before sending')}</span>
              <span className="native-input-preview-hint">{t('Enter to send · Esc to close')}</span>
            </span>
            <span className="pane-actions">
              <button
                type="button"
                className="native-input-btn primary"
                disabled={busy || preview.englishText.trim().length === 0}
                onClick={() => void deliverEnglish(preview.nativeText, preview.englishText.trim())}
              >
                <SendHorizontal size={12} />
                <span>{t('Send English')}</span>
              </button>
              <button
                type="button"
                className="native-input-btn ghost icon"
                title={t('Cancel')}
                aria-label={t('Cancel')}
                onClick={() => {
                  setPreview(null);
                  focusComposer();
                }}
              >
                <X size={13} />
              </button>
            </span>
          </div>
          <textarea
            ref={previewTextareaRef}
            className="native-input-preview-text"
            value={preview.englishText}
            rows={2}
            onChange={(event) =>
              setPreview((prev) =>
                prev ? { ...prev, englishText: event.target.value } : prev,
              )
            }
            onKeyDown={handlePreviewKeyDown}
          />
        </div>
      )}

      <div className={`native-input-composer ${busy ? 'is-busy' : ''}`}>
        <textarea
          ref={textareaRef}
          className="native-input-textarea"
          rows={1}
          value={draft}
          readOnly={sending}
          aria-busy={busy}
          placeholder={t('Write to this unit in Chinese…')}
          onChange={(event) => updateDraft(event.target.value)}
          onKeyDown={handleKeyDown}
          onPaste={handlePaste}
        />

        <div className="native-input-footer">
          <div className="native-input-meta">
            <span className="native-input-mode-pill">
              <Languages size={12} />
              <span>{t('ZH → EN')}</span>
            </span>
            <div className="native-input-hints" aria-hidden="true">
              <span className="native-input-hint">
                <kbd>Enter</kbd>
                <span>{t('Translate & send')}</span>
              </span>
              <span className="native-input-hint">
                <kbd>Shift+Enter</kbd>
                <span>{t('Newline')}</span>
              </span>
              <span className="native-input-hint secondary">
                <kbd>Alt+Enter</kbd>
                <span>{t('Preview')}</span>
              </span>
              <span className="native-input-hint tertiary">
                <kbd>Ctrl+V</kbd>
                <span>{t('Paste image')}</span>
              </span>
            </div>
          </div>

          <div className="native-input-actions">
            <button
              type="button"
              className="native-input-btn ghost icon"
              title={t('Collapse native input bar')}
              aria-label={t('Collapse native input bar')}
              onClick={() => setCollapsed(true)}
            >
              <ChevronDown size={14} />
            </button>

            {translating ? (
              <>
                <span className="native-input-status-pill">
                  <Loader2 size={12} className="spin" />
                  <span>{t('Translating…')}</span>
                </span>
                <button
                  type="button"
                  className="native-input-btn subtle"
                  title={t('Cancel translation (Esc)')}
                  aria-label={t('Cancel translation (Esc)')}
                  onClick={cancelTranslation}
                >
                  <X size={12} />
                  <span>{t('Cancel')}</span>
                </button>
              </>
            ) : (
              <>
                <button
                  type="button"
                  className="native-input-btn ghost"
                  disabled={!hasDraft || sending}
                  title={t('Send as typed without translating (Ctrl+Enter)')}
                  aria-label={t('Send as typed without translating (Ctrl+Enter)')}
                  onClick={() => void deliverEnglish(draft.trim(), draft.trim())}
                >
                  <CornerDownLeft size={12} />
                  <span>{t('Raw')}</span>
                </button>
                <button
                  type="button"
                  className="native-input-btn subtle"
                  disabled={!hasDraft || sending}
                  title={t('Preview English translation (Alt+Enter)')}
                  aria-label={t('Preview English translation (Alt+Enter)')}
                  onClick={() => void runTranslate('preview')}
                >
                  <Eye size={12} />
                  <span>{t('Preview')}</span>
                </button>
                <button
                  type="button"
                  className="native-input-btn primary"
                  disabled={!hasDraft || sending}
                  title={t('Translate to English and send (Enter)')}
                  aria-label={t('Translate to English and send (Enter)')}
                  onClick={() => void runTranslate('send')}
                >
                  {sending ? (
                    <>
                      <Loader2 size={12} className="spin" />
                      <span>{t('Sending…')}</span>
                    </>
                  ) : (
                    <>
                      <SendHorizontal size={12} />
                      <span>{t('Send')}</span>
                    </>
                  )}
                </button>
              </>
            )}
          </div>
        </div>
      </div>
    </div>
  );
}
