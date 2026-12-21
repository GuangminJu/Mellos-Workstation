import type { Terminal } from '@xterm/xterm';

/** How long after a wheel turn or a key the terminal has moved to where that input sent it. */
const SCROLL_SETTLE_MS = 60;

/** The keys xterm scrolls the scrollback with. */
const SCROLL_KEYS: ReadonlySet<string> = new Set(['PageUp', 'PageDown', 'Home', 'End']);

/**
 * Keeps a terminal on its newest line unless the user has scrolled up to read older ones.
 *
 * xterm keeps this rule itself, but takes every move of its scroll box for the user's. When a
 * program clears the scrollback and prints it again (Codex does on every resize: ESC[3J and
 * then the whole conversation), the browser pulls the box back to the top of the emptied
 * area, xterm reads that as the user scrolling up, and stays at the top while the text is
 * printed again below. So whether the user reads older lines is taken here from the user's
 * own input only: the wheel, the keys, and the pointer on the scrollbar.
 */
export class NewestLineFollower {
  private readingOlder = false;
  private pointerHeld = false;
  private settleTimer: number | null = null;
  private readonly disposers: Array<() => void> = [];

  public constructor(
    private readonly term: Terminal,
    container: HTMLElement,
  ) {
    const afterUserInput = () => this.userScrolled();
    const afterKey = (event: KeyboardEvent) => {
      if (SCROLL_KEYS.has(event.key)) this.userScrolled();
    };
    const pointerDown = () => {
      this.pointerHeld = true;
    };
    const pointerUp = () => {
      if (!this.pointerHeld) return;
      this.pointerHeld = false;
      this.readingOlder = this.isAboveNewest();
    };
    container.addEventListener('wheel', afterUserInput, { capture: true, passive: true });
    container.addEventListener('keydown', afterKey, { capture: true });
    container.addEventListener('pointerdown', pointerDown, { capture: true });
    window.addEventListener('pointerup', pointerUp);
    const written = term.onWriteParsed(() => this.follow());
    this.disposers.push(
      () => container.removeEventListener('wheel', afterUserInput, { capture: true }),
      () => container.removeEventListener('keydown', afterKey, { capture: true }),
      () => container.removeEventListener('pointerdown', pointerDown, { capture: true }),
      () => window.removeEventListener('pointerup', pointerUp),
      () => written.dispose(),
    );
  }

  /** The user moved the terminal by a control outside it, or may have by input inside it. */
  public userScrolled(): void {
    if (this.settleTimer !== null) window.clearTimeout(this.settleTimer);
    this.settleTimer = window.setTimeout(() => {
      this.settleTimer = null;
      this.readingOlder = this.isAboveNewest();
    }, SCROLL_SETTLE_MS);
  }

  /** Another program's output is about to be shown: nobody has scrolled in it yet. */
  public startOver(): void {
    this.readingOlder = false;
  }

  /**
   * Goes to the newest line unless the user is reading older ones, or is moving the terminal
   * right now: output that arrives between a wheel turn and its settling must not undo it.
   */
  public follow(): void {
    const userIsMoving = this.pointerHeld || this.settleTimer !== null;
    if (!this.readingOlder && !userIsMoving && this.isAboveNewest()) {
      this.term.scrollToBottom();
    }
  }

  public dispose(): void {
    if (this.settleTimer !== null) window.clearTimeout(this.settleTimer);
    for (const dispose of this.disposers) dispose();
  }

  private isAboveNewest(): boolean {
    const buffer = this.term.buffer.active;
    return buffer.viewportY < buffer.baseY;
  }
}
