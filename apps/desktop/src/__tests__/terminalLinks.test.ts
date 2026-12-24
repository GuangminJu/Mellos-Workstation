import type { IBufferLine, ILink, ILinkProvider, Terminal } from '@xterm/xterm';
import { describe, expect, it, vi } from 'vitest';
import { openLinksOnClick } from '../terminal/terminalLinks';

interface RowSpec {
  readonly text: string;
  readonly isWrapped?: boolean;
}

interface CellSpec {
  readonly chars: string;
  readonly width: number;
}

/** Builds xterm-like cells where CJK characters occupy width 2 followed by a width-0 spacer cell. */
function buildCells(text: string): CellSpec[] {
  const cells: CellSpec[] = [];
  for (const ch of text) {
    const code = ch.codePointAt(0) ?? 0;
    const isWide = code >= 0x2e80;
    if (isWide) {
      cells.push({ chars: ch, width: 2 });
      cells.push({ chars: '', width: 0 });
    } else {
      cells.push({ chars: ch, width: 1 });
    }
  }
  return cells;
}

function makeFakeTerminal(rows: readonly RowSpec[]) {
  const lines: IBufferLine[] = rows.map((row) => {
    const cells = buildCells(row.text);
    return {
      isWrapped: row.isWrapped ?? false,
      length: cells.length,
      getCell(x: number) {
        const cell = cells[x];
        if (!cell) return undefined;
        return {
          getWidth: () => cell.width,
          getChars: () => cell.chars,
        };
      },
    } as unknown as IBufferLine;
  });

  let provider: ILinkProvider | null = null;
  let selection = false;
  const attributes = new Map<string, string>();
  const element = {
    get title() {
      return attributes.get('title') ?? '';
    },
    set title(value: string) {
      attributes.set('title', value);
    },
    removeAttribute(name: string) {
      attributes.delete(name);
    },
  };

  const term = {
    buffer: {
      active: {
        getLine: (index: number) => lines[index],
      },
    },
    options: {} as Terminal['options'],
    element: element as unknown as HTMLElement,
    hasSelection: () => selection,
    registerLinkProvider: vi.fn((registered: ILinkProvider) => {
      provider = registered;
      return { dispose: vi.fn() };
    }),
  } as unknown as Terminal;

  const provide = (row: number): ILink[] | undefined => {
    let result: ILink[] | undefined;
    provider?.provideLinks(row, (links) => {
      result = links;
    });
    return result;
  };

  return {
    term,
    element,
    provide,
    setSelection: (next: boolean) => {
      selection = next;
    },
  };
}

describe('openLinksOnClick', () => {
  it('computes exact 1-based columns after wide CJK characters and stops before Chinese text', () => {
    // '打开 ' = '打'(cols 1-2) + '开'(cols 3-4) + ' '(col 5), so URL starts at col 6.
    const fake = makeFakeTerminal([{ text: '打开 http://127.0.0.1:5173/（查看）' }]);
    const opened: string[] = [];
    openLinksOnClick(fake.term, (address) => opened.push(address));

    const links = fake.provide(1);
    expect(links).toHaveLength(1);
    const link = links![0]!;
    expect(link.text).toBe('http://127.0.0.1:5173/');
    expect(link.range).toEqual({
      start: { x: 6, y: 1 },
      end: { x: 27, y: 1 },
    });

    link.activate({ button: 0 } as MouseEvent, link.text);
    expect(opened).toEqual(['http://127.0.0.1:5173/']);
  });

  it('reconstructs URLs wrapped across multiple terminal rows on every row they touch', () => {
    const fake = makeFakeTerminal([
      { text: 'URL: https://example.com/path/' },
      { text: 'part-two?q=1.', isWrapped: true },
    ]);
    openLinksOnClick(fake.term, () => {});

    const fromFirstRow = fake.provide(1);
    const fromSecondRow = fake.provide(2);
    expect(fromFirstRow).toHaveLength(1);
    expect(fromSecondRow).toHaveLength(1);
    expect(fromFirstRow![0]!.text).toBe('https://example.com/path/part-two?q=1');
    expect(fromFirstRow![0]!.range).toEqual({
      start: { x: 6, y: 1 },
      end: { x: 12, y: 2 },
    });
    expect(fromSecondRow![0]!.range).toEqual(fromFirstRow![0]!.range);
  });

  it('ignores non-left clicks or clicks with an active text selection and updates hover title', () => {
    const fake = makeFakeTerminal([{ text: 'https://example.com' }]);
    const opened: string[] = [];
    openLinksOnClick(fake.term, (address) => opened.push(address));

    const link = fake.provide(1)![0]!;
    link.hover?.({} as MouseEvent, link.text);
    expect(fake.element.title).toBe('https://example.com');
    link.leave?.({} as MouseEvent, link.text);
    expect(fake.element.title).toBe('');

    fake.setSelection(true);
    link.activate({ button: 0 } as MouseEvent, link.text);
    fake.setSelection(false);
    link.activate({ button: 2 } as MouseEvent, link.text);
    expect(opened).toEqual([]);

    link.activate({ button: 0 } as MouseEvent, link.text);
    expect(opened).toEqual(['https://example.com']);
  });
});
