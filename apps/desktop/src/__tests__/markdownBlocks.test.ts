import { describe, expect, it } from 'vitest';
import { parseInlineMarkdown, parseMarkdownBlocks } from '../rules/markdownBlocks';

describe('parseMarkdownBlocks', () => {
  it('protects fenced code blocks verbatim even when they contain markdown syntax', () => {
    const md = [
      '# 概览',
      '',
      '调用 `POST /api/v1/translate` 后检查：',
      '',
      '```ts',
      '# not a heading',
      '- not a list',
      'const x = "**not bold**";',
      '```',
      '',
      '- 第一项',
      '- 第二项',
    ].join('\n');

    const blocks = parseMarkdownBlocks(md);
    expect(blocks.map((b) => b.kind)).toEqual(['heading', 'paragraph', 'code', 'list']);
    expect(blocks[2]).toEqual({
      kind: 'code',
      language: 'ts',
      content: '# not a heading\n- not a list\nconst x = "**not bold**";',
    });
  });

  it('allows only http/https links and leaves unsafe schemes as plain text', () => {
    const safe = parseInlineMarkdown('See [docs](https://example.com/a) and `npm test`.');
    expect(safe).toEqual([
      { kind: 'text', text: 'See ' },
      { kind: 'link', label: 'docs', href: 'https://example.com/a' },
      { kind: 'text', text: ' and ' },
      { kind: 'code', text: 'npm test' },
      { kind: 'text', text: '.' },
    ]);

    const unsafe = parseInlineMarkdown('[click](javascript:alert(1))');
    expect(unsafe).toEqual([{ kind: 'text', text: '[click](javascript:alert(1))' }]);
  });
});
