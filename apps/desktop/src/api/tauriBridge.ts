import { DaemonKey } from '../domain/identifiers';
import { err, ok, type Result } from '../domain/result';
import { t } from '../i18n/translate';
import { asRecord, readNullableString, readString } from './decodePrimitives';

export interface DaemonConnectionConfig {
  readonly baseUrl: string;
  readonly wsBaseUrl: string;
  /** Null only in browser mode, where the daemon key file is out of reach. */
  readonly daemonKey: DaemonKey | null;
}

export interface FocusTargetSignal {
  readonly workspace: string | null;
  readonly node: string | null;
  readonly clickedPath: string | null;
}

function detectTauriRuntime(): boolean {
  return typeof window !== 'undefined' && '__TAURI_INTERNALS__' in window;
}

function describeError(error: unknown): string {
  return error instanceof Error ? error.message : String(error);
}

/** The daemon's port when neither `MELLOS_PORT` nor a discovery file says otherwise. */
export const DEFAULT_DAEMON_PORT = 47890;

function readBrowserConfig(): DaemonConnectionConfig {
  const params =
    typeof window !== 'undefined' ? new URLSearchParams(window.location.search) : null;
  const portParam = params?.get('daemon_port');
  const validPort =
    portParam && /^\d+$/.test(portParam) && Number(portParam) >= 1 && Number(portParam) <= 65535
      ? Number(portParam)
      : DEFAULT_DAEMON_PORT;

  return {
    baseUrl: `http://127.0.0.1:${validPort}`,
    wsBaseUrl: `ws://127.0.0.1:${validPort}`,
    daemonKey: null,
  };
}

function decodeTauriConnection(raw: unknown): Result<DaemonConnectionConfig, string> {
  const path = 'tauri.read_daemon_connection';
  const rec = asRecord(raw, path);
  const malformed = (at: string) =>
    err<string>(t('Desktop shell sent malformed connection info at {path}', { path: at }));
  if (!rec.ok) return malformed(rec.error.path);
  const baseUrl = readString(rec.value, 'baseUrl', path);
  if (!baseUrl.ok) return malformed(baseUrl.error.path);
  const wsBaseUrl = readString(rec.value, 'wsBaseUrl', path);
  if (!wsBaseUrl.ok) return malformed(wsBaseUrl.error.path);
  const keyStatus = readString(rec.value, 'keyStatus', path);
  if (!keyStatus.ok) return malformed(keyStatus.error.path);
  if (keyStatus.value !== 'loaded') {
    return err(t('mellosd daemon key could not be loaded ({status})', { status: keyStatus.value }));
  }
  const rawKey = readNullableString(rec.value, 'daemonKey', path);
  if (!rawKey.ok || rawKey.value === null) {
    return err(t('Desktop shell reported the daemon key as loaded but sent no key'));
  }
  const daemonKey = DaemonKey.parse(rawKey.value);
  if (!daemonKey.ok) {
    return err(t('mellosd daemon key is invalid ({kind})', { kind: daemonKey.error.kind }));
  }
  return ok({
    baseUrl: baseUrl.value,
    wsBaseUrl: wsBaseUrl.value,
    daemonKey: daemonKey.value,
  });
}

export async function resolveDaemonConnection(): Promise<Result<DaemonConnectionConfig, string>> {
  if (!detectTauriRuntime()) {
    return ok(readBrowserConfig());
  }

  const { invoke } = await import('@tauri-apps/api/core');
  let raw: unknown;
  try {
    raw = await invoke<unknown>('read_daemon_connection');
  } catch (error) {
    return err(
      t('Desktop shell failed to read daemon connection: {error}', { error: describeError(error) }),
    );
  }
  return decodeTauriConnection(raw);
}

export async function openQuickPopupWindow(
  workspaceId: string,
  nodeId: string,
  clickedPath?: string | null,
): Promise<void> {
  if (detectTauriRuntime()) {
    const { invoke } = await import('@tauri-apps/api/core');
    await invoke('open_popup_window', {
      workspace: workspaceId,
      node: nodeId,
      clickedPath: clickedPath ?? null,
    });
    return;
  }

  const query = new URLSearchParams({
    mode: 'popup',
    workspace: workspaceId,
    node: nodeId,
  });
  if (clickedPath) {
    query.set('clicked_path', clickedPath);
  }
  const currentParams = new URLSearchParams(window.location.search);
  if (currentParams.get('preview') === '1') {
    query.set('preview', '1');
  }
  window.open(
    `${window.location.pathname}?${query.toString()}`,
    `mellos-popup-${workspaceId}-${nodeId}`,
    'width=880,height=600,menubar=no,toolbar=no,location=no,status=no',
  );
}

export async function setPopupAlwaysOnTop(enabled: boolean): Promise<void> {
  if (!detectTauriRuntime()) {
    return;
  }
  const { invoke } = await import('@tauri-apps/api/core');
  await invoke('set_window_always_on_top', { enabled });
}

export async function focusMainStudioWindow(
  workspaceId?: string | null,
  nodeId?: string | null,
  clickedPath?: string | null,
): Promise<void> {
  if (detectTauriRuntime()) {
    const { invoke } = await import('@tauri-apps/api/core');
    await invoke('focus_main_window', {
      workspace: workspaceId ?? null,
      node: nodeId ?? null,
      clickedPath: clickedPath ?? null,
    });
    return;
  }

  const query = new URLSearchParams();
  if (workspaceId) query.set('workspace', workspaceId);
  if (nodeId) query.set('node', nodeId);
  const currentParams = new URLSearchParams(window.location.search);
  if (currentParams.get('preview') === '1') {
    query.set('preview', '1');
  }
  window.location.href = `${window.location.pathname}?${query.toString()}`;
}

function decodeFocusTarget(payload: unknown): FocusTargetSignal | null {
  const rec = asRecord(payload, 'tauri.focus');
  if (!rec.ok) return null;
  const workspace = readNullableString(rec.value, 'workspace', 'tauri.focus');
  const node = readNullableString(rec.value, 'node', 'tauri.focus');
  const clickedPath = readNullableString(rec.value, 'clickedPath', 'tauri.focus');
  return {
    workspace: workspace.ok ? workspace.value : null,
    node: node.ok ? node.value : null,
    clickedPath: clickedPath.ok ? clickedPath.value : null,
  };
}

export async function subscribeFocusTargetBridge(
  onTarget: (target: FocusTargetSignal) => void,
): Promise<() => void> {
  if (!detectTauriRuntime()) {
    return () => {};
  }
  const { listen } = await import('@tauri-apps/api/event');
  const unlisten = await listen<unknown>('mellos://focus-target', (event) => {
    const target = decodeFocusTarget(event.payload);
    if (target) onTarget(target);
  });
  return unlisten;
}

/** The workspace and node the app was started for, handed over once. */
export async function takeInitialFocusTarget(): Promise<FocusTargetSignal | null> {
  if (!detectTauriRuntime()) {
    return null;
  }
  const { invoke } = await import('@tauri-apps/api/core');
  const payload = await invoke<unknown>('take_initial_focus_target');
  return payload === null ? null : decodeFocusTarget(payload);
}

export type DesktopWindow = import('@tauri-apps/api/window').Window;

/** The desktop window this page is shown in, or `null` in a browser. */
export async function desktopWindow(): Promise<DesktopWindow | null> {
  if (!detectTauriRuntime()) return null;
  const { getCurrentWindow } = await import('@tauri-apps/api/window');
  return getCurrentWindow();
}
