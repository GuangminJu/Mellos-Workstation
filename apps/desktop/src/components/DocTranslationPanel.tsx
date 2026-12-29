import { useEffect, useState } from 'react';
import {
  AlertTriangle,
  FileText,
  Languages,
  Maximize2,
  RefreshCw,
  X,
} from 'lucide-react';
import type { TranslatedDocument, WorkspaceDocFile } from '../domain/translation';
import { t } from '../i18n/translate';
import { MarkdownContent } from './MarkdownContent';

export interface DocTranslationPanelProps {
  readonly docs: readonly WorkspaceDocFile[];
  readonly docsLoaded: boolean;
  readonly selectedPath: string | null;
  readonly onSelectPath: (relPath: string) => void;
  readonly document: TranslatedDocument | null;
  readonly loading: boolean;
  readonly error?: string | null;
  readonly onRefreshDoc: (relPath: string) => void;
  readonly onRefreshList: () => void;
  readonly onError: (text: string) => void;
}

function formatFileSize(bytes: number): string {
  if (bytes < 1024) return `${bytes} B`;
  return `${(bytes / 1024).toFixed(1)} KB`;
}

export function DocTranslationPanel({
  docs,
  docsLoaded,
  selectedPath,
  onSelectPath,
  document,
  loading,
  error = null,
  onRefreshDoc,
  onRefreshList,
  onError,
}: DocTranslationPanelProps) {
  const [showOriginal, setShowOriginal] = useState(false);
  const [expanded, setExpanded] = useState(false);

  useEffect(() => {
    setShowOriginal(false);
  }, [selectedPath]);

  useEffect(() => {
    if (!expanded) return;
    function onKeyDown(event: KeyboardEvent) {
      if (event.key === 'Escape') {
        setExpanded(false);
      }
    }
    window.addEventListener('keydown', onKeyDown);
    return () => window.removeEventListener('keydown', onKeyDown);
  }, [expanded]);

  const hasTranslation =
    document !== null && document.translated_md !== null && document.translated_md.length > 0;
  const showingTranslation = hasTranslation && !showOriginal;
  const contentText = document
    ? showingTranslation
      ? document.translated_md!
      : document.original_md
    : null;
  const isTranslating =
    loading ||
    document?.status === 'pending' ||
    (document !== null && document.blocks_total > 0 && document.blocks_ready < document.blocks_total);

  function renderReaderBody() {
    if (!selectedPath) {
      return (
        <div className="empty-state">
          <FileText size={18} />
          <span>
            {docsLoaded && docs.length === 0
              ? t('No Markdown documents were found in this workspace.')
              : t('Choose a project document to read its local translation.')}
          </span>
        </div>
      );
    }
    if (!document) {
      if (error) {
        return (
          <div className="doc-reader-content">
            <div className="translation-inline-banner warning">
              <AlertTriangle size={13} />
              <span style={{ flex: 1 }}>{t('Translation failed: {error}', { error })}</span>
              <button
                type="button"
                className="btn sm"
                disabled={loading}
                onClick={() => onRefreshDoc(selectedPath)}
              >
                <RefreshCw size={11} />
                {t('Retry')}
              </button>
            </div>
          </div>
        );
      }
      return (
        <div className="empty-state">
          <span>{t('Loading…')}</span>
        </div>
      );
    }
    return (
      <div className="doc-reader-content">
        {isTranslating && (
          <div className="translation-inline-banner info">
            <span>
              {document.blocks_total > 0
                ? t('Translating document ({ready}/{total} blocks)…', {
                    ready: document.blocks_ready,
                    total: document.blocks_total,
                  })
                : t('Translating…')}
            </span>
          </div>
        )}
        {document.status === 'failed' && (
          <div className="translation-inline-banner warning">
            <AlertTriangle size={13} />
            <span>
              {document.error
                ? t('Translation failed, showing English original: {error}', {
                    error: document.error,
                  })
                : t('Translation failed, showing English original.')}
            </span>
          </div>
        )}
        {contentText !== null && <MarkdownContent text={contentText} onError={onError} />}
      </div>
    );
  }

  return (
    <div className="translation-tab-body">
      <div className="doc-toolbar">
        <select
          className="control-select doc-select"
          aria-label={t('Project document')}
          value={selectedPath ?? ''}
          onChange={(event) => {
            if (event.target.value) onSelectPath(event.target.value);
          }}
        >
          <option value="" disabled>
            {docs.length > 0
              ? t('Select a document ({count})', { count: docs.length })
              : t('No documents')}
          </option>
          {docs.map((file) => (
            <option key={file.rel_path} value={file.rel_path}>
              {file.rel_path} ({formatFileSize(file.size_bytes)})
            </option>
          ))}
        </select>

        <span className="pane-actions">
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
          {selectedPath && (
            <>
              <button
                type="button"
                className="btn sm icon-only"
                disabled={loading}
                title={t('Re-translate document')}
                aria-label={t('Re-translate document')}
                onClick={() => onRefreshDoc(selectedPath)}
              >
                <RefreshCw size={12} />
              </button>
              <button
                type="button"
                className="btn sm icon-only"
                title={t('Open in reading overlay')}
                aria-label={t('Open in reading overlay')}
                onClick={() => setExpanded(true)}
              >
                <Maximize2 size={12} />
              </button>
            </>
          )}
          {!selectedPath && (
            <button
              type="button"
              className="btn sm icon-only"
              title={t('Refresh document list')}
              aria-label={t('Refresh document list')}
              onClick={onRefreshList}
            >
              <RefreshCw size={12} />
            </button>
          )}
        </span>
      </div>

      <div className="pane-scroll">{renderReaderBody()}</div>

      {expanded && selectedPath && (
        <div className="modal-backdrop" onMouseDown={() => setExpanded(false)}>
          <div
            className="modal-panel doc-overlay-panel"
            onMouseDown={(event) => event.stopPropagation()}
          >
            <div className="modal-header">
              <span className="mono doc-overlay-title">{selectedPath}</span>
              <span className="pane-actions">
                {hasTranslation && (
                  <button
                    type="button"
                    className={`btn sm ${showOriginal ? 'primary' : ''}`}
                    onClick={() => setShowOriginal((prev) => !prev)}
                  >
                    <Languages size={12} />
                    {showOriginal ? t('Show translation') : t('Show original English')}
                  </button>
                )}
                <button
                  type="button"
                  className="btn sm icon-only"
                  title={t('Re-translate document')}
                  aria-label={t('Re-translate document')}
                  onClick={() => onRefreshDoc(selectedPath)}
                >
                  <RefreshCw size={12} />
                </button>
                <button
                  type="button"
                  className="btn sm icon-only"
                  title={t('Close')}
                  aria-label={t('Close')}
                  onClick={() => setExpanded(false)}
                >
                  <X size={13} />
                </button>
              </span>
            </div>
            <div className="doc-overlay-body">{renderReaderBody()}</div>
          </div>
        </div>
      )}
    </div>
  );
}
