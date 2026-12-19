import type { IsoTimestamp } from '../domain/identifiers';

/** The time of day for a moment on `now`'s calendar day, and the date with it for any other day. */
export function formatMoment(moment: IsoTimestamp, now: Date, locale: string): string {
  const date = new Date(moment);
  const sameDay = date.toDateString() === now.toDateString();
  return new Intl.DateTimeFormat(locale, {
    ...(sameDay ? {} : { month: 'short', day: 'numeric' }),
    hour: '2-digit',
    minute: '2-digit',
    hourCycle: 'h23',
  }).format(date);
}
