import type { DirectoryDeleteApproval, Thought, Waiver } from '../domain/governance';
import type { IsoTimestamp, NodeId } from '../domain/identifiers';
import type { MetricsBundle } from '../domain/telemetry';
import type { DependencyEdge, NodeDiffGateSnapshot, TreeNode } from '../domain/topology';
import { t } from '../i18n/translate';

export type TriageCategory =
  | 'red_alert'
  | 'yellow_review'
  | 'delete_approval'
  | 'waiver'
  | 'gate_alarm'
  | 'needs_approval';

export type TriageSeverity = 'critical' | 'high' | 'normal';

export type TriageItem =
  | {
      readonly key: string;
      readonly category: 'red_alert';
      readonly severity: 'critical';
      readonly nodeId: NodeId;
      readonly nodeDisplayName: string;
      readonly title: string;
      readonly summary: string;
      readonly createdAt: IsoTimestamp;
      readonly thought: Thought;
    }
  | {
      readonly key: string;
      readonly category: 'yellow_review';
      readonly severity: 'high';
      readonly nodeId: NodeId;
      readonly nodeDisplayName: string;
      readonly title: string;
      readonly summary: string;
      readonly createdAt: IsoTimestamp;
      readonly thought: Thought;
    }
  | {
      readonly key: string;
      readonly category: 'delete_approval';
      readonly severity: 'critical';
      readonly nodeId: NodeId;
      readonly nodeDisplayName: string;
      readonly title: string;
      readonly summary: string;
      readonly createdAt: IsoTimestamp;
      readonly approval: DirectoryDeleteApproval;
    }
  | {
      readonly key: string;
      readonly category: 'waiver';
      readonly severity: 'critical' | 'high';
      readonly nodeId: NodeId;
      readonly nodeDisplayName: string;
      readonly title: string;
      readonly summary: string;
      readonly createdAt: IsoTimestamp;
      readonly waiver: Waiver;
    }
  | {
      readonly key: string;
      readonly category: 'gate_alarm';
      readonly severity: 'critical';
      readonly nodeId: NodeId;
      readonly nodeDisplayName: string;
      readonly title: string;
      readonly summary: string;
      readonly createdAt: IsoTimestamp | null;
      readonly violations: readonly string[];
      readonly sandboxViolations: readonly string[];
    }
  | {
      readonly key: string;
      readonly category: 'needs_approval';
      readonly severity: 'high';
      readonly nodeId: NodeId;
      readonly nodeDisplayName: string;
      readonly title: string;
      readonly summary: string;
      readonly createdAt: IsoTimestamp | null;
      readonly node: TreeNode;
    };

export interface TriageSummary {
  readonly items: readonly TriageItem[];
  readonly totalPendingCount: number;
  readonly totalOpenCount: number;
  readonly countsByCategory: Readonly<Record<TriageCategory, number>>;
}

function severityRank(severity: TriageSeverity): number {
  switch (severity) {
    case 'critical':
      return 3;
    case 'high':
      return 2;
    case 'normal':
      return 1;
  }
}

function categoryPriority(category: TriageCategory): number {
  switch (category) {
    case 'red_alert':
      return 6;
    case 'delete_approval':
      return 5;
    case 'gate_alarm':
      return 4;
    case 'waiver':
      return 3;
    case 'needs_approval':
      return 2;
    case 'yellow_review':
      return 1;
  }
}

