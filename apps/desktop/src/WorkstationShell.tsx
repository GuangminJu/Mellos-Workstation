import { useEffect, useRef, useState, type MouseEvent } from 'react';
import { OctagonAlert, RefreshCw, WifiOff, X } from 'lucide-react';
import { openQuickPopupWindow } from './api/tauriBridge';
import type { WorkstationSession } from './app/workstationSessionTypes';
import { CreateUnitModal } from './components/CreateUnitModal';
import { TopCommandBar } from './components/TopCommandBar';
import { TreeContextMenu, type UnitMenuCommand } from './components/TreeContextMenu';
import { UnitInspector } from './components/UnitInspector';
import { UnitTerminalPane } from './components/UnitTerminalPane';
import { UnitTree } from './components/UnitTree';
import { UNIT_TREE_MODES, type UnitTreeMode } from './rules/unitTreeLayout';
import { findUnit, type UnitNode } from './domain/tree';
import { saveLanguage } from './i18n/languageSetting';
import { t } from './i18n/translate';
import type { AppLaunchRoute } from './rules/launchMode';
import { MAX_WEBGL_CONTEXTS, WebglContextPool } from './terminal/webglPool';
import { QuickPopupView } from './views/QuickPopupView';

export interface WorkstationShellProps {
  readonly route: AppLaunchRoute;
  readonly session: WorkstationSession;
}

interface NewUnitDraft {
  readonly superior: UnitNode;
  readonly existingRelDir: string | null;
}

const TREE_MODE_LABEL: Record<UnitTreeMode, string> = {
  units: 'Units',
  directories: 'Folders',
};

const TREE_MODE_HINT: Record<UnitTreeMode, string> = {
  units: 'Only the units, each under its superior',
  directories: 'Every folder of the project, as it lies on disk',
};

