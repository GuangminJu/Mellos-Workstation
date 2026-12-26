export const DEFAULT_LEFT_PANE_WIDTH = 320;
export const DEFAULT_RIGHT_PANE_WIDTH = 372;
export const MIN_LEFT_PANE_WIDTH = 200;
export const MIN_RIGHT_PANE_WIDTH = 260;
export const MIN_CENTER_PANE_WIDTH = 320;
export const MAX_SIDE_PANE_WIDTH = 640;

export const PANE_WIDTHS_STORAGE_KEY = 'mellos.paneWidths.v1';

export interface PaneWidths {
  readonly left: number;
  readonly right: number;
}

export const DEFAULT_PANE_WIDTHS: PaneWidths = {
  left: DEFAULT_LEFT_PANE_WIDTH,
  right: DEFAULT_RIGHT_PANE_WIDTH,
};

function clamp(value: number, min: number, max: number): number {
  if (!Number.isFinite(value)) return min;
  if (max < min) return min;
  if (value < min) return min;
  if (value > max) return max;
  return Math.round(value);
}

/**
 * Clamps saved or default side-pane widths to the current `.workspace-body` container width so the
 * center terminal always keeps at least `MIN_CENTER_PANE_WIDTH` pixels whenever space allows.
 */
export function clampPaneWidths(
  preferred: PaneWidths,
  containerWidth: number,
  options: { readonly hasLeft: boolean; readonly hasRight: boolean },
): PaneWidths {
  const baseLeft = clamp(preferred.left, MIN_LEFT_PANE_WIDTH, MAX_SIDE_PANE_WIDTH);
  const baseRight = clamp(preferred.right, MIN_RIGHT_PANE_WIDTH, MAX_SIDE_PANE_WIDTH);

  if (!Number.isFinite(containerWidth) || containerWidth <= 0) {
    return { left: baseLeft, right: baseRight };
  }

  const availableForSides = Math.max(0, Math.floor(containerWidth - MIN_CENTER_PANE_WIDTH));

  if (options.hasLeft && !options.hasRight) {
    return {
      left: clamp(baseLeft, Math.min(MIN_LEFT_PANE_WIDTH, availableForSides), availableForSides),
      right: baseRight,
    };
  }

  if (!options.hasLeft && options.hasRight) {
    return {
      left: baseLeft,
      right: clamp(baseRight, Math.min(MIN_RIGHT_PANE_WIDTH, availableForSides), availableForSides),
    };
  }

  if (!options.hasLeft && !options.hasRight) {
    return { left: baseLeft, right: baseRight };
  }

  if (baseLeft + baseRight <= availableForSides) {
    return { left: baseLeft, right: baseRight };
  }

  const minSum = MIN_LEFT_PANE_WIDTH + MIN_RIGHT_PANE_WIDTH;
  if (availableForSides <= minSum) {
    const ratio = MIN_LEFT_PANE_WIDTH / minSum;
    const left = Math.max(0, Math.floor(availableForSides * ratio));
    const right = Math.max(0, availableForSides - left);
    return { left, right };
  }

  // Shrink both sides proportionally above their minimums so neither jumps abruptly on narrow windows.
  const excess = baseLeft + baseRight - availableForSides;
  const leftSlack = baseLeft - MIN_LEFT_PANE_WIDTH;
  const rightSlack = baseRight - MIN_RIGHT_PANE_WIDTH;
  const totalSlack = leftSlack + rightSlack;
  if (totalSlack <= 0) {
    return { left: MIN_LEFT_PANE_WIDTH, right: MIN_RIGHT_PANE_WIDTH };
  }

  const leftReduction = Math.round((excess * leftSlack) / totalSlack);
  const left = clamp(baseLeft - leftReduction, MIN_LEFT_PANE_WIDTH, baseLeft);
  const right = clamp(availableForSides - left, MIN_RIGHT_PANE_WIDTH, baseRight);
  return { left, right };
}

/** Computes the next pane widths while dragging the left divider. */
export function resizeLeftPane(
  current: PaneWidths,
  desiredLeft: number,
  containerWidth: number,
  hasRight: boolean,
): PaneWidths {
  const rightWidth = hasRight ? current.right : 0;
  const maxLeft =
    Number.isFinite(containerWidth) && containerWidth > 0
      ? Math.min(MAX_SIDE_PANE_WIDTH, Math.floor(containerWidth - MIN_CENTER_PANE_WIDTH - rightWidth))
      : MAX_SIDE_PANE_WIDTH;
  const boundedMax = Math.max(MIN_LEFT_PANE_WIDTH, maxLeft);
  return {
    left: clamp(desiredLeft, MIN_LEFT_PANE_WIDTH, boundedMax),
    right: current.right,
  };
}

/** Computes the next pane widths while dragging the right divider. */
export function resizeRightPane(
  current: PaneWidths,
  desiredRight: number,
  containerWidth: number,
  hasLeft: boolean,
): PaneWidths {
  const leftWidth = hasLeft ? current.left : 0;
  const maxRight =
    Number.isFinite(containerWidth) && containerWidth > 0
      ? Math.min(MAX_SIDE_PANE_WIDTH, Math.floor(containerWidth - MIN_CENTER_PANE_WIDTH - leftWidth))
      : MAX_SIDE_PANE_WIDTH;
  const boundedMax = Math.max(MIN_RIGHT_PANE_WIDTH, maxRight);
  return {
    left: current.left,
    right: clamp(desiredRight, MIN_RIGHT_PANE_WIDTH, boundedMax),
  };
}

export function parseStoredPaneWidths(raw: string | null): PaneWidths {
  if (!raw) return DEFAULT_PANE_WIDTHS;
  try {
    const parsed: unknown = JSON.parse(raw);
    if (typeof parsed !== 'object' || parsed === null) {
      return DEFAULT_PANE_WIDTHS;
    }
    const record = parsed as Record<string, unknown>;
    const left =
      typeof record.left === 'number' && Number.isFinite(record.left)
        ? clamp(record.left, MIN_LEFT_PANE_WIDTH, MAX_SIDE_PANE_WIDTH)
        : DEFAULT_LEFT_PANE_WIDTH;
    const right =
      typeof record.right === 'number' && Number.isFinite(record.right)
        ? clamp(record.right, MIN_RIGHT_PANE_WIDTH, MAX_SIDE_PANE_WIDTH)
        : DEFAULT_RIGHT_PANE_WIDTH;
    return { left, right };
  } catch {
    return DEFAULT_PANE_WIDTHS;
  }
}

export function serializePaneWidths(widths: PaneWidths): string {
  return JSON.stringify({
    left: clamp(widths.left, MIN_LEFT_PANE_WIDTH, MAX_SIDE_PANE_WIDTH),
    right: clamp(widths.right, MIN_RIGHT_PANE_WIDTH, MAX_SIDE_PANE_WIDTH),
  });
}

export function loadPaneWidths(): PaneWidths {
  if (typeof window === 'undefined') return DEFAULT_PANE_WIDTHS;
  try {
    return parseStoredPaneWidths(window.localStorage.getItem(PANE_WIDTHS_STORAGE_KEY));
  } catch {
    return DEFAULT_PANE_WIDTHS;
  }
}

export function savePaneWidths(widths: PaneWidths): void {
  if (typeof window === 'undefined') return;
  try {
    window.localStorage.setItem(PANE_WIDTHS_STORAGE_KEY, serializePaneWidths(widths));
  } catch {
    // Ignore storage quota / disabled storage errors.
  }
}
