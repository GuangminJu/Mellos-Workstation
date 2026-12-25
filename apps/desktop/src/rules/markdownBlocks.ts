import { findWebAddresses } from './webAddress';

export type InlineSegment =
  | { readonly kind: 'text'; readonly text: string }
  | { readonly kind: 'code'; readonly text: string }
  | { readonly kind: 'strong'; readonly text: string }
  | { readonly kind: 'link'; readonly label: string; readonly href: string };

export type MarkdownBlock =
  | { readonly kind: 'heading'; readonly level: 1 | 2 | 3 | 4; readonly inlines: readonly InlineSegment[] }
  | { readonly kind: 'code'; readonly language: string; readonly content: string }
  | { readonly kind: 'list'; readonly ordered: boolean; readonly items: readonly (readonly InlineSegment[])[] }
  | { readonly kind: 'quote'; readonly inlines: readonly InlineSegment[] }
  | { readonly kind: 'paragraph'; readonly inlines: readonly InlineSegment[] };

const HEADING_RE = /^(#{1,4})\s+(.*)$/;
const FENCE_RE = /^```([A-Za-z0-9_+-]*)\s*$/;
const UL_ITEM_RE = /^\s*[-*+]\s+(.*)$/;
const OL_ITEM_RE = /^\s*\d+[.)]\s+(.*)$/;
const QUOTE_RE = /^>\s?(.*)$/;

function isSafeHttpUrl(raw: string): boolean {
  if (!URL.canParse(raw)) return false;
  const parsed = new URL(raw);
  return parsed.protocol === 'http:' || parsed.protocol === 'https:';
}

function splitPlainWithUrls(text: string): InlineSegment[] {
  const found = findWebAddresses(text);
  if (found.length === 0) {
    return text.length > 0 ? [{ kind: 'text', text }] : [];
  }
  const out: InlineSegment[] = [];
  let cursor = 0;
  for (const item of found) {
    if (item.start > cursor) {
      out.push({ kind: 'text', text: text.slice(cursor, item.start) });
    }
    out.push({ kind: 'link', label: item.address, href: item.address });
    cursor = item.start + item.address.length;
  }
  if (cursor < text.length) {
    out.push({ kind: 'text', text: text.slice(cursor) });
  }
  return out;
}

const INLINE_TOKEN_RE = /`([^`\n]+)`|\*\*([^*\n]+)\*\*|\[([^\]\n]+)\]\(([^)\s]+)\)/g;

function pushSegment(segments: InlineSegment[], next: InlineSegment): void {
  const previous = segments[segments.length - 1];
  if (previous && previous.kind === 'text' && next.kind === 'text') {
    segments[segments.length - 1] = { kind: 'text', text: previous.text + next.text };
    return;
  }
  segments.push(next);
}

export function parseInlineMarkdown(text: string): readonly InlineSegment[] {
  const segments: InlineSegment[] = [];
  let cursor = 0;

  for (const match of text.matchAll(INLINE_TOKEN_RE)) {
    const start = match.index;
    if (start > cursor) {
      for (const seg of splitPlainWithUrls(text.slice(cursor, start))) {
        pushSegment(segments, seg);
      }
    }
    const code = match[1];
    const bold = match[2];
    const linkLabel = match[3];
    const linkHref = match[4];

    if (code !== undefined) {
      pushSegment(segments, { kind: 'code', text: code });
    } else if (bold !== undefined) {
      pushSegment(segments, { kind: 'strong', text: bold });
    } else if (linkLabel !== undefined && linkHref !== undefined) {
      if (isSafeHttpUrl(linkHref)) {
        pushSegment(segments, { kind: 'link', label: linkLabel, href: linkHref });
      } else {
        pushSegment(segments, { kind: 'text', text: match[0] });
      }
    }
    cursor = start + match[0].length;
  }

  if (cursor < text.length) {
    for (const seg of splitPlainWithUrls(text.slice(cursor))) {
      pushSegment(segments, seg);
    }
  }
  return segments;
}

/**
 * Splits markdown into renderable blocks while preserving fenced code blocks verbatim.
 * Never produces raw HTML; safe for arbitrary agent or translated output.
 */
export function parseMarkdownBlocks(source: string): readonly MarkdownBlock[] {
  const lines = source.replace(/\r\n/g, '\n').split('\n');
  const blocks: MarkdownBlock[] = [];
  let i = 0;

  while (i < lines.length) {
    const line = lines[i] ?? '';
    if (line.trim().length === 0) {
      i += 1;
      continue;
    }

    const fence = FENCE_RE.exec(line.trim());
    if (fence) {
      const language = fence[1] ?? '';
      i += 1;
      const codeLines: string[] = [];
      while (i < lines.length && !(lines[i] ?? '').trim().startsWith('```')) {
        codeLines.push(lines[i] ?? '');
        i += 1;
      }
      if (i < lines.length) i += 1;
      blocks.push({ kind: 'code', language, content: codeLines.join('\n') });
      continue;
    }

    const heading = HEADING_RE.exec(line);
    if (heading) {
      const hashes = heading[1] ?? '#';
      const level = Math.min(4, Math.max(1, hashes.length)) as 1 | 2 | 3 | 4;
      blocks.push({ kind: 'heading', level, inlines: parseInlineMarkdown((heading[2] ?? '').trim()) });
      i += 1;
      continue;
    }

    if (QUOTE_RE.test(line)) {
      const quoteLines: string[] = [];
      while (i < lines.length) {
        const match = QUOTE_RE.exec(lines[i] ?? '');
        if (!match) break;
        quoteLines.push(match[1] ?? '');
        i += 1;
      }
      blocks.push({ kind: 'quote', inlines: parseInlineMarkdown(quoteLines.join('\n').trim()) });
      continue;
    }

    if (UL_ITEM_RE.test(line) || OL_ITEM_RE.test(line)) {
      const ordered = OL_ITEM_RE.test(line);
      const itemRe = ordered ? OL_ITEM_RE : UL_ITEM_RE;
      const items: (readonly InlineSegment[])[] = [];
      while (i < lines.length) {
        const match = itemRe.exec(lines[i] ?? '');
        if (!match) break;
        items.push(parseInlineMarkdown((match[1] ?? '').trim()));
        i += 1;
      }
      blocks.push({ kind: 'list', ordered, items });
      continue;
    }

    const paragraphLines: string[] = [line];
    i += 1;
    while (i < lines.length) {
      const next = lines[i] ?? '';
      if (
        next.trim().length === 0 ||
        FENCE_RE.test(next.trim()) ||
        HEADING_RE.test(next) ||
        QUOTE_RE.test(next) ||
        UL_ITEM_RE.test(next) ||
        OL_ITEM_RE.test(next)
      ) {
        break;
      }
      paragraphLines.push(next);
      i += 1;
    }
    blocks.push({ kind: 'paragraph', inlines: parseInlineMarkdown(paragraphLines.join('\n')) });
  }

  return blocks;
}
