import { zhCN } from './zhCN';

export type UiLanguage = 'en' | 'zh-CN';

export const UI_LANGUAGES: readonly { readonly tag: UiLanguage; readonly name: string }[] = [
  { tag: 'zh-CN', name: '中文' },
  { tag: 'en', name: 'English' },
];

// VIOLATION: no global state - the language is chosen once before the first render and a change
// reloads the page, so nothing observes it changing; passing it through every component's props
// would add a parameter to all of them for a value that is constant while the page lives.
let activeLanguage: UiLanguage = 'en';

export function setUiLanguage(language: UiLanguage): void {
  activeLanguage = language;
}

export function uiLanguage(): UiLanguage {
  return activeLanguage;
}

/**
 * The interface text for `english` in the active language. `{name}` placeholders are filled from
 * `values`. The source text is English, so English needs no table.
 */
export function t(english: string, values: Readonly<Record<string, string | number>> = {}): string {
  const template = activeLanguage === 'zh-CN' ? (zhCN[english] ?? english) : english;
  return template.replace(/\{(\w+)\}/g, (placeholder, name: string) =>
    name in values ? String(values[name]) : placeholder,
  );
}
