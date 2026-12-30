import { useEffect, useRef, useState, type CSSProperties, type MouseEvent } from 'react';
import {
  ChevronsDownUp,
  ChevronsUpDown,
  FolderTree,
  LockOpen,
  Network,
  OctagonAlert,
  RefreshCw,
  Shield,
  WifiOff,
  X,
  type LucideIcon,
} from 'lucide-react';
import {
  changeDesktopLanguage,
  desktopWindow,
  focusMainStudioWindow,
  openQuickPopupWindow,
} from './api/tauriBridge';
import type { WorkstationSession } from './app/workstationSessionTypes';
import { CreateAuditorModal } from './components/CreateAuditorModal';
import { CreateUnitModal } from './components/CreateUnitModal';
import { PaneResizeHandle } from './components/PaneResizeHandle';
import { StatusBar } from './components/StatusBar';
import { TicketBoardOverlay, type TicketBoardLaunchState } from './components/TicketBoardOverlay';
import { TopCommandBar } from './components/TopCommandBar';
import { TreeContextMenu, type UnitMenuCommand } from './components/TreeContextMenu';
import { UnitInspector, type InspectorTab } from './components/UnitInspector';
import { UnitTerminalPane } from './components/UnitTerminalPane';
import { UnitTree } from './components/UnitTree';
import { countActiveTickets, countInReviewTickets } from './domain/ticket';
import {
  DEFAULT_LEFT_PANE_WIDTH,
  DEFAULT_RIGHT_PANE_WIDTH,
  MAX_SIDE_PANE_WIDTH,
  MIN_LEFT_PANE_WIDTH,
  MIN_RIGHT_PANE_WIDTH,
  clampPaneWidths,
  loadPaneWidths,
  resizeLeftPane,
  resizeRightPane,
  savePaneWidths,
  type PaneWidths,
} from './rules/paneLayout';
import {
  foldedBy,
  UNIT_TREE_MODES,
  withToggledDir,
  type TreeFolding,
  type UnitTreeMode,
} from './rules/unitTreeLayout';
import { auditorUnit, findUnit, rootUnit, type UnitNode } from './domain/tree';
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

const TREE_MODE_ICON: Record<UnitTreeMode, LucideIcon> = {
  units: Network,
  directories: FolderTree,
};

