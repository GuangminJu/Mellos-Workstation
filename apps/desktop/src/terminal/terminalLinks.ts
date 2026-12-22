import type { IBuffer, IBufferCellPosition, ILink, ILinkProvider, Terminal } from '@xterm/xterm';
import { findWebAddresses } from '../rules/webAddress';

/**
 * Makes the web addresses in `term` open with a click. A program can mark an address (OSC 8),
 * which then is known whole even where the program broke it over several lines, as agy and
 * Claude do; one that is only printed is found in the text.
 */
export function openLinksOnClick(term: Terminal, open: (address: string) => void): void {
  const link = {
    activate(event: MouseEvent, address: string) {
      // Letting go of the button after marking a part of the address is not a click on it.
      if (event.button === 0 && !term.hasSelection()) open(address);
    },
    // The text of a marked address need not be the address.
    hover(_event: MouseEvent, address: string) {
      if (term.element) term.element.title = address;
    },
    leave() {
      term.element?.removeAttribute('title');
    },
  };
  term.options.linkHandler = link;
  term.registerLinkProvider(printedAddresses(term, link));
}

function printedAddresses(
  term: Terminal,
  link: Pick<ILink, 'activate' | 'hover' | 'leave'>,
): ILinkProvider {
  return {
    provideLinks(row, callback) {
      const { text, cells } = wrappedLine(term.buffer.active, row);
      const links = findWebAddresses(text).flatMap(({ start, address }) => {
        const first = cells[start];
        const last = cells[start + address.length - 1];
        return first && last && first.y <= row && row <= last.y
          ? [{ ...link, text: address, range: { start: first, end: last } }]
          : [];
      });
      callback(links.length > 0 ? links : undefined);
    },
  };
}

interface WrappedLine {
  readonly text: string;
  /** Where each UTF-16 unit of `text` stands. */
  readonly cells: readonly IBufferCellPosition[];
}

/** The line that `row` (from 1) belongs to, over all rows the terminal wrapped it to. */
function wrappedLine(buffer: IBuffer, row: number): WrappedLine {
  let y = row;
  while (y > 1 && buffer.getLine(y - 1)?.isWrapped) y -= 1;

  let text = '';
  const cells: IBufferCellPosition[] = [];
  do {
    const line = buffer.getLine(y - 1);
    for (let x = 1; line && x <= line.length; x += 1) {
      const cell = line.getCell(x - 1);
      // The second half of a wide character holds nothing of its own.
      if (!cell || cell.getWidth() === 0) continue;
      const characters = cell.getChars() || ' ';
      text += characters;
      for (let unit = 0; unit < characters.length; unit += 1) cells.push({ x, y });
    }
    y += 1;
  } while (buffer.getLine(y - 1)?.isWrapped);
  return { text, cells };
}
