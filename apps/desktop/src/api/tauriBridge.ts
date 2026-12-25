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

export function detectTauriRuntime(): boolean {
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

/** Opens `address` in the user's browser. */
export async function openWebPage(address: string): Promise<Result<null, string>> {
  if (!detectTauriRuntime()) {
    window.open(address, '_blank', 'noopener');
    return ok(null);
  }
  const { invoke } = await import('@tauri-apps/api/core');
  return invoke('open_web_page', { address }).then(
    () => ok(null),
    (reason: unknown) => err(describeError(reason)),
  );
}

export async function focusMainStudioWindow(
  workspaceId: string,
  nodeId?: string | null,
  clickedPath?: string | null,
): Promise<void> {
  if (detectTauriRuntime()) {
    const { invoke } = await import('@tauri-apps/api/core');
    await invoke('open_project_window', {
      workspace: workspaceId,
      node: nodeId ?? null,
      clickedPath: clickedPath ?? null,
    });
    return;
  }

  const query = new URLSearchParams({ workspace: workspaceId });
  if (nodeId) query.set('node', nodeId);
  const currentParams = new URLSearchParams(window.location.search);
  if (currentParams.get('preview') === '1') {
    query.set('preview', '1');
  }
  window.location.href = `${window.location.pathname}?${query.toString()}`;
}

/** Asks the shell to reopen previously-open project windows from the daemon's workspace list. */
export async function openProjectWindows(
  workspaceIds: readonly string[],
  activeWorkspaceIds: readonly string[] = [],
): Promise<Result<null, string>> {
  if (!detectTauriRuntime()) {
    return ok(null);
  }
  const { invoke } = await import('@tauri-apps/api/core');
  return invoke('open_project_windows', {
    workspaces: workspaceIds,
    activeWorkspaces: activeWorkspaceIds,
  }).then(
    () => ok(null),
    (reason: unknown) => err(String(reason)),
  );
}

/** Shows the hidden launcher window on connection errors without altering saved open windows. */
export async function revealLauncher(): Promise<void> {
  if (!detectTauriRuntime()) {
    return;
  }
  const { invoke } = await import('@tauri-apps/api/core');
  await invoke('reveal_launcher').catch(() => {});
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
  // Listening on the window itself: a listener on the app hears what is sent to any window.
  const { getCurrentWebviewWindow } = await import('@tauri-apps/api/webviewWindow');
  const unlisten = await getCurrentWebviewWindow().listen<unknown>('mellos://focus-target', (event) => {
    const target = decodeFocusTarget(event.payload);
    if (target) onTarget(target);
  });
  return unlisten;
}

/** Tells the desktop shell which UI language is active so the tray matches it. */
export async function syncDesktopLanguage(language: string): Promise<void> {
  if (!detectTauriRuntime()) return;
  const { invoke } = await import('@tauri-apps/api/core');
  await invoke('sync_ui_language', { language }).catch(() => {});
}

/** Updates the tray and notifies every other open window to reload with the new language. */
export async function changeDesktopLanguage(language: string): Promise<void> {
  if (!detectTauriRuntime()) return;
  const { invoke } = await import('@tauri-apps/api/core');
  await invoke('change_ui_language', { language }).catch(() => {});
}

export async function subscribeLanguageChangedBridge(
  onLanguageChanged: (language: string) => void,
): Promise<() => void> {
  if (!detectTauriRuntime()) {
    return () => {};
  }
  const { getCurrentWebviewWindow } = await import('@tauri-apps/api/webviewWindow');
  return getCurrentWebviewWindow().listen<unknown>('mellos://language-changed', (event) => {
    const rec = asRecord(event.payload, 'tauri.language');
    if (!rec.ok) return;
    const language = readString(rec.value, 'language', 'tauri.language');
    if (language.ok) onLanguageChanged(language.value);
  });
}

export type DesktopWindow = import('@tauri-apps/api/window').Window;

/** The desktop window this page is shown in, or `null` in a browser. */
export async function desktopWindow(): Promise<DesktopWindow | null> {
  if (!detectTauriRuntime()) return null;
  const { getCurrentWindow } = await import('@tauri-apps/api/window');
  return getCurrentWindow();
}
