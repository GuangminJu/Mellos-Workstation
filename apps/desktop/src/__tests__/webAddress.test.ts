import { describe, expect, it } from 'vitest';
import { findWebAddresses } from '../rules/webAddress';

const addresses = (text: string) => findWebAddresses(text).map((found) => found.address);

describe('web addresses in text', () => {
  it('end where Chinese text goes on', () => {
    expect(findWebAddresses('打开 http://127.0.0.1:5173/（切到浏览器）。')).toEqual([
      { start: 3, address: 'http://127.0.0.1:5173/' },
    ]);
  });

  it('do not take the punctuation of the sentence', () => {
    expect(addresses('See (https://example.com/a), or https://example.com/b?x=1.')).toEqual([
      'https://example.com/a',
      'https://example.com/b?x=1',
    ]);
  });

  it('keep the brackets that belong to them', () => {
    expect(addresses('https://en.wikipedia.org/wiki/Rust_(language) http://[::1]:80')).toEqual([
      'https://en.wikipedia.org/wiki/Rust_(language)',
      'http://[::1]:80',
    ]);
  });

  it('need a host', () => {
    expect(addresses("'PORT|listen|http://' https://... file:///C:/a")).toEqual([]);
  });
});