export function WorkstationShell({ route, session }: WorkstationShellProps) {
  const webglPoolRef = useRef<WebglContextPool | null>(null);
  if (!webglPoolRef.current) {
    webglPoolRef.current = new WebglContextPool(MAX_WEBGL_CONTEXTS);
  }
  const webglPool = webglPoolRef.current;

  useEffect(() => {
    return () => {
      webglPool.releaseAll();
    };
  }, [webglPool]);

  const { state } = session;
  const { tree } = state;

  const [treeMode, setTreeMode] = useState<UnitTreeMode>('units');
  const [toggledDirs, setToggledDirs] = useState<ReadonlySet<string>>(() => new Set());
  const [unitMenu, setUnitMenu] = useState<{
    readonly x: number;
    readonly y: number;
    readonly node: UnitNode;
  } | null>(null);
  const [newUnit, setNewUnit] = useState<NewUnitDraft | null>(null);

  if (route.kind === 'popup') {
    return (
      <div className="app-shell">
        <NoticeBanner session={session} />
        <QuickPopupView
          workspaceId={route.workspaceId}
          nodeId={route.nodeId}
          clickedPath={route.clickedPath}
          node={tree ? findUnit(tree, route.nodeId) : null}
          client={session.client}
          webglPool={webglPool}
          previewLines={session.previewTranscripts?.get(route.nodeId) ?? null}
          onWakeNode={session.wakeNode}
          onConfirmTerminalReady={session.confirmTerminalReady}
          onSendBossMessage={(node, message, screenshots) =>
            session.sendBossMessage(node, message, screenshots, route.clickedPath)
          }
          onError={session.reportError}
        />
      </div>
    );
  }

  const workspace = tree?.workspace ?? null;
  const selectedNode = tree ? findUnit(tree, state.selectedNodeId) : null;

  function toggleDir(relDir: string) {
    setToggledDirs((prev) => {
      const next = new Set(prev);
      if (!next.delete(relDir)) next.add(relDir);
      return next;
    });
  }

  function openPopup(node: UnitNode) {
    if (state.activeWorkspaceId) {
      void openQuickPopupWindow(state.activeWorkspaceId, node.id, node.rel_dir || null);
    }
  }

  function runUnitMenuCommand(command: UnitMenuCommand, node: UnitNode) {
    setUnitMenu(null);
    switch (command) {
      case 'open_conversation':
        session.selectNode(node.id);
        break;
      case 'open_popup':
        openPopup(node);
        break;
      case 'create_subordinate':
        setNewUnit({ superior: node, existingRelDir: null });
        break;
    }
  }

  return (
    <div className="app-shell">
      <TopCommandBar
        workspaces={state.workspaces}
        activeWorkspace={workspace}
        daemonVersion={state.daemonVersion}
        onSelectWorkspace={session.selectWorkspace}
        onToggleEmergencyBrake={session.toggleEmergencyBrake}
        onChangeLanguage={(language) => {
          void saveLanguage(language).then((saved) => {
            if (saved.ok) window.location.reload();
            else session.reportError(saved.error);
          });
        }}
      />

      {workspace?.emergency_brake_active && (
        <div className="connection-banner brake">
          <span className="banner-text">
            <OctagonAlert size={14} />
            {t(
              'EMERGENCY STOP — every agent was told to stop and wait for you. Messages between units are held until you release it.',
            )}
            {workspace.emergency_brake_reason && ` (${workspace.emergency_brake_reason})`}
          </span>
          <button type="button" className="btn sm danger" onClick={session.toggleEmergencyBrake}>
            {t('Release')}
          </button>
        </div>
      )}

      {state.connectionPhase === 'offline' && (
        <div className="connection-banner offline">
          <span className="banner-text">
            <WifiOff size={14} />
            {state.connectionDetail ?? t('Disconnected from mellosd.')}
          </span>
          <button type="button" className="btn sm" onClick={session.retryConnection}>
            <RefreshCw size={12} />
            {t('Retry')}
          </button>
        </div>
      )}

      {state.connectionPhase === 'connecting' && (
        <div className="connection-banner waiting">
          <span>{state.connectionDetail ?? t('Connecting to mellosd…')}</span>
        </div>
      )}

      {tree?.topology_error && (
        <div className="connection-banner offline">
          <span>
            {t('The unit files on disk do not load, so the last good tree is shown: {error}', {
              error: tree.topology_error,
            })}
          </span>
        </div>
      )}

      <NoticeBanner session={session} />

      <div className="workspace-body">
        <aside className="left-pane">
          <div className="pane-header">
            <div className="mode-switch" role="tablist">
              {UNIT_TREE_MODES.map((mode) => (
                <button
                  key={mode}
                  type="button"
                  role="tab"
                  aria-selected={mode === treeMode}
                  className={mode === treeMode ? 'selected' : ''}
                  title={t(TREE_MODE_HINT[mode])}
                  onClick={() => setTreeMode(mode)}
                >
                  {t(TREE_MODE_LABEL[mode])}
                </button>
              ))}
            </div>
            {tree && (
              <span className="pane-count tabular">
                {t('{count} running', {
                  count: tree.nodes.filter((node) => node.active_pty_id !== null).length,
                })}
              </span>
            )}
          </div>
          <div className="pane-scroll">
            <UnitTree
              tree={tree}
              selectedNodeId={state.selectedNodeId}
              mode={treeMode}
              toggledDirs={toggledDirs}
              onSelectNode={session.selectNode}
              onToggleDir={toggleDir}
              onOpenUnitMenu={(event: MouseEvent, node) => {
                event.preventDefault();
                setUnitMenu({ x: event.clientX, y: event.clientY, node });
              }}
              onMakeUnit={(dir) => {
                const superior = tree ? findUnit(tree, dir.owner_node_id) : null;
                if (superior) setNewUnit({ superior, existingRelDir: dir.rel_dir });
              }}
            />
          </div>
        </aside>

        <UnitTerminalPane
          node={selectedNode}
          client={session.client}
          webglPool={webglPool}
          previewLines={
            selectedNode ? (session.previewTranscripts?.get(selectedNode.id) ?? null) : null
          }
          onWakeNode={session.wakeNode}
          onOpenPopup={openPopup}
          onConfirmTerminalReady={session.confirmTerminalReady}
          onSendBossMessage={(node, message, screenshots) =>
            session.sendBossMessage(node, message, screenshots, null)
          }
          onError={session.reportError}
        />

        {tree && selectedNode && (
          <UnitInspector
            tree={tree}
            node={selectedNode}
            messages={state.selectedMessages}
            charter={state.selectedCharter}
            onSelectNode={session.selectNode}
            onChangeAgent={session.setUnitAgent}
          />
        )}
      </div>

      {unitMenu && (
        <TreeContextMenu
          x={unitMenu.x}
          y={unitMenu.y}
          onSelectCommand={(command) => runUnitMenuCommand(command, unitMenu.node)}
          onClose={() => setUnitMenu(null)}
        />
      )}

      {newUnit && (
        <CreateUnitModal
          superior={newUnit.superior}
          existingRelDir={newUnit.existingRelDir}
          onCreate={session.createUnit}
          onClose={() => setNewUnit(null)}
        />
      )}
    </div>
  );
}

function NoticeBanner({ session }: { readonly session: WorkstationSession }) {
  const notice = session.state.lastNotice;
  if (!notice) return null;
  return (
    <div className={`connection-banner ${notice.kind === 'error' ? 'offline' : 'info'}`}>
      <span>{notice.text}</span>
      <button
        type="button"
        className="btn icon-only sm"
        onClick={session.clearNotice}
        aria-label={t('Dismiss notification')}
      >
        <X size={12} />
      </button>
    </div>
  );
}
