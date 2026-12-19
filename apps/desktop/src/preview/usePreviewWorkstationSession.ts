import { useRef, useState } from 'react';
import type { WorkstationSession } from '../app/workstationSessionTypes';
import { parseIsoTimestamp, type NodeId } from '../domain/identifiers';
import type { AppLaunchRoute } from '../rules/launchMode';
import type { WorkstationState } from '../state/workstationState';
import { createPreviewWorkstationBundle } from './previewWorkstationData';

export function usePreviewWorkstationSession(route: AppLaunchRoute): WorkstationSession {
  const bundleRef = useRef(createPreviewWorkstationBundle());
  const [state, setState] = useState<WorkstationState>(() => {
    const base = bundleRef.current.state;
    const initialNode =
      route.kind === 'popup' ? route.nodeId : route.initialNodeId ?? base.selectedNodeId;
    return { ...base, selectedNodeId: initialNode };
  });

  return {
    state,
    client: null,
    previewTranscripts: bundleRef.current.transcripts,
    retryConnection: () => {},

    async selectWorkspace(workspaceId) {
      setState((prev) => ({ ...prev, activeWorkspaceId: workspaceId }));
    },

    selectNode(nodeId: NodeId) {
      setState((prev) => {
        const node = prev.tree?.nodes.find((n) => n.id === nodeId);
        const parentId = node?.parent_id ?? prev.splitSecondaryNodeId;
        return {
          ...prev,
          selectedNodeId: nodeId,
          splitSecondaryNodeId: parentId && parentId !== nodeId ? parentId : prev.splitSecondaryNodeId,
        };
      });
    },

    toggleSplitTerminal() {
      setState((prev) => {
        if (prev.splitSecondaryNodeId) {
          return { ...prev, splitSecondaryNodeId: null };
        }
        const selected = prev.tree?.nodes.find((n) => n.id === prev.selectedNodeId);
        const fallback =
          selected?.parent_id ??
          prev.tree?.nodes.find((n) => n.id !== prev.selectedNodeId)?.id ??
          null;
        return { ...prev, splitSecondaryNodeId: fallback };
      });
    },

    async setBossFamiliarity(percent) {
      setState((prev) => ({
        ...prev,
        workspaces: prev.workspaces.map((w) =>
          w.id === prev.activeWorkspaceId ? { ...w, boss_familiarity: percent } : w,
        ),
        tree: prev.tree
          ? { ...prev.tree, workspace: { ...prev.tree.workspace, boss_familiarity: percent } }
          : null,
      }));
    },

    async setParticipationMode(mode) {
      setState((prev) => ({
        ...prev,
        workspaces: prev.workspaces.map((w) =>
          w.id === prev.activeWorkspaceId ? { ...w, participation_mode: mode } : w,
        ),
        tree: prev.tree
          ? { ...prev.tree, workspace: { ...prev.tree.workspace, participation_mode: mode } }
          : null,
      }));
    },

    async setVoicePolicy(policy) {
      setState((prev) => {
        if (!prev.tree) return prev;
        const updated = {
          ...prev.tree.workspace.voice_config,
          enabled: policy !== 'muted',
          announce_policy: policy,
        };
        return {
          ...prev,
          tree: { ...prev.tree, workspace: { ...prev.tree.workspace, voice_config: updated } },
        };
      });
    },

    async applyDiskGovernance() {
      setState((prev) => (prev.tree ? { ...prev, tree: { ...prev.tree, disk_config_pending: null } } : prev));
    },

    async toggleEmergencyBrake() {
      setState((prev) => {
        if (!prev.tree) return prev;
        const nextActive = !prev.tree.workspace.emergency_brake_active;
        const reason = nextActive ? 'Engaged by BOSS from Top Command Bar' : null;
        return {
          ...prev,
          tree: {
            ...prev.tree,
            workspace: {
              ...prev.tree.workspace,
              emergency_brake_active: nextActive,
              emergency_brake_reason: reason,
            },
          },
        };
      });
    },

    async wakeNode(nodeId) {
      setState((prev) => ({
        ...prev,
        tree: prev.tree
          ? {
              ...prev.tree,
              nodes: prev.tree.nodes.map((node) =>
                node.id === nodeId ? { ...node, runtime_state: 'Working' } : node,
              ),
            }
          : null,
        lastNotice: { kind: 'info', text: `Woke ${nodeId} session (cold-start git diff injected).` },
      }));
    },

    async confirmTerminalReady(nodeId) {
      setState((prev) => ({
        ...prev,
        tree: prev.tree
          ? {
              ...prev.tree,
              nodes: prev.tree.nodes.map((node) =>
                node.id === nodeId
                  ? { ...node, awaiting_boss_key: false, queued_terminal_messages: 0 }
                  : node,
              ),
            }
          : null,
        lastNotice: { kind: 'info', text: `Confirmed terminal ready for ${nodeId}.` },
      }));
    },

    async mergeNodeWorktree(nodeId) {
      setState((prev) => ({
        ...prev,
        lastNotice: {
          kind: 'info',
          text: `Merged isolated worktree for ${nodeId} into main branch (preview).`,
        },
      }));
    },

    async ruleConflictAndNotifyBoth(thought, rulingText) {
      setState((prev) => ({
        ...prev,
        thoughts: prev.thoughts.map((t) =>
          t.id === thought.id
            ? { ...t, status: 'resolved', boss_reply: rulingText, resolution: rulingText }
            : t,
        ),
        tree: prev.tree
          ? {
              ...prev.tree,
              nodes: prev.tree.nodes.map((n) =>
                n.id === thought.node_id
                  ? {
                      ...n,
                      own_pulse: 'green',
                      effective_pulse: 'green',
                      runtime_state: 'Working',
                      gate_state: { kind: 'open' },
                    }
                  : n,
              ),
            }
          : null,
        lastNotice: {
          kind: 'info',
          text: `BOSS ruling delivered to ${thought.node_display_name} and CC'd to parent.`,
        },
      }));
      return true;
    },

    async approveWaiverFromConflict(thought, rulingText) {
      setState((prev) => ({
        ...prev,
        thoughts: prev.thoughts.map((t) =>
          t.id === thought.id ? { ...t, status: 'resolved', resolution: rulingText } : t,
        ),
        lastNotice: {
          kind: 'info',
          text: `Temporary 7-day BOSS waiver granted for ${thought.node_display_name}.`,
        },
      }));
      return true;
    },

    async trackInWatchlist(thought, note) {
      setState((prev) => ({
        ...prev,
        thoughts: prev.thoughts.map((t) =>
          t.id === thought.id ? { ...t, status: 'watchlist', resolution: note } : t,
        ),
        lastNotice: { kind: 'info', text: `Moved ${thought.id} to non-blocking Watchlist.` },
      }));
    },

    async sendBossMessage(node, _message, screenshots) {
      setState((prev) => ({
        ...prev,
        lastNotice: {
          kind: 'info',
          text: `Delivered [WHO: BOSS] directive to ${node.display_name}${screenshots.length > 0 ? ` (+${screenshots.length} screenshot)` : ''}.`,
        },
      }));
      return true;
    },

    async createSubdir(payload) {
      setState((prev) => ({
        ...prev,
        lastNotice: {
          kind: 'info',
          text: `Created managed subdir "${payload.name}" (${payload.modeConfig.mode}).`,
        },
      }));
    },

    async designateMode(payload) {
      setState((prev) => ({
        ...prev,
        lastNotice: { kind: 'info', text: `Designated ${payload.relDir} as ${payload.modeConfig.mode}.` },
      }));
    },

    async promoteLeaf(payload) {
      setState((prev) => ({
        ...prev,
        lastNotice: { kind: 'info', text: `Promoted ${payload.nodeId} to Manager atomically.` },
      }));
    },

    async switchAgent(payload) {
      setState((prev) => ({
        ...prev,
        tree: prev.tree
          ? {
              ...prev.tree,
              nodes: prev.tree.nodes.map((node) =>
                node.id === payload.nodeId ? { ...node, agent: payload.targetAgent } : node,
              ),
            }
          : null,
        lastNotice: {
          kind: 'info',
          text: `Hot-swapped ${payload.nodeId} to ${payload.targetAgent} with HANDOFF.md.`,
        },
      }));
    },

    async handoffNode(payload) {
      setState((prev) => ({
        ...prev,
        lastNotice: { kind: 'info', text: `Graceful Handoff completed for ${payload.nodeId}.` },
      }));
    },

    async toggleWatchVoice(node) {
      setState((prev) => ({
        ...prev,
        tree: prev.tree
          ? {
              ...prev.tree,
              nodes: prev.tree.nodes.map((n) =>
                n.id === node.id ? { ...n, watch_voice: !n.watch_voice } : n,
              ),
            }
          : null,
      }));
    },

    async requestDelete(payload) {
      setState((prev) => ({
        ...prev,
        lastNotice: {
          kind: 'info',
          text: `Delete request for ${payload.targetRelPath} queued for BOSS approval in War Room.`,
        },
      }));
    },

    async approveDelete(approval) {
      setState((prev) => ({
        ...prev,
        deleteApprovals: prev.deleteApprovals.map((a) =>
          a.id === approval.id ? { ...a, status: 'approved' } : a,
        ),
        lastNotice: { kind: 'info', text: `Approved deletion of ${approval.target_rel_path}.` },
      }));
    },

    async rejectDelete(approval) {
      setState((prev) => ({
        ...prev,
        deleteApprovals: prev.deleteApprovals.map((a) =>
          a.id === approval.id ? { ...a, status: 'rejected' } : a,
        ),
        lastNotice: { kind: 'info', text: `Rejected deletion of ${approval.target_rel_path}.` },
      }));
    },

    async approveWaiver(waiver) {
      const nowIso = parseIsoTimestamp(new Date().toISOString());
      setState((prev) => ({
        ...prev,
        waivers: prev.waivers.map((w) =>
          w.id === waiver.id
            ? { ...w, status: 'approved', approved_by_boss_at: nowIso.ok ? nowIso.value : null }
            : w,
        ),
        lastNotice: { kind: 'info', text: `Approved waiver ${waiver.id}.` },
      }));
    },

    async rejectWaiver(waiver) {
      setState((prev) => ({
        ...prev,
        waivers: prev.waivers.map((w) => (w.id === waiver.id ? { ...w, status: 'rejected' } : w)),
        lastNotice: { kind: 'info', text: `Rejected waiver ${waiver.id}.` },
      }));
    },

    async runBuildTest(nodeId) {
      setState((prev) => ({
        ...prev,
        lastNotice: { kind: 'info', text: `Queued singleflight build & test for ${nodeId}.` },
      }));
    },

    async sendPttTranscript(transcript) {
      setState((prev) => ({
        ...prev,
        lastNotice: {
          kind: 'info',
          text: `[WHO: BOSS | VoiceCommand] Routed to ${prev.selectedNodeId ?? 'root'}: "${transcript}"`,
        },
      }));
    },

    reportError: (text) => setState((prev) => ({ ...prev, lastNotice: { kind: 'error', text } })),
    clearNotice: () => setState((prev) => ({ ...prev, lastNotice: null })),
  };
}
