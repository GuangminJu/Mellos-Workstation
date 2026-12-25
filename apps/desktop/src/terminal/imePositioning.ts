import type { Terminal } from '@xterm/xterm';

const IME_PROCESS_KEY_CODE = 229;
const MIN_IME_ANCHOR_PX = 16;

export interface ImeAnchorInput {
  readonly cursorX: number;
  readonly cursorY: number;
  readonly baseY: number;
  readonly viewportY: number;
  readonly cols: number;
  readonly rows: number;
  readonly screenWidth: number;
  readonly screenHeight: number;
  readonly compositionWidth?: number;
}

export interface ImeAnchorRect {
  readonly left: number;
  readonly top: number;
  readonly width: number;
  readonly height: number;
  readonly cellWidth: number;
  readonly cellHeight: number;
  readonly cursorInViewport: boolean;
}

/**
 * Pure layout calculation for positioning xterm's hidden IME textarea (and composition view)
 * inside `.xterm-screen`.
 *
 * Guarantees valid, finite, non-zero, in-viewport CSS pixel coordinates so Windows TSF / Chromium
 * never falls back to screen `(0, 0)` due to `-9999em`, zero-width cells, or scrollback offsets.
 */
export function computeImeAnchorRect(input: ImeAnchorInput): ImeAnchorRect | null {
  const {
    cursorX,
    cursorY,
    baseY,
    viewportY,
    cols,
    rows,
    screenWidth,
    screenHeight,
    compositionWidth = 0,
  } = input;

  if (
    !Number.isFinite(cols) ||
    !Number.isFinite(rows) ||
    !Number.isFinite(screenWidth) ||
    !Number.isFinite(screenHeight) ||
    cols <= 0 ||
    rows <= 0 ||
    screenWidth <= 0 ||
    screenHeight <= 0
  ) {
    return null;
  }

  const cellWidth = screenWidth / cols;
  const cellHeight = screenHeight / rows;
  const clampedCol = clamp(Math.floor(cursorX), 0, cols - 1);
  const rawVisualRow = Math.floor(baseY + cursorY - viewportY);
  const cursorInViewport = rawVisualRow >= 0 && rawVisualRow < rows;
  const clampedRow = clamp(rawVisualRow, 0, rows - 1);

  const minWidth = Math.min(screenWidth, Math.max(cellWidth * 2, MIN_IME_ANCHOR_PX));
  const height = Math.min(screenHeight, Math.max(cellHeight, MIN_IME_ANCHOR_PX));

  const rawLeft = clampedCol * cellWidth;
  const maxLeft = Math.max(0, screenWidth - minWidth);
  const left = clamp(rawLeft, 0, maxLeft);

  const rawTop = clampedRow * cellHeight;
  const maxTop = Math.max(0, screenHeight - height);
  const top = clamp(rawTop, 0, maxTop);

  const validCompositionWidth =
    Number.isFinite(compositionWidth) && compositionWidth > 0 ? compositionWidth : 0;
  const maxAvailableWidth = Math.max(minWidth, screenWidth - left);
  const width = Math.min(maxAvailableWidth, Math.max(minWidth, validCompositionWidth));

  return {
    left: roundPx(left),
    top: roundPx(top),
    width: roundPx(width),
    height: roundPx(height),
    cellWidth: roundPx(cellWidth),
    cellHeight: roundPx(cellHeight),
    cursorInViewport,
  };
}

function clamp(value: number, min: number, max: number): number {
  if (!Number.isFinite(value)) return min;
  if (value < min) return min;
  if (value > max) return max;
  return value;
}

function roundPx(value: number): number {
  return Math.round(value * 100) / 100;
}

/**
 * Keeps xterm's `.xterm-helper-textarea` and `.composition-view` synchronized with the terminal's
 * visual cursor across focus, resize, scroll, replay, and IME composition lifecycle events.
 *
 * `@xterm/xterm@5.5.0` only calls `_syncTextArea()` inside `onCursorMove`, ignores `viewportY`,
 * can emit `0px` widths on zero-width cells, and does not reposition before `compositionstart`
 * — all of which cause Windows TSF in Chromium/WebView2 to detach the candidate box to `(0, 0)`.
 */
export class TerminalImeAnchor {
  private composing = false;
  private contextMenuActive = false;
  private deferredTimer: number | null = null;
  private rafId: number | null = null;
  private readonly disposers: Array<() => void> = [];

