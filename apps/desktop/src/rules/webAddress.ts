/** Everything an address may consist of (RFC 3986), so text in Chinese right after one ends it. */
const ADDRESS_IN_TEXT = /\bhttps?:\/\/[A-Za-z0-9\-._~:/?#[\]@!$&'()*+,;=%]+/gi;

const SENTENCE_END = /[.,;:!?'*]$/;

const OPENING_BRACKET: Readonly<Record<string, string>> = { ')': '(', ']': '[' };

export interface FoundAddress {
  readonly start: number;
  readonly address: string;
}

/** The web addresses written in `text`, without the punctuation of the sentence around them. */
export function findWebAddresses(text: string): FoundAddress[] {
  return [...text.matchAll(ADDRESS_IN_TEXT)]
    .map((match) => ({ start: match.index, address: withoutSentence(match[0]) }))
    .filter(({ address }) => URL.canParse(address));
}

function withoutSentence(address: string): string {
  const last = address.slice(-1);
  const opening = OPENING_BRACKET[last];
  const closesTheSentence = opening !== undefined && count(address, last) > count(address, opening);
  return closesTheSentence || SENTENCE_END.test(address)
    ? withoutSentence(address.slice(0, -1))
    : address;
}

function count(text: string, character: string): number {
  return text.split(character).length - 1;
}
