import { err, ok, type Result } from '../domain/result';

export interface DecodeError {
  readonly path: string;
  readonly expected: string;
}

export type JsonRecord = Record<string, unknown>;

export function asRecord(input: unknown, path: string): Result<JsonRecord, DecodeError> {
  if (typeof input !== 'object' || input === null || Array.isArray(input)) {
    return err({ path, expected: 'object' });
  }
  return ok(input as JsonRecord);
}

export function readString(record: JsonRecord, key: string, path: string): Result<string, DecodeError> {
  const value = record[key];
  if (typeof value !== 'string') {
    return err({ path: `${path}.${key}`, expected: 'string' });
  }
  return ok(value);
}

export function readNullableString(
  record: JsonRecord,
  key: string,
  path: string,
): Result<string | null, DecodeError> {
  const value = record[key];
  if (value === null || value === undefined) {
    return ok(null);
  }
  if (typeof value !== 'string') {
    return err({ path: `${path}.${key}`, expected: 'string | null' });
  }
  return ok(value);
}

export function readNumber(record: JsonRecord, key: string, path: string): Result<number, DecodeError> {
  const value = record[key];
  if (typeof value !== 'number' || !Number.isFinite(value)) {
    return err({ path: `${path}.${key}`, expected: 'finite number' });
  }
  return ok(value);
}

export function readNullableNumber(
  record: JsonRecord,
  key: string,
  path: string,
): Result<number | null, DecodeError> {
  const value = record[key];
  if (value === null || value === undefined) {
    return ok(null);
  }
  if (typeof value !== 'number' || !Number.isFinite(value)) {
    return err({ path: `${path}.${key}`, expected: 'finite number | null' });
  }
  return ok(value);
}

export function readBoolean(record: JsonRecord, key: string, path: string): Result<boolean, DecodeError> {
  const value = record[key];
  if (typeof value !== 'boolean') {
    return err({ path: `${path}.${key}`, expected: 'boolean' });
  }
  return ok(value);
}

export function readOptionalBoolean(
  record: JsonRecord,
  key: string,
  path: string,
  fallback = false,
): Result<boolean, DecodeError> {
  const value = record[key];
  if (value === undefined) {
    return ok(fallback);
  }
  if (typeof value !== 'boolean') {
    return err({ path: `${path}.${key}`, expected: 'boolean | undefined' });
  }
  return ok(value);
}

export function readOptionalNumber(
  record: JsonRecord,
  key: string,
  path: string,
  fallback = 0,
): Result<number, DecodeError> {
  const value = record[key];
  if (value === undefined) {
    return ok(fallback);
  }
  if (typeof value !== 'number' || !Number.isFinite(value)) {
    return err({ path: `${path}.${key}`, expected: 'finite number | undefined' });
  }
  return ok(value);
}

export function readEnum<T extends string>(
  record: JsonRecord,
  key: string,
  allowed: readonly T[],
  path: string,
): Result<T, DecodeError> {
  const raw = readString(record, key, path);
  if (!raw.ok) {
    return raw;
  }
  if (!allowed.includes(raw.value as T)) {
    return err({ path: `${path}.${key}`, expected: allowed.join(' | ') });
  }
  return ok(raw.value as T);
}

export function readStringArray(
  record: JsonRecord,
  key: string,
  path: string,
): Result<readonly string[], DecodeError> {
  const raw = record[key];
  if (!Array.isArray(raw)) {
    return err({ path: `${path}.${key}`, expected: 'string[]' });
  }
  const result: string[] = [];
  for (let i = 0; i < raw.length; i += 1) {
    const item = raw[i];
    if (typeof item !== 'string') {
      return err({ path: `${path}.${key}[${i}]`, expected: 'string' });
    }
    result.push(item);
  }
  return ok(result);
}

export function readArray<T>(
  record: JsonRecord,
  key: string,
  path: string,
  decodeItem: (item: unknown, itemPath: string) => Result<T, DecodeError>,
): Result<readonly T[], DecodeError> {
  const raw = record[key];
  if (!Array.isArray(raw)) {
    return err({ path: `${path}.${key}`, expected: 'array' });
  }
  const out: T[] = [];
  for (let i = 0; i < raw.length; i += 1) {
    const decoded = decodeItem(raw[i], `${path}.${key}[${i}]`);
    if (!decoded.ok) {
      return decoded;
    }
    out.push(decoded.value);
  }
  return ok(out);
}

export function readBrand<T>(
  record: JsonRecord,
  key: string,
  path: string,
  parser: (raw: string, field?: string) => Result<T, { readonly kind: string; readonly field: string }>,
): Result<T, DecodeError> {
  const str = readString(record, key, path);
  if (!str.ok) {
    return str;
  }
  const parsed = parser(str.value, key);
  if (!parsed.ok) {
    return err({ path: `${path}.${key}`, expected: `valid ${key} (${parsed.error.kind})` });
  }
  return ok(parsed.value);
}

export function readNullableBrand<T>(
  record: JsonRecord,
  key: string,
  path: string,
  parser: (raw: string, field?: string) => Result<T, { readonly kind: string; readonly field: string }>,
): Result<T | null, DecodeError> {
  const str = readNullableString(record, key, path);
  if (!str.ok) {
    return str;
  }
  if (str.value === null) {
    return ok(null);
  }
  const parsed = parser(str.value, key);
  if (!parsed.ok) {
    return err({ path: `${path}.${key}`, expected: `valid ${key} | null (${parsed.error.kind})` });
  }
  return ok(parsed.value);
}