export function deriveTriageQueue(input: {
  readonly nodes: readonly TreeNode[];
  readonly thoughts: readonly Thought[];
  readonly deleteApprovals: readonly DirectoryDeleteApproval[];
  readonly waivers: readonly Waiver[];
  readonly dependencyEdges: readonly DependencyEdge[];
  readonly diffGatesByNode: ReadonlyMap<NodeId, NodeDiffGateSnapshot>;
  readonly metrics: MetricsBundle | null;
}): TriageSummary {
  const nodeNameMap = new Map<NodeId, string>();
  for (const node of input.nodes) {
    nodeNameMap.set(node.id, node.display_name);
  }

  const items: TriageItem[] = [];
  const redNodeIds = new Set<NodeId>();
  const fallbackTimestamp: IsoTimestamp | null = input.metrics?.captured_at ?? null;

  for (const thought of input.thoughts) {
    if (thought.status === 'resolved') continue;
    if (thought.level === 'red') {
      redNodeIds.add(thought.node_id);
      items.push({
        key: `thought:${thought.id}`,
        category: 'red_alert',
        severity: 'critical',
        nodeId: thought.node_id,
        nodeDisplayName: thought.node_display_name,
        title: thought.conflict_context
          ? t('Conflict: {title}', { title: thought.conflict_context.work_order_title })
          : t('Red Alert · {category}', { category: thought.category.replace(/_/g, ' ') }),
        summary: thought.summary,
        createdAt: thought.updated_at,
        thought,
      });
    } else if (thought.level === 'yellow' && thought.status === 'open') {
      items.push({
        key: `thought:${thought.id}`,
        category: 'yellow_review',
        severity: 'high',
        nodeId: thought.node_id,
        nodeDisplayName: thought.node_display_name,
        title: t('Yellow Review · {category}', { category: thought.category.replace(/_/g, ' ') }),
        summary: thought.summary,
        createdAt: thought.updated_at,
        thought,
      });
    }
  }

  for (const approval of input.deleteApprovals) {
    if (approval.status !== 'pending_boss') continue;
    items.push({
      key: `delete:${approval.id}`,
      category: 'delete_approval',
      severity: 'critical',
      nodeId: approval.target_node_id ?? approval.requested_by_node,
      nodeDisplayName:
        nodeNameMap.get(approval.target_node_id ?? approval.requested_by_node) ??
        approval.target_rel_path,
      title: t('Delete Directory: {path}', { path: approval.target_rel_path }),
      summary: approval.is_managed
        ? t('{count} files (managed node) — {reason}', {
            count: approval.file_count,
            reason: approval.reason,
          })
        : t('{count} files (non-empty dir) — {reason}', {
            count: approval.file_count,
            reason: approval.reason,
          }),
      createdAt: approval.created_at,
      approval,
    });
  }

  for (const waiver of input.waivers) {
    if (waiver.status !== 'pending_boss' && waiver.status !== 'expired') continue;
    items.push({
      key: `waiver:${waiver.id}`,
      category: 'waiver',
      severity: waiver.status === 'expired' ? 'critical' : 'high',
      nodeId: waiver.node_id,
      nodeDisplayName: nodeNameMap.get(waiver.node_id) ?? waiver.node_id,
      title:
        waiver.status === 'expired'
          ? t('Expired Waiver: {rule}', { rule: waiver.rule })
          : t('Waiver Request: {rule}', { rule: waiver.rule }),
      summary: waiver.reason,
      createdAt: waiver.created_at,
      waiver,
    });
  }

  const gateNodesAdded = new Set<NodeId>();
  for (const [nodeId, diffGate] of input.diffGatesByNode.entries()) {
    if (!diffGate.scope_gate_passed || diffGate.sandbox_violations.length > 0) {
      gateNodesAdded.add(nodeId);
      items.push({
        key: `gate:${nodeId}`,
        category: 'gate_alarm',
        severity: 'critical',
        nodeId,
        nodeDisplayName: nodeNameMap.get(nodeId) ?? nodeId,
        title:
          diffGate.sandbox_violations.length > 0
            ? t('Sandbox Isolation Violation')
            : t('Scope Gate Violation'),
        summary:
          diffGate.sandbox_violations[0] ??
          diffGate.violations[0] ??
          t('Modified files outside owned directory boundary'),
        createdAt: fallbackTimestamp,
        violations: diffGate.violations,
        sandboxViolations: diffGate.sandbox_violations,
      });
    }
  }

  for (const edge of input.dependencyEdges) {
    if (!edge.illegal || gateNodesAdded.has(edge.from_node)) continue;
    gateNodesAdded.add(edge.from_node);
    items.push({
      key: `edge:${edge.from_node}->${edge.to_node}`,
      category: 'gate_alarm',
      severity: 'critical',
      nodeId: edge.from_node,
      nodeDisplayName: nodeNameMap.get(edge.from_node) ?? edge.from_node,
      title: t('Illegal Dependency -> {node}', {
        node: nodeNameMap.get(edge.to_node) ?? edge.to_node,
      }),
      summary:
        edge.reason ??
        t('Unauthorized reference from {from} to {to}', {
          from: edge.from_node,
          to: edge.to_node,
        }),
      createdAt: fallbackTimestamp,
      violations: [edge.reason ?? `${edge.from_node} -> ${edge.to_node}`],
      sandboxViolations: [],
    });
  }

  for (const node of input.nodes) {
    if (
      (node.runtime_state === 'NeedsApproval' || node.runtime_state === 'PausedForBoss') &&
      !redNodeIds.has(node.id)
    ) {
      items.push({
        key: `session:${node.id}`,
        category: 'needs_approval',
        severity: 'high',
        nodeId: node.id,
        nodeDisplayName: node.display_name,
        title: `${node.display_name} · ${node.runtime_state}`,
        summary:
          node.gate_state.kind === 'soft_paused'
            ? node.gate_state.reason
            : t('Agent session is waiting for BOSS review or confirmation.'),
        createdAt: fallbackTimestamp,
        node,
      });
    }
  }

  items.sort((a, b) => {
    const sevDiff = severityRank(b.severity) - severityRank(a.severity);
    if (sevDiff !== 0) return sevDiff;
    const catDiff = categoryPriority(b.category) - categoryPriority(a.category);
    if (catDiff !== 0) return catDiff;
    return (b.createdAt ?? '').localeCompare(a.createdAt ?? '');
  });

  const countsByCategory: Record<TriageCategory, number> = {
    red_alert: 0,
    yellow_review: 0,
    delete_approval: 0,
    waiver: 0,
    gate_alarm: 0,
    needs_approval: 0,
  };

  for (const item of items) {
    countsByCategory[item.category] += 1;
  }

  const totalPendingCount = items.filter((item) => item.category !== 'yellow_review').length;

  return {
    items,
    totalPendingCount,
    totalOpenCount: items.length,
    countsByCategory,
  };
}
