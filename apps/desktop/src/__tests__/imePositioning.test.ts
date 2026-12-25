import { describe, expect, it } from 'vitest';
import { computeImeAnchorRect } from '../terminal/imePositioning';

describe('computeImeAnchorRect', () => {
  it('places the anchor at the exact cursor cell inside the terminal screen', () => {
    const rect = computeImeAnchorRect({
      cursorX: 10,
      cursorY: 5,
      baseY: 0,
      viewportY: 0,
      cols: 100,
      rows: 40,
      screenWidth: 800,
      screenHeight: 720,
    });

    expect(rect).toEqual({
      left: 80,
      top: 90,
      width: 16,
      height: 18,
      cellWidth: 8,
      cellHeight: 18,
      cursorInViewport: true,
    });
  });

  it('accounts for scrollback viewportY so the IME stays on the visual cursor row', () => {
    const rect = computeImeAnchorRect({
      cursorX: 4,
      cursorY: 10,
      baseY: 200,
      viewportY: 195,
      cols: 80,
      rows: 30,
      screenWidth: 640,
      screenHeight: 540,
    });

    // visualRow = 200 + 10 - 195 = 15
    expect(rect).not.toBeNull();
    expect(rect?.top).toBe(15 * 18);
    expect(rect?.cursorInViewport).toBe(true);
  });

  it('clamps inside viewport bounds when scrolled away instead of going off-screen', () => {
    const scrolledUp = computeImeAnchorRect({
      cursorX: 12,
      cursorY: 25,
      baseY: 500,
      viewportY: 100,
      cols: 80,
      rows: 30,
      screenWidth: 640,
      screenHeight: 540,
    });

    expect(scrolledUp).not.toBeNull();
    expect(scrolledUp?.cursorInViewport).toBe(false);
    expect(scrolledUp?.top).toBe(29 * 18);
    expect(scrolledUp?.left).toBe(96);
  });

  it('clamps right-edge cursor coordinates so width never overflows or collapses to zero', () => {
    const rect = computeImeAnchorRect({
      cursorX: 79,
      cursorY: 29,
      baseY: 0,
      viewportY: 0,
      cols: 80,
      rows: 30,
      screenWidth: 640,
      screenHeight: 540,
    });

    expect(rect).not.toBeNull();
    expect(rect!.left).toBeGreaterThanOrEqual(0);
    expect(rect!.left + rect!.width).toBeLessThanOrEqual(640);
    expect(rect!.width).toBeGreaterThanOrEqual(16);
    expect(rect!.height).toBeGreaterThanOrEqual(16);
  });

  it('expands width to cover active composition preedit text without overflowing screen width', () => {
    const rect = computeImeAnchorRect({
      cursorX: 70,
      cursorY: 10,
      baseY: 0,
      viewportY: 0,
      cols: 80,
      rows: 30,
      screenWidth: 640,
      screenHeight: 540,
      compositionWidth: 140,
    });

    expect(rect).not.toBeNull();
    expect(rect!.left).toBe(560);
    expect(rect!.width).toBe(80);
  });

  it('returns null when layout dimensions are not yet measured', () => {
    expect(
      computeImeAnchorRect({
        cursorX: 0,
        cursorY: 0,
        baseY: 0,
        viewportY: 0,
        cols: 80,
        rows: 24,
        screenWidth: 0,
        screenHeight: 0,
      }),
    ).toBeNull();
  });
});
