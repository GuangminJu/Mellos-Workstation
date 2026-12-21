import { useRef, useState } from 'react';
import type { WorkstationSession } from '../app/workstationSessionTypes';
import type { NodeId } from '../domain/identifiers';
import { involvesUnit } from '../domain/message';
import { findUnit } from '../domain/tree';
import { t } from '../i18n/translate';
import type { AppLaunchRoute } from '../rules/launchMode';
import {
  INITIAL_WORKSTATION_STATE,
  patchUnit,
  selectUnit,
  setEmergencyBrake,
  showCharter,
  showMessages,
  showTree,
  withNotice,
  type WorkstationState,
} from '../state/workstationState';
import { createPreviewWorkstationData, type PreviewWorkstationData } from './previewWorkstationData';

/** Selects `nodeId` and answers for it what the daemon would: its messages and its charter. */
function selectPreviewUnit(
  state: WorkstationState,
  data: PreviewWorkstationData,
  nodeId: NodeId,
): WorkstationState {
  const selected = selectUnit(state, nodeId);
  const withMessages = showMessages(
    selected,
    nodeId,
    data.messages.filter((message) => involvesUnit(message, nodeId)),
  );
  return showCharter(withMessages, {
    node_id: nodeId,
    charter_md: data.charters.get(nodeId) ?? null,
    instructions_md: data.instructions.get(nodeId) ?? null,
  });
}

export function usePreviewWorkstationSession(route: AppLaunchRoute): WorkstationSession {
  const dataRef = useRef<PreviewWorkstationData | null>(null);
  dataRef.current ??= createPreviewWorkstationData(Date.now());
  const data = dataRef.current;
  const workspaceId = data.tree.workspace.id;

  const [state, setState] = useState<WorkstationState>(() => {
    const opened = showTree(
      {
        ...INITIAL_WORKSTATION_STATE,
        connectionPhase: 'preview',
        workspaces: [data.tree.workspace],
        activeWorkspaceId: workspaceId,
      },
      data.tree,
    );
    const requested = route.kind === 'popup' ? route.nodeId : route.initialNodeId;
    const initial = findUnit(data.tree, requested)?.id ?? data.initialNodeId;
    return selectPreviewUnit(opened, data, initial);
  });

  return {
    state,
    client: null,
    previewTranscripts: data.transcripts,
    retryConnection: () => {},
    selectWorkspace: () => {},

    selectNode(nodeId) {
      setState((prev) => selectPreviewUnit(prev, data, nodeId));
    },

    toggleEmergencyBrake() {
      setState((prev) =>
        setEmergencyBrake(prev, workspaceId, !prev.tree?.workspace.emergency_brake_active, null),
      );
    },

    wakeNode(nodeId) {
      setState((prev) => patchUnit(prev, nodeId, { runtime_state: 'Working' }));
    },

    confirmTerminalReady(nodeId) {
      setState((prev) =>
        patchUnit(prev, nodeId, { awaiting_boss_key: false, queued_terminal_messages: 0 }),
      );
    },

    async saveScreenshot() {
      setState((prev) => withNotice(prev, 'info', t('This is the preview: nothing is sent to a daemon.')));
      return null;
    },

    async createUnit() {
      setState((prev) => withNotice(prev, 'info', t('This is the preview: nothing is sent to a daemon.')));
      return true;
    },

    setUnitAgent() {
      setState((prev) => withNotice(prev, 'info', t('This is the preview: nothing is sent to a daemon.')));
    },

    setUnitCodexAppListing() {
      setState((prev) => withNotice(prev, 'info', t('This is the preview: nothing is sent to a daemon.')));
    },

    async saveCharter(node, charterMd) {
      setState((prev) =>
        showCharter(prev, {
          node_id: node.id,
          charter_md: charterMd.trim() ? charterMd : null,
          instructions_md: prev.selectedCharter?.instructions_md ?? null,
        }),
      );
      return true;
    },

    async saveInstructions(node, instructionsMd) {
      setState((prev) =>
        showCharter(prev, {
          node_id: node.id,
          charter_md: prev.selectedCharter?.charter_md ?? null,
          instructions_md: instructionsMd.trim() ? instructionsMd : null,
        }),
      );
      return true;
    },

    reportError: (text) => setState((prev) => withNotice(prev, 'error', text)),
    clearNotice: () => setState((prev) => ({ ...prev, lastNotice: null })),
  };
}
