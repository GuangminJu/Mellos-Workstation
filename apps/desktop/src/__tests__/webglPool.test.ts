import type { Terminal } from '@xterm/xterm';
import { describe, expect, it, vi } from 'vitest';
import { readSmartClipboardPayload } from '../terminal/clipboardPaste';
import { decideTerminalKeyAction } from '../terminal/terminalInputPolicy';
import {
  MAX_WEBGL_CONTEXTS,
  WebglContextPool,
  type RendererMode,
  type WebglAddonLike,
} from '../terminal/webglPool';

function makeFakeTerminal(): Terminal {
  return {
    loadAddon: vi.fn(),
  } as unknown as Terminal;
}

function makeFakeWebglAddon() {
  let lossCallback: (() => void) | null = null;
  const dispose = vi.fn();
  const addon: WebglAddonLike = {
    activate: vi.fn(),
    onContextLoss: vi.fn((cb: () => void) => {
      lossCallback = cb;
      return { dispose: vi.fn() };
    }),
    dispose,
  };
  return {
    addon,
    dispose,
    triggerContextLoss: () => lossCallback?.(),
  };
}

describe('WebGL Context Pool & Terminal Input Policy', () => {
  it('enforces max 4 active WebGL contexts and evicts LRU slot cleanly to DOM fallback', () => {
    const pool = new WebglContextPool(MAX_WEBGL_CONTEXTS);
    const modes = new Map<string, RendererMode>();
    const disposes: ReturnType<typeof vi.fn>[] = [];

    for (let i = 1; i <= 4; i += 1) {
      const fake = makeFakeWebglAddon();
      disposes.push(fake.dispose);
      const outcome = pool.acquire(
        `slot-${i}`,
        makeFakeTerminal(),
        () => fake.addon,
        (mode) => modes.set(`slot-${i}`, mode),
      );
      expect(outcome.kind).toBe('attached');
    }
    expect(pool.activeCount()).toBe(4);

    // Touch slot-1 so slot-2 becomes least recently used.
    pool.acquire(
      'slot-1',
      makeFakeTerminal(),
      () => makeFakeWebglAddon().addon,
      () => {},
    );

    const fifth = makeFakeWebglAddon();
    pool.acquire(
      'slot-5',
      makeFakeTerminal(),
      () => fifth.addon,
      (mode) => modes.set('slot-5', mode),
    );

    expect(pool.activeCount()).toBe(4);
    expect(pool.hasActiveSlot('slot-2')).toBe(false);
    expect(pool.hasActiveSlot('slot-5')).toBe(true);
    expect(disposes[1]).toHaveBeenCalledTimes(1);
    expect(modes.get('slot-2')).toBe('dom-fallback');
  });

  it('falls back gracefully to DOM renderer on WebGL context loss', () => {
    const pool = new WebglContextPool(4);
    const fake = makeFakeWebglAddon();
    let mode: RendererMode = 'dom-fallback';

    pool.acquire(
      'slot-red',
      makeFakeTerminal(),
      () => fake.addon,
      (next) => {
        mode = next;
      },
    );

    expect(mode).toBe('webgl');
    expect(pool.activeCount()).toBe(1);

    fake.triggerContextLoss();

    expect(mode).toBe('dom-fallback');
    expect(pool.activeCount()).toBe(0);
    expect(fake.dispose).toHaveBeenCalledTimes(1);
  });

  it('guards against synchronous WebGL context loss fired during terminal.loadAddon', () => {
    const pool = new WebglContextPool(4);
    const fake = makeFakeWebglAddon();
    const terminal = {
      loadAddon: vi.fn(() => {
        fake.triggerContextLoss();
      }),
    } as unknown as Terminal;
    let mode: RendererMode = 'webgl';

    const outcome = pool.acquire(
      'slot-sync-loss',
      terminal,
      () => fake.addon,
      (next) => {
        mode = next;
      },
    );

    expect(outcome).toEqual({
      kind: 'fallback',
      mode: 'dom-fallback',
      reason: 'webgl_context_lost_during_attach',
    });
    expect(mode).toBe('dom-fallback');
    expect(pool.activeCount()).toBe(0);
    expect(pool.hasActiveSlot('slot-sync-loss')).toBe(false);
    expect(fake.dispose).toHaveBeenCalledTimes(1);
  });

  it('ignores stale onContextLoss from an evicted or replaced addon', () => {
    const pool = new WebglContextPool(4);
    const first = makeFakeWebglAddon();
    const second = makeFakeWebglAddon();
    let mode: RendererMode = 'dom-fallback';

    pool.acquire('slot-reuse', makeFakeTerminal(), () => first.addon, (next) => {
      mode = next;
    });
    pool.release('slot-reuse');
    pool.acquire('slot-reuse', makeFakeTerminal(), () => second.addon, (next) => {
      mode = next;
    });

    first.triggerContextLoss();

    expect(mode).toBe('webgl');
    expect(pool.hasActiveSlot('slot-reuse')).toBe(true);
    expect(second.dispose).not.toHaveBeenCalled();
  });

  it('preserves Windows IME composition and handles Shift+Enter & smart Ctrl+C/V', () => {
    expect(
      decideTerminalKeyAction({
        type: 'keydown',
        key: 'Enter',
        ctrlKey: false,
        shiftKey: true,
        altKey: false,
        metaKey: false,
        isComposing: true,
        keyCode: 229,
        hasSelection: false,
      }),
    ).toEqual({ kind: 'passthrough' });

    expect(
      decideTerminalKeyAction({
        type: 'keydown',
        key: 'Enter',
        ctrlKey: false,
        shiftKey: true,
        altKey: false,
        metaKey: false,
        isComposing: false,
        keyCode: 13,
        hasSelection: false,
      }),
    ).toEqual({ kind: 'send-shift-enter' });

    expect(
      decideTerminalKeyAction({
        type: 'keydown',
        key: 'c',
        ctrlKey: true,
        shiftKey: false,
        altKey: false,
        metaKey: false,
        isComposing: false,
        keyCode: 67,
        hasSelection: true,
      }),
    ).toEqual({ kind: 'copy-selection' });

    expect(
      decideTerminalKeyAction({
        type: 'keydown',
        key: 'c',
        ctrlKey: true,
        shiftKey: false,
        altKey: false,
        metaKey: false,
        isComposing: false,
        keyCode: 67,
        hasSelection: false,
      }),
    ).toEqual({ kind: 'passthrough' });

    expect(
      decideTerminalKeyAction({
        type: 'keydown',
        key: 'v',
        ctrlKey: true,
        shiftKey: false,
        altKey: false,
        metaKey: false,
        isComposing: false,
        keyCode: 86,
        hasSelection: false,
      }),
    ).toEqual({ kind: 'paste-clipboard' });
  });

  it('falls back to clipboard.readText when clipboard.read rejects or is absent', async () => {
    const onText = vi.fn();
    const onImage = vi.fn();
    const onFailure = vi.fn();

    await readSmartClipboardPayload(onText, onImage, onFailure, {
      read: vi.fn(async () => {
        throw new Error('NotAllowedError');
      }),
      readText: vi.fn(async () => 'fallback text'),
    });
    expect(onText).toHaveBeenCalledWith('fallback text');
    expect(onImage).not.toHaveBeenCalled();
    expect(onFailure).not.toHaveBeenCalled();

    onText.mockClear();
    await readSmartClipboardPayload(onText, onImage, onFailure, {
      readText: vi.fn(async () => 'plain text without read()'),
    });
    expect(onText).toHaveBeenCalledWith('plain text without read()');
    expect(onFailure).not.toHaveBeenCalled();
  });
});
