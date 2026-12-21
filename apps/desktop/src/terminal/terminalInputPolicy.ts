export interface TerminalKeySnapshot {
  readonly type: string;
  readonly key: string;
  readonly ctrlKey: boolean;
  readonly shiftKey: boolean;
  readonly altKey: boolean;
  readonly metaKey: boolean;
  readonly isComposing: boolean;
  readonly keyCode: number;
  readonly hasSelection: boolean;
}

export type TerminalKeyDecision =
  | { readonly kind: 'passthrough' }
  | { readonly kind: 'send-shift-enter' }
  | { readonly kind: 'copy-selection' }
  | { readonly kind: 'paste-clipboard' };

const IME_PROCESS_KEY_CODE = 229;

/**
 * Shift+Enter pressed, as the Windows console takes a key that the terminal's own input
 * encoding cannot tell from Enter: ESC [ Vk ; Sc ; Uc ; Kd ; Cs ; Rc _ (win32-input-mode), with
 * Vk 13 and Sc 28 for Enter and Cs 16 for Shift held. The program in the terminal then sees the
 * key the user pressed and breaks the line if that is what it does on Shift+Enter. A bare line
 * feed is not that key: Codex ignores it.
 */
export const SHIFT_ENTER_KEY = '\x1b[13;28;13;1;16;1_';

export function decideTerminalKeyAction(snapshot: TerminalKeySnapshot): TerminalKeyDecision {
  if (snapshot.isComposing || snapshot.keyCode === IME_PROCESS_KEY_CODE) {
    return { kind: 'passthrough' };
  }

  if (snapshot.type !== 'keydown') {
    return { kind: 'passthrough' };
  }

  if (
    snapshot.key === 'Enter' &&
    snapshot.shiftKey &&
    !snapshot.ctrlKey &&
    !snapshot.altKey &&
    !snapshot.metaKey
  ) {
    return { kind: 'send-shift-enter' };
  }

  const lowerKey = snapshot.key.toLowerCase();

  if (snapshot.ctrlKey && !snapshot.altKey && !snapshot.metaKey && lowerKey === 'c') {
    if (snapshot.shiftKey || snapshot.hasSelection) {
      return { kind: 'copy-selection' };
    }
    return { kind: 'passthrough' };
  }

  if (snapshot.ctrlKey && !snapshot.altKey && !snapshot.metaKey && lowerKey === 'v') {
    return { kind: 'paste-clipboard' };
  }

  return { kind: 'passthrough' };
}