  public constructor(
    private readonly term: Terminal,
    container: HTMLElement,
  ) {
    const sync = () => this.sync();
    const syncSoon = () => this.scheduleSync();

    const onContextMenu = () => {
      this.contextMenuActive = true;
    };
    const onMouseDown = (event: MouseEvent) => {
      if (event.button === 0) {
        this.contextMenuActive = false;
        this.sync();
        queueMicrotask(sync);
      }
    };
    const onFocus = () => {
      this.contextMenuActive = false;
      this.sync();
      this.scheduleSync();
    };
    const onWindowFocus = () => {
      this.contextMenuActive = false;
      this.sync();
      this.scheduleSync();
    };
    const onKeyDown = (event: KeyboardEvent) => {
      this.contextMenuActive = false;
      if (event.isComposing || event.keyCode === IME_PROCESS_KEY_CODE) {
        this.sync();
      }
    };
    const onCompositionStartCapture = () => {
      this.contextMenuActive = false;
      this.composing = true;
      // Synchronously anchor before xterm's own listener and before Windows TSF queries GetTextExt.
      this.sync();
    };
    const onCompositionUpdate = () => {
      this.composing = true;
      this.sync();
      // xterm's CompositionHelper schedules a setTimeout(..., 0) update; re-assert right after it.
      this.scheduleSync();
    };
    const onCompositionEnd = () => {
      this.composing = false;
      this.sync();
      this.scheduleSync();
    };

    container.addEventListener('contextmenu', onContextMenu, true);
    container.addEventListener('mousedown', onMouseDown, true);
    window.addEventListener('focus', onWindowFocus);

    const textarea = term.textarea;
    if (textarea) {
      textarea.addEventListener('focus', onFocus);
      textarea.addEventListener('keydown', onKeyDown, true);
      textarea.addEventListener('compositionstart', onCompositionStartCapture, true);
      textarea.addEventListener('compositionupdate', onCompositionUpdate);
      textarea.addEventListener('compositionend', onCompositionEnd);
      this.disposers.push(
        () => textarea.removeEventListener('focus', onFocus),
        () => textarea.removeEventListener('keydown', onKeyDown, true),
        () => textarea.removeEventListener('compositionstart', onCompositionStartCapture, true),
        () => textarea.removeEventListener('compositionupdate', onCompositionUpdate),
        () => textarea.removeEventListener('compositionend', onCompositionEnd),
      );
    }

    const cursorDisposable = term.onCursorMove(() => {
      this.contextMenuActive = false;
      this.sync();
    });
    const renderDisposable = term.onRender(sync);
    const resizeDisposable = term.onResize(syncSoon);
    const scrollDisposable = term.onScroll(sync);
    const writeDisposable = term.onWriteParsed(sync);

    this.disposers.push(
      () => container.removeEventListener('contextmenu', onContextMenu, true),
      () => container.removeEventListener('mousedown', onMouseDown, true),
      () => window.removeEventListener('focus', onWindowFocus),
      () => cursorDisposable.dispose(),
      () => renderDisposable.dispose(),
      () => resizeDisposable.dispose(),
      () => scrollDisposable.dispose(),
      () => writeDisposable.dispose(),
    );

    this.sync();
    this.rafId = window.requestAnimationFrame(() => {
      this.rafId = null;
      this.sync();
    });
  }

  public sync(): void {
    if (this.contextMenuActive) return;

    const textarea = this.term.textarea;
    const root = this.term.element;
    if (!textarea || !root) return;

    const screen = root.querySelector<HTMLElement>('.xterm-screen');
    if (!screen) return;

    const screenRect = screen.getBoundingClientRect();
    const compositionView = root.querySelector<HTMLElement>('.composition-view');
    const compositionWidth =
      this.composing && compositionView ? compositionView.getBoundingClientRect().width : 0;

    const buffer = this.term.buffer.active;
    const anchor = computeImeAnchorRect({
      cursorX: buffer.cursorX,
      cursorY: buffer.cursorY,
      baseY: buffer.baseY,
      viewportY: buffer.viewportY,
      cols: this.term.cols,
      rows: this.term.rows,
      screenWidth: screenRect.width,
      screenHeight: screenRect.height,
      compositionWidth,
    });
    if (!anchor) return;

    const fontSize = this.term.options.fontSize ?? 13;
    const fontFamily = this.term.options.fontFamily ?? 'monospace';

    textarea.style.left = `${anchor.left}px`;
    textarea.style.top = `${anchor.top}px`;
    textarea.style.width = `${anchor.width}px`;
    textarea.style.height = `${anchor.height}px`;
    textarea.style.lineHeight = `${anchor.cellHeight}px`;
    textarea.style.fontSize = `${fontSize}px`;
    textarea.style.fontFamily = fontFamily;
    textarea.style.zIndex = '-5';

    if (this.composing && compositionView) {
      compositionView.style.left = `${anchor.left}px`;
      compositionView.style.top = `${anchor.top}px`;
      compositionView.style.height = `${anchor.cellHeight}px`;
      compositionView.style.lineHeight = `${anchor.cellHeight}px`;
      compositionView.style.fontSize = `${fontSize}px`;
      compositionView.style.fontFamily = fontFamily;
    }
  }

  public dispose(): void {
    if (this.deferredTimer !== null) {
      window.clearTimeout(this.deferredTimer);
      this.deferredTimer = null;
    }
    if (this.rafId !== null) {
      window.cancelAnimationFrame(this.rafId);
      this.rafId = null;
    }
    for (const dispose of this.disposers) dispose();
  }

  private scheduleSync(): void {
    if (this.deferredTimer !== null) {
      window.clearTimeout(this.deferredTimer);
    }
    this.deferredTimer = window.setTimeout(() => {
      this.deferredTimer = null;
      this.sync();
    }, 0);
  }
}
