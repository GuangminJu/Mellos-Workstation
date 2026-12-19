import { useEffect, useMemo, useRef, useState, type MouseEvent } from 'react';
import { OctagonAlert, RefreshCw, WifiOff, X } from 'lucide-react';
import { openQuickPopupWindow } from './api/tauriBridge';
import type { WorkstationSession } from './app/workstationSessionTypes';
import { FocusBench } from './components/FocusBench';
import { NodeActionModal, type NodeModalState } from './components/NodeActionModal';
import { PulseDirectoryTree } from './components/PulseDirectoryTree';
import { RightInspectorPanel, type RightTabKind } from './components/RightInspectorPanel';
import { TopCommandBar } from './components/TopCommandBar';
import {
  TreeContextMenu,
  type ContextMenuCommand,
  type ContextMenuTarget,
} from './components/TreeContextMenu';
import type { NodeId } from './domain/identifiers';
import type { TreeNode } from './domain/topology';
import { saveLanguage } from './i18n/languageSetting';
import { t } from './i18n/translate';
import type { AppLaunchRoute, MainViewKind } from './rules/launchMode';
import { deriveTriageQueue } from './rules/triageDerivation';
import { MAX_WEBGL_CONTEXTS, WebglContextPool } from './terminal/webglPool';
import { QuickPopupView } from './views/QuickPopupView';
import { TopologyView } from './views/TopologyView';
import { WarRoomView } from './views/WarRoomView';

export interface WorkstationShellProps {
  readonly route: AppLaunchRoute;
  readonly session: WorkstationSession;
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

  const { state } = session;

  const [activeView, setActiveView] = useState<MainViewKind>(
    route.kind === 'main' ? route.initialView : 'studio',
  );
  const [rightTab, setRightTab] = useState<RightTabKind>('thoughts');
  const [rightCollapsed, setRightCollapsed] = useState(false);
  const [collapsedNodes, setCollapsedNodes] = useState<ReadonlySet<NodeId>>(() => new Set());
  const [splitEnabled, setSplitEnabled] = useState(false);
  const [contextMenu, setContextMenu] = useState<{
    readonly x: number;
    readonly y: number;
    readonly target: ContextMenuTarget;
  } | null>(null);
  const [modal, setModal] = useState<NodeModalState | null>(null);

  const selectedNode = useMemo(
    () => state.tree?.nodes.find((node) => node.id === state.selectedNodeId) ?? null,
    [state.tree, state.selectedNodeId],
  );

  const secondaryNode = useMemo(() => {
    if (!splitEnabled || !state.tree) return null;
    const candidateId =
      state.splitSecondaryNodeId ??
      selectedNode?.parent_id ??
      state.tree.nodes.find((node) => node.id !== state.selectedNodeId)?.id ??
      null;
    if (!candidateId || candidateId === state.selectedNodeId) return null;
    return state.tree.nodes.find((node) => node.id === candidateId) ?? null;
  }, [splitEnabled, state.tree, state.splitSecondaryNodeId, selectedNode, state.selectedNodeId]);

  const activeAlertForSelected = useMemo(() => {
    if (!selectedNode) return null;
    const candidates = state.thoughts.filter(
      (thought) =>
        thought.node_id === selectedNode.id &&
        thought.status !== 'resolved' &&
        (thought.level === 'red' || thought.level === 'yellow'),
    );
    return candidates.find((thought) => thought.level === 'red') ?? candidates[0] ?? null;
  }, [selectedNode, state.thoughts]);

  const triage = useMemo(
    () =>
      deriveTriageQueue({
        nodes: state.tree?.nodes ?? [],
        thoughts: state.thoughts,
        deleteApprovals: state.deleteApprovals,
        waivers: state.waivers,
        dependencyEdges: state.tree?.dependency_edges ?? [],
        diffGatesByNode: state.diffGateByNode,
        metrics: state.metrics,
      }),
    [
      state.tree,
      state.thoughts,
      state.deleteApprovals,
      state.waivers,
      state.diffGateByNode,
      state.metrics,
    ],
  );

  const pendingBossCount = Math.max(
    triage.totalPendingCount,
    state.tree?.workspace.pending_boss_decisions ?? 0,
  );

