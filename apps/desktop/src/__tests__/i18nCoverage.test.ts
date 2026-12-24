/// <reference types="vite/client" />
import { describe, expect, it } from 'vitest';
import { zhCN } from '../i18n/zhCN';

const sourceFiles = import.meta.glob<string>(
  [
    '../**/*.ts',
    '../**/*.tsx',
    '!../__tests__/**',
    '!../i18n/zhCN.ts',
    '!../i18n/translate.ts',
  ],
  { query: '?raw', import: 'default', eager: true },
);

const CALL_PATTERN = /\bt\(\s*(?:'((?:\\'|[^'])*)'|"((?:\\"|[^"])*)"|([^,)\s][^,)]*))/g;
const PLACEHOLDER_PATTERN = /\{(\w+)\}/g;

function unescapeLiteral(raw: string): string {
  return raw.replace(/\\'/g, "'").replace(/\\"/g, '"').replace(/\\\\/g, '\\');
}

function extractPlaceholders(template: string): string[] {
  return [...new Set([...template.matchAll(PLACEHOLDER_PATTERN)].map((match) => match[1] ?? ''))].sort();
}

function collectUsedTranslations(): {
  readonly keys: Set<string>;
  readonly dynamicCalls: Array<{ readonly file: string; readonly expression: string }>;
} {
  const keys = new Set<string>();
  const dynamicCalls: Array<{ readonly file: string; readonly expression: string }> = [];

  for (const [file, content] of Object.entries(sourceFiles)) {
    for (const match of content.matchAll(CALL_PATTERN)) {
      const singleQuoted = match[1];
      const doubleQuoted = match[2];
      const dynamicExpr = match[3];
      if (singleQuoted !== undefined) {
        keys.add(unescapeLiteral(singleQuoted));
      } else if (doubleQuoted !== undefined) {
        keys.add(unescapeLiteral(doubleQuoted));
      } else if (dynamicExpr !== undefined) {
        dynamicCalls.push({ file, expression: dynamicExpr.trim() });
      }
    }
  }

  return { keys, dynamicCalls };
}

describe('i18n coverage guard', () => {
  const { keys: usedKeys, dynamicCalls } = collectUsedTranslations();
  const zhKeys = Object.keys(zhCN);

  it('uses only string literals in t() so every UI string is statically verifiable', () => {
    expect(Object.keys(sourceFiles).length).toBeGreaterThan(20);
    expect(dynamicCalls).toEqual([]);
  });

  it('has a non-empty Chinese translation for every t() key in the frontend', () => {
    const missing = [...usedKeys].filter((key) => {
      const translated = zhCN[key];
      return translated === undefined || translated.trim().length === 0;
    });
    expect(missing).toEqual([]);
  });

  it('keeps no dead entries in zhCN.ts', () => {
    const unused = zhKeys.filter((key) => !usedKeys.has(key));
    expect(unused).toEqual([]);
  });

  it('preserves every {placeholder} across English keys and Chinese entries', () => {
    const mismatches = zhKeys
      .map((key) => {
        const expected = extractPlaceholders(key);
        const actual = extractPlaceholders(zhCN[key] ?? '');
        return JSON.stringify(expected) === JSON.stringify(actual)
          ? null
          : { key, expected, actual };
      })
      .filter((entry) => entry !== null);
    expect(mismatches).toEqual([]);
  });
});
