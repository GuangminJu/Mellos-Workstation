import type { DaemonKey } from '../domain/identifiers';
import { err, ok, type Result } from '../domain/result';
import { t } from '../i18n/translate';
import { asRecord, type DecodeError } from './decodePrimitives';

export type ApiError =
  | { readonly kind: 'network'; readonly message: string }
  | {
      readonly kind: 'http';
      readonly status: number;
      readonly code: string;
      readonly message: string;
    }
  | { readonly kind: 'decode'; readonly detail: DecodeError };

export interface HttpTransport {
  readonly baseUrl: string;
  readonly wsBaseUrl: string;
  requestJson<T>(
    method: 'GET' | 'POST' | 'PUT' | 'PATCH',
    path: string,
    body: unknown,
    decode: (raw: unknown) => Result<T, DecodeError>,
    includeAuth?: boolean,
    signal?: AbortSignal,
  ): Promise<Result<T, ApiError>>;
}

export function formatApiError(error: ApiError): string {
  switch (error.kind) {
    case 'network':
      return t('Daemon offline ({message})', { message: error.message });
    case 'http':
      return `${error.code}: ${error.message}`;
    case 'decode':
      return t('Wire decode mismatch at {path} (expected {expected})', {
        path: error.detail.path,
        expected: error.detail.expected,
      });
  }
}

export function createHttpTransport(options: {
  readonly baseUrl: string;
  readonly wsBaseUrl: string;
  readonly daemonKey: DaemonKey | null;
  readonly fetchImpl?: typeof fetch;
}): HttpTransport {
  const fetchFn = options.fetchImpl ?? fetch;

  return {
    baseUrl: options.baseUrl,
    wsBaseUrl: options.wsBaseUrl,

    async requestJson<T>(
      method: 'GET' | 'POST' | 'PUT' | 'PATCH',
      path: string,
      body: unknown,
      decode: (raw: unknown) => Result<T, DecodeError>,
      includeAuth = true,
      signal?: AbortSignal,
    ): Promise<Result<T, ApiError>> {
      const headers: Record<string, string> = {
        Accept: 'application/json',
      };
      if (body !== undefined) {
        headers['Content-Type'] = 'application/json';
      }
      if (includeAuth && options.daemonKey) {
        headers['X-Mellos-Key'] = options.daemonKey.toHeaderValue();
      }

      let response: Response;
      try {
        response = await fetchFn(`${options.baseUrl}${path}`, {
          method,
          headers,
          body: body !== undefined ? JSON.stringify(body) : null,
          ...(signal ? { signal } : {}),
        });
      } catch (networkErr) {
        return err({
          kind: 'network',
          message: networkErr instanceof Error ? networkErr.message : t('Unable to reach mellosd'),
        });
      }

      let rawJson: unknown = null;
      try {
        rawJson = await response.json();
      } catch {
        rawJson = null;
      }

      if (!response.ok) {
        const rec = asRecord(rawJson, 'error');
        const errorObj = rec.ok ? asRecord(rec.value['error'], 'error.error') : null;
        const code =
          errorObj && errorObj.ok && typeof errorObj.value['code'] === 'string'
            ? errorObj.value['code']
            : `HTTP_${response.status}`;
        const message =
          errorObj && errorObj.ok && typeof errorObj.value['message'] === 'string'
            ? errorObj.value['message']
            : response.statusText || t('Daemon request failed');
        return err({ kind: 'http', status: response.status, code, message });
      }

      const decoded = decode(rawJson);
      if (!decoded.ok) {
        return err({ kind: 'decode', detail: decoded.error });
      }
      return ok(decoded.value);
    },
  };
}