  if (route.kind === 'popup') {
    const popupNode = state.tree?.nodes.find((node) => node.id === route.nodeId) ?? selectedNode;
    const popupAlert =
      state.thoughts.find(
        (thought) =>
          thought.node_id === route.nodeId &&
          thought.status !== 'resolved' &&
          (thought.level === 'red' || thought.level === 'yellow'),
      ) ?? null;

    return (
      <div className="app-shell">
        <NoticeBanner session={session} />
        <QuickPopupView
          client={session.client}
          webglPool={webglPool}
          workspaceId={route.workspaceId}
          nodeId={route.nodeId}
          clickedPath={route.clickedPath}
          node={popupNode}
          activeAlert={popupAlert}
          previewLines={session.previewTranscripts?.get(route.nodeId) ?? null}
          onWakeNode={session.wakeNode}
          onConfirmTerminalReady={session.confirmTerminalReady}
          onSendBossMessage={(node, msg, shots) =>
            session.sendBossMessage(node, msg, shots, route.clickedPath)
          }
          onError={session.reportError}
        />
      </div>
    );
  }

  function toggleCollapse(nodeId: NodeId) {
    setCollapsedNodes((prev) => {
      const next = new Set(prev);
      if (next.has(nodeId)) {
        next.delete(nodeId);
      } else {
        next.add(nodeId);
      }
      return next;
    });
  }

  function handleContextMenu(event: MouseEvent, target: ContextMenuTarget) {
    event.preventDefault();
    setContextMenu({ x: event.clientX, y: event.clientY, target });
  }

  function handleContextCommand(command: ContextMenuCommand, target: ContextMenuTarget) {
    setContextMenu(null);
    const activeWsId = state.activeWorkspaceId;

    if (target.kind === 'unmanaged') {
      const ownerId = target.dir.owner_node_id;
      const folderName = target.dir.rel_dir.split('/').pop() ?? target.dir.rel_dir;
      switch (command) {
        case 'focus_conversation':
          session.selectNode(ownerId);
          setActiveView('studio');
          return;
        case 'open_popup':
          if (activeWsId) {
            void openQuickPopupWindow(activeWsId, ownerId, target.dir.rel_dir);
          }
          return;
        case 'designate_mode':
          setModal({
            kind: 'designate_mode',
            relDir: target.dir.rel_dir,
            initialName: folderName,
            currentNode: null,
            unmanagedDir: target.dir,
          });
          return;
        case 'request_delete':
          setModal({
            kind: 'request_delete',
            nodeId: ownerId,
            targetRelPath: target.dir.rel_dir,
          });
          return;
        default:
          return;
      }
    }

    const node: TreeNode = target.node;
    switch (command) {
      case 'focus_conversation':
        session.selectNode(node.id);
        setActiveView('studio');
        break;
      case 'open_popup':
        if (activeWsId) {
          void openQuickPopupWindow(activeWsId, node.id, node.rel_dir || null);
        }
        break;
      case 'create_subdir':
        setModal({ kind: 'create_subdir', parent: node });
        break;
      case 'designate_mode':
        setModal({
          kind: 'designate_mode',
          relDir: node.rel_dir,
          initialName: node.display_name,
          currentNode: node,
          unmanagedDir: null,
        });
        break;
      case 'promote_leaf':
        setModal({ kind: 'promote_leaf', node });
        break;
      case 'switch_agent':
        setModal({ kind: 'switch_agent', node });
        break;
      case 'graceful_handoff':
        setModal({ kind: 'handoff', node });
        break;
      case 'toggle_watch_voice':
        void session.toggleWatchVoice(node);
        break;
      case 'request_delete':
        setModal({
          kind: 'request_delete',
          nodeId: node.id,
          targetRelPath: node.rel_dir || node.display_name,
        });
        break;
    }
  }

  const selectedCharter = selectedNode ? state.charterByNode.get(selectedNode.id) ?? null : null;
  const selectedDiffGate = selectedNode ? state.diffGateByNode.get(selectedNode.id) ?? null : null;
  const selectedMetrics =
    selectedNode && state.metrics
      ? state.metrics.nodes.find((entry) => entry.node_id === selectedNode.id) ?? null
      : null;

