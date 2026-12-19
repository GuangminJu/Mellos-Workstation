import { asRecord, readNullableString } from '../api/decodePrimitives';
import { createHttpTransport, formatApiError } from '../api/httpTransport';
import { resolveDaemonConnection } from '../api/tauriBridge';
import { err, ok, type Result } from '../domain/result';
import { UI_LANGUAGES, type UiLanguage } from './translate';

const LANGUAGE_PATH = '/api/v1/settings/language';

function systemLanguage(): UiLanguage {
  return navigator.language.toLowerCase().startsWith('zh') ? 'zh-CN' : 'en';
}

function decodeLanguage(raw: unknown): Result<UiLanguage | null, { path: string; expected: string }> {
  const rec = asRecord(raw, 'language_setting');
  if (!rec.ok) return rec;
  const tag = readNullableString(rec.value, 'language', 'language_setting');
  if (!tag.ok) return tag;
  if (tag.value === null) return ok(null);
  const known = UI_LANGUAGES.find((entry) => entry.tag === tag.value);
  return known ? ok(known.tag) : err({ path: 'language_setting.language', expected: 'en | zh-CN' });
}

/** Tells the daemon the BOSS's language; agents read it from the daemon when they start. */
export async function saveLanguage(language: UiLanguage): Promise<Result<UiLanguage, string>> {
  const connection = await resolveDaemonConnection();
  if (!connection.ok) return err(connection.error);
  const saved = await createHttpTransport(connection.value).requestJson(
    'PUT',
    LANGUAGE_PATH,
    { language },
    decodeLanguage,
  );
  if (!saved.ok) return err(formatApiError(saved.error));
  return ok(language);
}

/**
 * The language to show the interface in. Until the BOSS has chosen one, it is the system's
 * language, and that choice is recorded so agents are told the same one.
 */
export async function loadLanguage(): Promise<UiLanguage> {
  const connection = await resolveDaemonConnection();
  if (!connection.ok) return systemLanguage();
  const stored = await createHttpTransport(connection.value).requestJson(
    'GET',
    LANGUAGE_PATH,
    undefined,
    decodeLanguage,
  );
  if (!stored.ok) return systemLanguage();
  if (stored.value !== null) return stored.value;
  await saveLanguage(systemLanguage());
  return systemLanguage();
}
