import { SHIFT_ENTER_KEY } from './terminalInputPolicy';

const KEPT = 80;

/** What one key press was, without what it typed: a printable character is recorded as `·`. */
export interface RecordedKey {
  readonly type: string;
  readonly key: string;
  readonly keyCode: number;
  readonly shiftKey: boolean;
  readonly ctrlKey: boolean;
  readonly altKey: boolean;
  readonly isComposing: boolean;
  readonly decision: string;
}

/**
 * The last keys a terminal received and what it sent to its program for them, kept so that a
 * message that went out unasked can be traced to the key, the input method or the terminal
 * library that sent its Enter. The typed text itself is not kept.
 */
export class KeyRecord {
  private readonly lines: string[] = [];

  public key(key: RecordedKey): void {
    const modifiers = [key.shiftKey && 'shift', key.ctrlKey && 'ctrl', key.altKey && 'alt']
      .filter(Boolean)
      .join('+');
    this.add(
      `${key.type} ${shapeOfKey(key.key)} code=${key.keyCode}` +
        `${modifiers ? ` ${modifiers}` : ''}${key.isComposing ? ' composing' : ''} -> ${key.decision}`,
    );
  }

  public composition(type: string): void {
    this.add(type);
  }

  /** `data` is what the terminal sends to its program. */
  public sent(data: string): void {
    this.add(`sent ${describe(data)}`);
  }

  public text(): string {
    return this.lines.join('\n');
  }

  private add(what: string): void {
    const now = new Date();
    const at = `${now.toTimeString().slice(0, 8)}.${String(now.getMilliseconds()).padStart(3, '0')}`;
    this.lines.push(`${at} ${what}`);
    if (this.lines.length > KEPT) this.lines.shift();
  }
}

function shapeOfKey(key: string): string {
  return key.length === 1 ? '·' : key;
}

/** Control characters by name, every run of other characters as its length. */
function shapeOfData(data: string): string {
  const parts: string[] = [];
  let printable = 0;
  const flush = () => {
    if (printable > 0) parts.push(`${printable} chars`);
    printable = 0;
  };
  for (const char of data) {
    const code = char.codePointAt(0) ?? 0;
    if (code >= 0x20 && code !== 0x7f) {
      printable += 1;
      continue;
    }
    flush();
    parts.push(CONTROL_NAMES.get(code) ?? `0x${code.toString(16).padStart(2, '0')}`);
  }
  flush();
  return parts.join(' ');
}

function describe(data: string): string {
  return data === SHIFT_ENTER_KEY ? 'Shift+Enter key' : shapeOfData(data);
}

const CONTROL_NAMES: ReadonlyMap<number, string> = new Map([
  [0x0d, 'CR(Enter)'],
  [0x0a, 'LF(newline)'],
  [0x1b, 'ESC'],
  [0x09, 'TAB'],
  [0x7f, 'DEL(Backspace)'],
  [0x03, 'Ctrl+C'],
]);
