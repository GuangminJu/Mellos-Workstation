import { useRef, useState, type KeyboardEvent, type PointerEvent } from 'react';

const KEYBOARD_STEP_PX = 16;
const KEYBOARD_LARGE_STEP_PX = 48;

export interface PaneResizeHandleProps {
  /** Whether moving the pointer right grows (`left` pane) or shrinks (`right` pane) the controlled pane. */
  readonly side: 'left' | 'right';
  readonly value: number;
  readonly min: number;
  readonly max: number;
  readonly label: string;
  readonly onChange: (nextWidth: number) => void;
  readonly onReset: () => void;
  readonly onDraggingChange?: (dragging: boolean) => void;
}

export function PaneResizeHandle({
  side,
  value,
  min,
  max,
  label,
  onChange,
  onReset,
  onDraggingChange,
}: PaneResizeHandleProps) {
  const [dragging, setDragging] = useState(false);
  const dragOriginRef = useRef<{ readonly startX: number; readonly startWidth: number } | null>(
    null,
  );

  function finishDrag(target: HTMLDivElement, pointerId: number) {
    if (!dragOriginRef.current) return;
    dragOriginRef.current = null;
    setDragging(false);
    onDraggingChange?.(false);
    if (target.hasPointerCapture(pointerId)) {
      target.releasePointerCapture(pointerId);
    }
  }

  function handlePointerDown(event: PointerEvent<HTMLDivElement>) {
    if (event.button !== 0) return;
    event.preventDefault();
    dragOriginRef.current = { startX: event.clientX, startWidth: value };
    setDragging(true);
    onDraggingChange?.(true);
    event.currentTarget.setPointerCapture(event.pointerId);
  }

  function handlePointerMove(event: PointerEvent<HTMLDivElement>) {
    const origin = dragOriginRef.current;
    if (!origin) return;
    const deltaX = event.clientX - origin.startX;
    const nextWidth = side === 'left' ? origin.startWidth + deltaX : origin.startWidth - deltaX;
    onChange(nextWidth);
  }

  function handlePointerUp(event: PointerEvent<HTMLDivElement>) {
    finishDrag(event.currentTarget, event.pointerId);
  }

  function handleKeyDown(event: KeyboardEvent<HTMLDivElement>) {
    if (event.key === 'Home') {
      event.preventDefault();
      onReset();
      return;
    }
    const step = event.shiftKey ? KEYBOARD_LARGE_STEP_PX : KEYBOARD_STEP_PX;
    if (event.key === 'ArrowLeft') {
      event.preventDefault();
      onChange(side === 'left' ? value - step : value + step);
    } else if (event.key === 'ArrowRight') {
      event.preventDefault();
      onChange(side === 'left' ? value + step : value - step);
    }
  }

  return (
    <div
      role="separator"
      tabIndex={0}
      aria-orientation="vertical"
      aria-label={label}
      aria-valuemin={min}
      aria-valuemax={max}
      aria-valuenow={value}
      title={label}
      className={`pane-resizer ${dragging ? 'dragging' : ''}`}
      data-pane-resizer={side}
      onPointerDown={handlePointerDown}
      onPointerMove={handlePointerMove}
      onPointerUp={handlePointerUp}
      onPointerCancel={handlePointerUp}
      onDoubleClick={(event) => {
        event.preventDefault();
        onReset();
      }}
      onKeyDown={handleKeyDown}
    />
  );
}
