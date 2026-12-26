import { describe, expect, it } from 'vitest';
import {
  DEFAULT_LEFT_PANE_WIDTH,
  DEFAULT_PANE_WIDTHS,
  DEFAULT_RIGHT_PANE_WIDTH,
  MAX_SIDE_PANE_WIDTH,
  MIN_CENTER_PANE_WIDTH,
  MIN_LEFT_PANE_WIDTH,
  MIN_RIGHT_PANE_WIDTH,
  clampPaneWidths,
  parseStoredPaneWidths,
  resizeLeftPane,
  resizeRightPane,
  serializePaneWidths,
} from '../rules/paneLayout';

describe('paneLayout', () => {
  it('preserves preferred widths when container has plenty of room', () => {
    const widths = clampPaneWidths({ left: 360, right: 420 }, 1480, {
      hasLeft: true,
      hasRight: true,
    });
    expect(widths).toEqual({ left: 360, right: 420 });
  });

  it('shrinks side panes proportionally on narrower windows while keeping center minimum width', () => {
    const widths = clampPaneWidths({ left: 500, right: 500 }, 1024, {
      hasLeft: true,
      hasRight: true,
    });
    expect(widths.left).toBeGreaterThanOrEqual(MIN_LEFT_PANE_WIDTH);
    expect(widths.right).toBeGreaterThanOrEqual(MIN_RIGHT_PANE_WIDTH);
    expect(1024 - widths.left - widths.right).toBeGreaterThanOrEqual(MIN_CENTER_PANE_WIDTH);
  });

  it('clamps left pane drags to minimum, maximum, and available center room', () => {
    const tooSmall = resizeLeftPane({ left: 320, right: 372 }, 50, 1480, true);
    expect(tooSmall.left).toBe(MIN_LEFT_PANE_WIDTH);

    const tooWide = resizeLeftPane({ left: 320, right: 372 }, 900, 1480, true);
    expect(tooWide.left).toBe(MAX_SIDE_PANE_WIDTH);

    const limitedByCenter = resizeLeftPane({ left: 320, right: 500 }, 600, 1100, true);
    expect(limitedByCenter.left).toBe(1100 - MIN_CENTER_PANE_WIDTH - 500);
  });

  it('clamps right pane drags to minimum, maximum, and available center room', () => {
    const tooSmall = resizeRightPane({ left: 320, right: 372 }, 100, 1480, true);
    expect(tooSmall.right).toBe(MIN_RIGHT_PANE_WIDTH);

    const tooWide = resizeRightPane({ left: 320, right: 372 }, 900, 1480, true);
    expect(tooWide.right).toBe(MAX_SIDE_PANE_WIDTH);

    const limitedByCenter = resizeRightPane({ left: 420, right: 372 }, 600, 1100, true);
    expect(limitedByCenter.right).toBe(1100 - MIN_CENTER_PANE_WIDTH - 420);
  });

  it('parses and serializes stored widths safely with fallback on malformed input', () => {
    const roundTripped = parseStoredPaneWidths(serializePaneWidths({ left: 280, right: 440 }));
    expect(roundTripped).toEqual({ left: 280, right: 440 });

    expect(parseStoredPaneWidths(null)).toEqual(DEFAULT_PANE_WIDTHS);
    expect(parseStoredPaneWidths('{broken')).toEqual(DEFAULT_PANE_WIDTHS);
    expect(parseStoredPaneWidths(JSON.stringify({ left: 10, right: 9999 }))).toEqual({
      left: MIN_LEFT_PANE_WIDTH,
      right: MAX_SIDE_PANE_WIDTH,
    });
    expect(parseStoredPaneWidths(JSON.stringify({ left: 'bad' }))).toEqual({
      left: DEFAULT_LEFT_PANE_WIDTH,
      right: DEFAULT_RIGHT_PANE_WIDTH,
    });
  });
});
