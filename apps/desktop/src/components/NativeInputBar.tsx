import { useEffect, useRef, useState, type ClipboardEvent, type KeyboardEvent } from 'react';
import {
  AlertTriangle,
  ChevronDown,
  ChevronUp,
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
const MAX_INPUT_HEIGHT_PX = 96;

export interface NativeInputBarProps {
  readonly node: UnitNode;
  readonly translation: TranslationSession;
  readonly onSaveScreenshot: (node: UnitNode, image: File) => Promise<string | null>;
  readonly onReturnFocusToTerminal: () => void;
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
  const [previewEnglish, setPreviewEnglish] = useState<string | null>(null);
  const [inlineError, setInlineError] = useState<string | null>(null);
  const [interruptedNotice, setInterruptedNotice] = useState(false);

  const textareaRef = useRef<HTMLTextAreaElement | null>(null);
  const abortRef = useRef<AbortController | null>(null);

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

  function cancelTranslation() {
    abortRef.current?.abort();
    abortRef.current = null;
    setTranslating(false);
  }

  async function deliverEnglish(nativeText: string, englishText: string) {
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
      setPreviewEnglish(null);
      if (sent.value.interrupted_wait) {
        setInterruptedNotice(true);
      }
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
      if (controller.signal.aborted) return;
      if (!translated.ok) {
        setInlineError(translated.error);
        return;
      }
      if (mode === 'preview') {
        setPreviewEnglish(translated.value);
      } else {
        await deliverEnglish(trimmed, translated.value);
      }
    } finally {
      if (abortRef.current === controller) {
        abortRef.current = null;
      }
      setTranslating(false);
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
      } else if (previewEnglish !== null) {
        setPreviewEnglish(null);
      } else if (draft.trim().length === 0) {
        onReturnFocusToTerminal();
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
      if (previewEnglish !== null) {
        void deliverEnglish(draft.trim(), previewEnglish.trim());
      } else {
        void runTranslate('send');
      }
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
        void onSaveScreenshot(node, file).then((savedPath) => {
          if (!savedPath) return;
          setDraft((prev) => (prev.trim().length > 0 ? `${prev}\n${savedPath}` : savedPath));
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
          className="btn sm"
          title={t('Expand native input bar')}
          aria-label={t('Expand native input bar')}
          onClick={() => setCollapsed(false)}
        >
          <Languages size={12} />
          <ChevronUp size={12} />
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
            <AlertTriangle size={12} />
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

      {previewEnglish !== null && (
        <div className="native-input-preview">
          <div className="native-input-preview-header">
            <span>{t('English preview before sending')}</span>
            <span className="pane-actions">
              <button
                type="button"
                className="btn sm primary"
                disabled={busy || previewEnglish.trim().length === 0}
                onClick={() => void deliverEnglish(draft.trim(), previewEnglish.trim())}
              >
                <SendHorizontal size={11} />
                {t('Send English')}
              </button>
              <button
                type="button"
                className="btn sm icon-only"
                title={t('Cancel')}
                aria-label={t('Cancel')}
                onClick={() => setPreviewEnglish(null)}
              >
                <X size={11} />
              </button>
            </span>
          </div>
          <textarea
            className="native-input-preview-text"
            value={previewEnglish}
            rows={2}
            onChange={(event) => setPreviewEnglish(event.target.value)}
            onKeyDown={(event) => {
              if (event.key === 'Escape') {
                event.preventDefault();
                setPreviewEnglish(null);
              }
            }}
          />
        </div>
      )}

      <div className="native-input-row">
        <button
          type="button"
          className="btn sm icon-only"
          title={t('Collapse native input bar')}
          aria-label={t('Collapse native input bar')}
          onClick={() => setCollapsed(true)}
        >
          <ChevronDown size={12} />
        </button>

        <textarea
          ref={textareaRef}
          className="native-input-textarea"
          rows={1}
          value={draft}
          disabled={sending}
          placeholder={t('Type in Chinese — Enter translates & sends, Shift+Enter newline, Alt+Enter preview')}
          onChange={(event) => setDraft(event.target.value)}
          onKeyDown={handleKeyDown}
          onPaste={handlePaste}
        />

        {translating ? (
          <button
            type="button"
            className="btn sm icon-only"
            title={t('Cancel translation (Esc)')}
            aria-label={t('Cancel translation (Esc)')}
            onClick={cancelTranslation}
          >
            <Loader2 size={12} className="spin" />
          </button>
        ) : (
          <>
            <button
              type="button"
              className="btn sm icon-only"
              disabled={!hasDraft || sending}
              title={t('Preview English translation (Alt+Enter)')}
              aria-label={t('Preview English translation (Alt+Enter)')}
              onClick={() => void runTranslate('preview')}
            >
              <Eye size={12} />
            </button>
            <button
              type="button"
              className="btn sm icon-only primary"
              disabled={!hasDraft || sending}
              title={t('Translate to English and send (Enter)')}
              aria-label={t('Translate to English and send (Enter)')}
              onClick={() => void runTranslate('send')}
            >
              <SendHorizontal size={12} />
            </button>
          </>
        )}
      </div>
    </div>
  );
}