  return (
    <div className="app-shell">
      <TopCommandBar
        workspaces={state.workspaces}
        activeWorkspace={state.tree?.workspace ?? state.workspaces[0] ?? null}
        activeView={activeView}
        pendingBossDecisions={pendingBossCount}
        pttActive={state.pttActive}
        pttShortcut={state.pttShortcut}
        activeUtterance={state.activeUtterance}
        onSelectWorkspace={(wsId) => void session.selectWorkspace(wsId)}
        onSelectView={setActiveView}
        onChangeParticipation={(mode) => void session.setParticipationMode(mode)}
        onChangeBossFamiliarity={(percent) => void session.setBossFamiliarity(percent)}
        onChangeVoicePolicy={(policy) => void session.setVoicePolicy(policy)}
        onTogglePttModal={() =>
          setModal({ kind: 'ptt_dictation', focusedNodeId: state.selectedNodeId })
        }
        onToggleEmergencyBrake={() => void session.toggleEmergencyBrake()}
        onChangeLanguage={(language) => {
          void saveLanguage(language).then((saved) => {
            if (saved.ok) window.location.reload();
            else session.reportError(saved.error);
          });
        }}
      />

      {state.tree?.workspace.emergency_brake_active && (
        <div className="connection-banner brake">
          <span style={{ display: 'inline-flex', alignItems: 'center', gap: 7, fontWeight: 600 }}>
            <OctagonAlert size={14} />
            {t('EMERGENCY BRAKE ENGAGED — Agents were told to stop; agent-to-agent messages and work order completion are held. Agent processes keep running.')}
            {state.tree.workspace.emergency_brake_reason
              ? ` (${state.tree.workspace.emergency_brake_reason})`
              : ''}
          </span>
          <button
            type="button"
            className="btn sm danger"
            onClick={() => void session.toggleEmergencyBrake()}
          >
            {t('Release Brake')}
          </button>
        </div>
      )}

      {state.connectionPhase === 'offline' && (
        <div className="connection-banner offline">
          <span style={{ display: 'inline-flex', alignItems: 'center', gap: 7 }}>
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
        <div className="connection-banner connecting">
          <span>{state.connectionDetail ?? t('Connecting to mellosd control plane…')}</span>
        </div>
      )}

      <GovernanceBanner session={session} />
      <NoticeBanner session={session} />

      <div className="workspace-body">
        {activeView === 'studio' && (
          <div className="studio-layout">
            <aside className="studio-left-pane">
              <div className="pane-header">
                <span className="pane-title">{t('Living Pulse Tree')}</span>
                <span className="pill slate tabular" style={{ height: 20, fontSize: 10 }}>
                  {t('{active}/{max} live', {
                    active: state.tree?.workspace.active_agent_count ?? 0,
                    max: state.tree?.workspace.max_active_agents ?? 4,
                  })}
                </span>
              </div>
              <div className="pane-scroll">
                <PulseDirectoryTree
                  snapshot={state.tree}
                  selectedNodeId={state.selectedNodeId}
                  collapsedIds={collapsedNodes}
                  onSelectNode={session.selectNode}
                  onToggleCollapse={toggleCollapse}
                  onOpenNodeContextMenu={handleContextMenu}
                />
              </div>
            </aside>

            <FocusBench
              client={session.client}
              webglPool={webglPool}
              selectedNode={selectedNode}
              secondaryNode={secondaryNode}
              activeAlert={activeAlertForSelected}
              splitActive={splitEnabled}
              previewTranscripts={session.previewTranscripts}
              onWakeNode={session.wakeNode}
              onConfirmTerminalReady={session.confirmTerminalReady}
              onOpenHandoff={(node) => setModal({ kind: 'handoff', node })}
              onOpenSwitchAgent={(node) => setModal({ kind: 'switch_agent', node })}
              onOpenPopup={(node) => {
                if (state.activeWorkspaceId) {
                  void openQuickPopupWindow(state.activeWorkspaceId, node.id, node.rel_dir || null);
                }
              }}
              onToggleSplit={() => {
                setSplitEnabled((prev) => !prev);
                session.toggleSplitTerminal();
              }}
              onRuleAndNotifyBoth={session.ruleConflictAndNotifyBoth}
              onApproveWaiver={session.approveWaiverFromConflict}
              onTrackInWatchlist={session.trackInWatchlist}
              onSendBossMessage={(node, msg, shots) => session.sendBossMessage(node, msg, shots)}
              onError={session.reportError}
            />

            <RightInspectorPanel
              collapsed={rightCollapsed}
              activeTab={rightTab}
              mainBranch={state.tree?.workspace.branch ?? 'main'}
              selectedNode={selectedNode}
              thoughts={state.thoughts}
              orders={state.orders}
              orderGroups={state.orderGroups}
              timeline={state.timeline}
              charter={selectedCharter}
              diffGate={selectedDiffGate}
              nodeMetrics={selectedMetrics}
              latestBuildRun={state.latestBuildRun}
              onToggleCollapsed={() => setRightCollapsed((prev) => !prev)}
              onSelectTab={setRightTab}
              onJumpToNode={(nodeId) => {
                session.selectNode(nodeId);
                setActiveView('studio');
              }}
              onRunBuildTest={session.runBuildTest}
              onMergeWorktree={session.mergeNodeWorktree}
            />
          </div>
        )}

        {activeView === 'topology' && (
          <TopologyView
            snapshot={state.tree}
            selectedNodeId={state.selectedNodeId}
            thoughts={state.thoughts}
            orders={state.orders}
            onSelectNode={session.selectNode}
            onJumpToStudio={(nodeId) => {
              session.selectNode(nodeId);
              setActiveView('studio');
            }}
            onOpenPopup={(node) => {
              if (state.activeWorkspaceId) {
                void openQuickPopupWindow(state.activeWorkspaceId, node.id, node.rel_dir || null);
              }
            }}
          />
        )}

        {activeView === 'war-room' && (
          <WarRoomView
            triage={triage}
            onJumpToStudio={(nodeId) => {
              session.selectNode(nodeId);
              setActiveView('studio');
            }}
            onRuleAndNotifyBoth={session.ruleConflictAndNotifyBoth}
            onApproveWaiverFromConflict={session.approveWaiverFromConflict}
            onTrackInWatchlist={session.trackInWatchlist}
            onApproveDelete={session.approveDelete}
            onRejectDelete={session.rejectDelete}
            onApproveWaiver={session.approveWaiver}
            onRejectWaiver={session.rejectWaiver}
            onError={session.reportError}
          />
        )}
      </div>

      {contextMenu && (
        <TreeContextMenu
          x={contextMenu.x}
          y={contextMenu.y}
          target={contextMenu.target}
          onSelectCommand={handleContextCommand}
          onClose={() => setContextMenu(null)}
        />
      )}

      {modal && (
        <NodeActionModal
          modal={modal}
          onClose={() => setModal(null)}
          onCreateSubdir={session.createSubdir}
          onDesignateMode={session.designateMode}
          onPromoteLeaf={session.promoteLeaf}
          onSwitchAgent={session.switchAgent}
          onHandoff={session.handoffNode}
          onRequestDelete={session.requestDelete}
          onSendPttTranscript={session.sendPttTranscript}
        />
      )}
    </div>
  );
}

function GovernanceBanner({ session }: { readonly session: WorkstationSession }) {
  const tree = session.state.tree;
  if (!tree) return null;
  return (
    <>
      {tree.topology_error && (
        <div className="connection-banner offline">
          <span>{tree.topology_error}</span>
        </div>
      )}
      {tree.disk_config_pending && (
        <div className="connection-banner preview">
          <span>{tree.disk_config_pending}</span>
          <button type="button" className="btn sm" onClick={() => void session.applyDiskGovernance()}>
            {t('Apply')}
          </button>
        </div>
      )}
    </>
  );
}

function NoticeBanner({ session }: { readonly session: WorkstationSession }) {
  const notice = session.state.lastNotice;
  if (!notice) return null;
  return (
    <div className={`connection-banner ${notice.kind === 'error' ? 'offline' : 'preview'}`}>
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
