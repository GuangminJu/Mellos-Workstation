import type { Terminal } from '@xterm/xterm';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { NewestLineFollower } from '../terminal/newestLineFollower';

type Listener = (event: unknown) => void;

class FakeEventTarget {
  private readonly listeners = new Map<string, Set<Listener>>();

  public addEventListener(type: string, listener: Listener): void {
    const bucket = this.listeners.get(type) ?? new Set();
    bucket.add(listener);
    this.listeners.set(type, bucket);
  }

  public removeEventListener(type: string, listener: Listener): void {
    this.listeners.get(type)?.delete(listener);
  }

  public emit(type: string, event: unknown = {}): void {
    for (const listener of this.listeners.get(type) ?? []) {
      listener(event);
    }
  }

  public listenerCount(type: string): number {
    return this.listeners.get(type)?.size ?? 0;
  }
}

function createFakeTerminal(initialBaseY = 100) {
  const active = { baseY: initialBaseY, viewportY: initialBaseY };
  let writeParsedListener: (() => void) | null = null;
  const scrollToBottom = vi.fn(() => {
    active.viewportY = active.baseY;
  });
  const disposeWriteParsed = vi.fn(() => {
    writeParsedListener = null;
  });
  const term = {
    buffer: { active },
    scrollToBottom,
    onWriteParsed: vi.fn((cb: () => void) => {
      writeParsedListener = cb;
      return { dispose: disposeWriteParsed };
    }),
  } as unknown as Terminal;

  return {
    term,
    active,
    scrollToBottom,
    disposeWriteParsed,
    emitWriteParsed: () => writeParsedListener?.(),
  };
}

describe('NewestLineFollower', () => {
  const originalWindow = globalThis.window;
  let fakeWindowTarget: FakeEventTarget;

  beforeEach(() => {
    vi.useFakeTimers();
    fakeWindowTarget = new FakeEventTarget();
    globalThis.window = {
      addEventListener: fakeWindowTarget.addEventListener.bind(fakeWindowTarget),
      removeEventListener: fakeWindowTarget.removeEventListener.bind(fakeWindowTarget),
      setTimeout: globalThis.setTimeout.bind(globalThis),
      clearTimeout: globalThis.clearTimeout.bind(globalThis),
    } as unknown as Window & typeof globalThis;
  });

  afterEach(() => {
    vi.useRealTimers();
    globalThis.window = originalWindow;
  });

  it('pulls back to the newest line when a program redraw or resize resets viewportY', () => {
    const fake = createFakeTerminal(120);
    const container = new FakeEventTarget();
    const follower = new NewestLineFollower(fake.term, container as unknown as HTMLElement);

    // Simulates ESC[3J / scrollback reset pulling viewportY to 0 without user input.
    fake.active.viewportY = 0;
    fake.emitWriteParsed();

    expect(fake.scrollToBottom).toHaveBeenCalledTimes(1);
    expect(fake.active.viewportY).toBe(120);
    follower.dispose();
  });

  it('does not pull back on output arriving right after a wheel scroll', () => {
    const fake = createFakeTerminal(100);
    const container = new FakeEventTarget();
    const follower = new NewestLineFollower(fake.term, container as unknown as HTMLElement);

    container.emit('wheel');
    fake.active.viewportY = 60;
    // Output arrives before the 60ms settle window completes.
    fake.emitWriteParsed();
    expect(fake.scrollToBottom).not.toHaveBeenCalled();

    vi.advanceTimersByTime(60);
    fake.emitWriteParsed();
    expect(fake.scrollToBottom).not.toHaveBeenCalled();
    expect(fake.active.viewportY).toBe(60);

    follower.dispose();
  });

  it('resumes following once the user scrolls back to the newest line', () => {
    const fake = createFakeTerminal(100);
    const container = new FakeEventTarget();
    const follower = new NewestLineFollower(fake.term, container as unknown as HTMLElement);

    container.emit('wheel');
    fake.active.viewportY = 40;
    vi.advanceTimersByTime(60);

    // User scrolls back to bottom.
    container.emit('wheel');
    fake.active.viewportY = 100;
    vi.advanceTimersByTime(60);

    // Subsequent resize jump is pulled back down.
    fake.active.baseY = 110;
    fake.active.viewportY = 90;
    follower.follow();
    expect(fake.scrollToBottom).toHaveBeenCalledTimes(1);
    expect(fake.active.viewportY).toBe(110);

    follower.dispose();
  });

  it('respects pointer drag on the scrollbar and scroll keys only', () => {
    const fake = createFakeTerminal(80);
    const container = new FakeEventTarget();
    const follower = new NewestLineFollower(fake.term, container as unknown as HTMLElement);

    container.emit('pointerdown');
    fake.active.viewportY = 20;
    fake.emitWriteParsed();
    expect(fake.scrollToBottom).not.toHaveBeenCalled();

    fakeWindowTarget.emit('pointerup');
    fake.emitWriteParsed();
    expect(fake.scrollToBottom).not.toHaveBeenCalled();

    // Switching units resets readingOlder.
    follower.startOver();
    fake.emitWriteParsed();
    expect(fake.scrollToBottom).toHaveBeenCalledTimes(1);

    // Non-scroll key does not pause following; PageUp does.
    container.emit('keydown', { key: 'a' });
    fake.active.viewportY = 10;
    fake.emitWriteParsed();
    expect(fake.scrollToBottom).toHaveBeenCalledTimes(2);

    container.emit('keydown', { key: 'PageUp' });
    fake.active.viewportY = 15;
    vi.advanceTimersByTime(60);
    fake.emitWriteParsed();
    expect(fake.scrollToBottom).toHaveBeenCalledTimes(2);

    follower.dispose();
  });

  it('removes listeners and disposables on dispose', () => {
    const fake = createFakeTerminal(50);
    const container = new FakeEventTarget();
    const follower = new NewestLineFollower(fake.term, container as unknown as HTMLElement);

    expect(container.listenerCount('wheel')).toBe(1);
    expect(fakeWindowTarget.listenerCount('pointerup')).toBe(1);

    follower.dispose();
    expect(container.listenerCount('wheel')).toBe(0);
    expect(container.listenerCount('keydown')).toBe(0);
    expect(container.listenerCount('pointerdown')).toBe(0);
    expect(fakeWindowTarget.listenerCount('pointerup')).toBe(0);
    expect(fake.disposeWriteParsed).toHaveBeenCalledTimes(1);
  });
});
