import { DaemonKey } from '../domain/identifiers';
import { asRecord, readNullableString, readString } from './decodePrimitives';

export const DEFAULT_DAEMON_BASE_URL = 'http://127.0.0.1:47890';
export const DEFAULT_DAEMON_WS_URL = 'ws://127.0.0.1:47890';

export interface DaemonConnectionConfig {
  readonly baseUrl: string;
  readonly wsBaseUrl: string;
  readonly daemonKey: DaemonKey | null;
  readonly keyStatus: string;
  readonly isTauriRuntime: boolean;
}

export interface PttSignal {
  readonly pressed: boolean;
  readonly shortcut: string;
}

export interface FocusTargetSignal {
  readonly workspace: string | null;
  readonly node: string | null;
  readonly clickedPath: string | null;
}

function detectTauriRuntime(): boolean {
  return typeof window !== 'undefined' && '__TAURI_INTERNALS__' in window;
}

function readBrowserFallbackConfig(): DaemonConnectionConfig {
  const params =
    typeof window !== 'undefined' ? new URLSearchParams(window.location.search) : null;
  const portParam = params?.get('daemon_port');
  const validPort =
    portParam && /^\d+$/.test(portParam) && Number(portParam) >= 1 && Number(portParam) <= 65535
      ? Number(portParam)
      : 47890;

  return {
    baseUrl: `http://127.0.0.1:${validPort}`,
    wsBaseUrl: `ws://127.0.0.1:${validPort}`,
    daemonKey: null,
    keyStatus: 'browser_mode',
    isTauriRuntime: false,
  };
}

export async function resolveDaemonConnection(): Promise<DaemonConnectionConfig> {
  if (!detectTauriRuntime()) {
    return readBrowserFallbackConfig();
  }

  try {
    const { invoke } = await import('@tauri-apps/api/core');
    const raw = await invoke<unknown>('read_daemon_connection');
    const rec = asRecord(raw, 'tauri.read_daemon_connection');
    if (!rec.ok) {
      return readBrowserFallbackConfig();
    }
    const baseUrl = readString(rec.value, 'baseUrl', 'tauri.read_daemon_connection');
    const wsBaseUrl = readString(rec.value, 'wsBaseUrl', 'tauri.read_daemon_connection');
    const rawKey = readNullableString(rec.value, 'daemonKey', 'tauri.read_daemon_connection');
    const keyStatus = readString(rec.value, 'keyStatus', 'tauri.read_daemon_connection');

    const parsedKey = rawKey.ok && rawKey.value ? DaemonKey.parse(rawKey.value) : null;
    return {
      baseUrl: baseUrl.ok ? baseUrl.value : DEFAULT_DAEMON_BASE_URL,
      wsBaseUrl: wsBaseUrl.ok ? wsBaseUrl.value : DEFAULT_DAEMON_WS_URL,
      daemonKey: parsedKey && parsedKey.ok ? parsedKey.value : null,
      keyStatus: keyStatus.ok ? keyStatus.value : 'unknown',
      isTauriRuntime: true,
    };
  } catch {
    return readBrowserFallbackConfig();
  }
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

export async function subscribePttBridge(
  onSignal: (signal: PttSignal) => void,
): Promise<() => void> {
  if (!detectTauriRuntime()) {
    return () => {};
  }
  const { listen } = await import('@tauri-apps/api/event');
  const unlisten = await listen<unknown>('mellos://ptt-state', (event) => {
    const rec = asRecord(event.payload, 'tauri.ptt');
    if (!rec.ok) return;
    const pressed = rec.value['pressed'];
    const shortcut = rec.value['shortcut'];
    if (typeof pressed === 'boolean' && typeof shortcut === 'string') {
      onSignal({ pressed, shortcut });
    }
  });
  return unlisten;
}

export async function subscribeFocusTargetBridge(
  onTarget: (target: FocusTargetSignal) => void,
): Promise<() => void> {
  if (!detectTauriRuntime()) {
    return () => {};
  }
  const { listen } = await import('@tauri-apps/api/event');
  const unlisten = await listen<unknown>('mellos://focus-target', (event) => {
    const rec = asRecord(event.payload, 'tauri.focus');
    if (!rec.ok) return;
    const workspace = readNullableString(rec.value, 'workspace', 'tauri.focus');
    const node = readNullableString(rec.value, 'node', 'tauri.focus');
    const clickedPath = readNullableString(rec.value, 'clickedPath', 'tauri.focus');
    onTarget({
      workspace: workspace.ok ? workspace.value : null,
      node: node.ok ? node.value : null,
      clickedPath: clickedPath.ok ? clickedPath.value : null,
    });
  });
  return unlisten;
}