function treeModeHint(mode: UnitTreeMode): string {
  switch (mode) {
    case 'units':
      return t('Only the units, each under its superior');
    case 'directories':
      return t('Every folder of the project, as it lies on disk');
  }
}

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

  const { state, translation } = session;
  const { tree } = state;

  const [treeMode, setTreeMode] = useState<UnitTreeMode>('units');
  const [folding, setFolding] = useState<TreeFolding>(() => foldedBy('units-open'));
  const [inspectorTab, setInspectorTab] = useState<InspectorTab>('replies');
  const [selectedDocPath, setSelectedDocPath] = useState<string | null>(null);
  const [unitMenu, setUnitMenu] = useState<{
    readonly x: number;
    readonly y: number;
    readonly node: UnitNode;
  } | null>(null);
  const [newUnit, setNewUnit] = useState<NewUnitDraft | null>(null);
  const [creatingAuditor, setCreatingAuditor] = useState(false);
  const [ticketBoardLaunch, setTicketBoardLaunch] = useState<TicketBoardLaunchState | null>(null);
  const [paneWidths, setPaneWidths] = useState<PaneWidths>(() => loadPaneWidths());
  const [bodyWidth, setBodyWidth] = useState<number>(0);
  const [resizingPanes, setResizingPanes] = useState(false);
  const workspaceBodyRef = useRef<HTMLDivElement | null>(null);

  useEffect(() => {
    const el = workspaceBodyRef.current;
    if (!el) return;
    const measure = () => setBodyWidth(el.getBoundingClientRect().width);
    measure();
    const observer = new ResizeObserver(measure);
    observer.observe(el);
    return () => observer.disconnect();
  }, [route.kind]);

  const projectName = route.kind === 'main' ? (tree?.workspace.name ?? null) : null;
  useEffect(() => {
    if (projectName === null) return;
    void desktopWindow().then((found) => found?.setTitle(`${projectName} · Mellos`));
  }, [projectName]);

  // Translate unit status summaries in small background batches when translation mode is active.
  useEffect(() => {
    if (!translation.enabled || !tree) return;
    const summaries = tree.nodes.map((node) => node.status_summary);
    translation.ensureTextsTranslated(summaries, 'background');
  }, [translation, tree]);

  if (route.kind === 'popup') {
    return (
      <div className="app-shell">
        <QuickPopupView
          workspaceId={route.workspaceId}
          nodeId={route.nodeId}
          clickedPath={route.clickedPath}
          node={tree ? findUnit(tree, route.nodeId) : null}
          connectionPhase={state.connectionPhase}
          treeLoaded={tree !== null}
          banners={<StatusBanners session={session} />}
          translation={translation}
          client={session.client}
          webglPool={webglPool}
          previewLines={session.previewTranscripts?.get(route.nodeId) ?? null}
          onWakeNode={session.wakeNode}
          onConfirmTerminalReady={session.confirmTerminalReady}
          onSaveScreenshot={session.saveScreenshot}
          onError={session.reportError}
        />
      </div>
    );
  }

  const workspace = tree?.workspace ?? null;
  const selectedNode = tree ? findUnit(tree, state.selectedNodeId) : null;
  const hasAuditor = tree ? auditorUnit(tree) !== null : false;
  const defaultAuditorAgent = tree ? (rootUnit(tree)?.agent ?? null) : null;
  const showLeftPane = tree !== null || state.workspaces.length === 0;
  const showRightPane = Boolean(tree && selectedNode);
  const effectivePaneWidths = clampPaneWidths(paneWidths, bodyWidth, {
    hasLeft: showLeftPane,
    hasRight: showRightPane,
  });

  function updatePaneWidths(next: PaneWidths) {
    setPaneWidths(next);
    savePaneWidths(next);
  }

  const workspaceBodyStyle = {
    '--tree-width': `${effectivePaneWidths.left}px`,
    '--right-pane-width': `${effectivePaneWidths.right}px`,
  } as CSSProperties;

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

  function openProjectDoc(relPath: string) {
    setSelectedDocPath(relPath);
    setInspectorTab('docs');
    translation.requestDocumentTranslation({ kind: 'file', rel_path: relPath });
  }

  return (
    <div className="app-shell">
      <TopCommandBar
        activeWorkspace={workspace}
        activeTicketCount={countActiveTickets(state.tickets)}
        inReviewTicketCount={countInReviewTickets(state.tickets)}
        onOpenTickets={() => setTicketBoardLaunch({})}
        onToggleEmergencyBrake={session.toggleEmergencyBrake}
        onChangeLanguage={(language) => {
          void saveLanguage(language).then(async (saved) => {
            if (!saved.ok) {
              session.reportError(saved.error);
              return;
            }
            await changeDesktopLanguage(language);
            window.location.reload();
          });
        }}
      />

      <StatusBanners session={session} />

      <div
        ref={workspaceBodyRef}
        className={`workspace-body ${resizingPanes ? 'is-resizing-panes' : ''}`}
        style={workspaceBodyStyle}
      >
        {showLeftPane && (
          <>
            <aside className="left-pane">
          <div className="pane-header">
            <div className="mode-switch" role="tablist">
              {UNIT_TREE_MODES.map((mode) => {
                const ModeIcon = TREE_MODE_ICON[mode];
                const hint = treeModeHint(mode);
                return (
                  <button
                    key={mode}
                    type="button"
                    role="tab"
                    aria-selected={mode === treeMode}
                    aria-label={hint}
                    className={mode === treeMode ? 'selected' : ''}
                    title={hint}
                    onClick={() => setTreeMode(mode)}
                  >
                    <ModeIcon size={13} />
                  </button>
                );
              })}
            </div>
            <span className="pane-actions">
              {tree && !hasAuditor && (
                <button
                  type="button"
                  className="btn sm icon-only"
                  title={t('Create auditor unit')}
                  aria-label={t('Create auditor unit')}
                  onClick={() => setCreatingAuditor(true)}
                >
                  <Shield size={13} />
                </button>
              )}
              <button
                type="button"
                className="btn sm icon-only"
                title={t('Expand all')}
                aria-label={t('Expand all')}
                onClick={() => setFolding(foldedBy('all-open'))}
              >
                <ChevronsUpDown size={13} />
              </button>
              <button
                type="button"
                className="btn sm icon-only"
                title={t('Collapse all')}
                aria-label={t('Collapse all')}
                onClick={() => setFolding(foldedBy('all-closed'))}
              >
                <ChevronsDownUp size={13} />
              </button>
            </span>
          </div>
          <div className="pane-scroll">
            <UnitTree
              tree={tree}
              selectedNodeId={state.selectedNodeId}
              mode={treeMode}
              folding={folding}
              {...(translation.enabled
                ? {
                    translatedTexts: translation.state.textCache,
                    docs: translation.state.docs,
                    selectedDocPath,
                    onOpenDoc: openProjectDoc,
                  }
                : {})}
              onSelectNode={session.selectNode}
              onToggleDir={(relDir) => setFolding((prev) => withToggledDir(prev, relDir))}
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
            <PaneResizeHandle
              side="left"
              value={effectivePaneWidths.left}
              min={MIN_LEFT_PANE_WIDTH}
              max={MAX_SIDE_PANE_WIDTH}
              label={t('Drag to resize unit list (double-click to reset)')}
              onChange={(nextLeft) =>
                updatePaneWidths(resizeLeftPane(effectivePaneWidths, nextLeft, bodyWidth, showRightPane))
              }
              onReset={() =>
                updatePaneWidths(
                  resizeLeftPane(effectivePaneWidths, DEFAULT_LEFT_PANE_WIDTH, bodyWidth, showRightPane),
                )
              }
              onDraggingChange={setResizingPanes}
            />
          </>
        )}

        <UnitTerminalPane
          node={selectedNode}
          workspaces={tree ? [] : state.workspaces}
          onOpenWorkspace={(workspaceId) => void focusMainStudioWindow(workspaceId)}
          client={session.client}
          webglPool={webglPool}
          translation={translation}
          previewLines={
            selectedNode ? (session.previewTranscripts?.get(selectedNode.id) ?? null) : null
          }
          onWakeNode={session.wakeNode}
          onOpenPopup={openPopup}
          onConfirmTerminalReady={session.confirmTerminalReady}
          onSaveScreenshot={session.saveScreenshot}
          onError={session.reportError}
        />

        {tree && selectedNode && (
          <>
            <PaneResizeHandle
              side="right"
              value={effectivePaneWidths.right}
              min={MIN_RIGHT_PANE_WIDTH}
              max={MAX_SIDE_PANE_WIDTH}
              label={t('Drag to resize inspector panel (double-click to reset)')}
              onChange={(nextRight) =>
                updatePaneWidths(resizeRightPane(effectivePaneWidths, nextRight, bodyWidth, showLeftPane))
              }
              onReset={() =>
                updatePaneWidths(
                  resizeRightPane(effectivePaneWidths, DEFAULT_RIGHT_PANE_WIDTH, bodyWidth, showLeftPane),
                )
              }
              onDraggingChange={setResizingPanes}
            />
            <UnitInspector
              tree={tree}
              node={selectedNode}
              messages={state.selectedMessages}
              tickets={state.tickets}
              charter={state.selectedCharter}
              translation={translation}
              activeTab={inspectorTab}
              onChangeTab={setInspectorTab}
              onOpenTicketBoard={(launch) => setTicketBoardLaunch(launch)}
              selectedDocPath={selectedDocPath}
              onSelectDocPath={setSelectedDocPath}
              onSelectNode={session.selectNode}
              onChangeAgent={session.setUnitAgent}
              onChangeModel={session.setUnitModel}
              onChangeCodexAppListing={session.setUnitCodexAppListing}
              onSaveCharter={session.saveCharter}
              onSaveInstructions={session.saveInstructions}
              onError={session.reportError}
            />
          </>
        )}
      </div>

      <StatusBar connectionPhase={state.connectionPhase} daemonVersion={state.daemonVersion} tree={tree} />

      {unitMenu && (
        <TreeContextMenu
          x={unitMenu.x}
          y={unitMenu.y}
          canCreateSubordinate={unitMenu.node.role !== 'auditor'}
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

      {creatingAuditor && (
        <CreateAuditorModal
          defaultAgent={defaultAuditorAgent}
          onCreate={session.createAuditor}
          onClose={() => setCreatingAuditor(false)}
        />
      )}

      {tree && ticketBoardLaunch !== null && (
        <TicketBoardOverlay
          tree={tree}
          tickets={state.tickets}
          ticketCommentsById={state.ticketCommentsById}
          translation={translation}
          initialLaunch={ticketBoardLaunch}
          onLoadDetail={session.loadTicketDetail}
          onCreateTicket={session.createTicket}
          onUpdateTicket={session.updateTicket}
          onAddComment={session.addTicketComment}
          onSelectUnit={session.selectNode}
          onClose={() => setTicketBoardLaunch(null)}
        />
      )}
    </div>
  );
}

function StatusBanners({ session }: { readonly session: WorkstationSession }) {
  const { state } = session;
  const { tree } = state;
  const workspace = tree?.workspace ?? null;
  const notice = state.lastNotice;

  return (
    <>
      {workspace?.emergency_brake_active && (
        <div className="connection-banner brake">
          <span className="banner-text">
            <OctagonAlert size={14} />
            {t(
              'EMERGENCY STOP — every agent was told to stop and wait for you. Messages between units are held until you release it.',
            )}
            {workspace.emergency_brake_reason && ` (${workspace.emergency_brake_reason})`}
          </span>
          <button
            type="button"
            className="btn sm icon-only danger"
            title={t('Release')}
            aria-label={t('Release')}
            onClick={session.toggleEmergencyBrake}
          >
            <LockOpen size={12} />
          </button>
        </div>
      )}

      {state.connectionPhase === 'offline' && (
        <div className="connection-banner offline">
          <span className="banner-text">
            <WifiOff size={14} />
            {state.connectionDetail ?? t('Disconnected from mellosd.')}
          </span>
          <button
            type="button"
            className="btn sm icon-only"
            title={t('Retry')}
            aria-label={t('Retry')}
            onClick={session.retryConnection}
          >
            <RefreshCw size={12} />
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

      {notice && (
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
      )}
    </>
  );
}
