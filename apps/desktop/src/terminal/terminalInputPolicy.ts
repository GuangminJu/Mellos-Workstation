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
  | { readonly kind: 'send-newline' }
  | { readonly kind: 'copy-selection' }
  | { readonly kind: 'paste-clipboard' };

const IME_PROCESS_KEY_CODE = 229;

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
    return { kind: 'send-newline' };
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
