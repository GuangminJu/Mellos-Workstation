import { useState } from 'react';
import {
  AlertOctagon,
  AlertTriangle,
  BookOpen,
  CheckCircle2,
  ClipboardList,
  GitCommitHorizontal,
  Link2,
  MessageSquareText,
  PanelRightClose,
  PanelRightOpen,
  Play,
  ShieldAlert,
  ShieldCheck,
} from 'lucide-react';
import type {
  Thought,
  ThoughtLevel,
  TimelineEntry,
  WorkOrder,
  WorkOrderGroupSummary,
} from '../domain/governance';
import type { NodeId } from '../domain/identifiers';
import type { BuildRunResult, NodeMetricsSnapshot } from '../domain/telemetry';
import type { NodeCharterBundle, NodeDiffGateSnapshot, TreeNode } from '../domain/topology';
import { t } from '../i18n/translate';

export type RightTabKind = 'thoughts' | 'charter' | 'orders' | 'diff';

export interface RightInspectorPanelProps {
  readonly collapsed: boolean;
  readonly activeTab: RightTabKind;
  readonly mainBranch: string;
  readonly selectedNode: TreeNode | null;
  readonly thoughts: readonly Thought[];
  readonly orders: readonly WorkOrder[];
  readonly orderGroups: readonly WorkOrderGroupSummary[];
  readonly timeline: readonly TimelineEntry[];
  readonly charter: NodeCharterBundle | null;
  readonly diffGate: NodeDiffGateSnapshot | null;
  readonly nodeMetrics: NodeMetricsSnapshot | null;
  readonly latestBuildRun: BuildRunResult | null;
  readonly onToggleCollapsed: () => void;
  readonly onSelectTab: (tab: RightTabKind) => void;
  readonly onJumpToNode: (nodeId: NodeId) => void;
  readonly onRunBuildTest: (nodeId: NodeId) => Promise<void>;
  readonly onMergeWorktree: (nodeId: NodeId) => Promise<void>;
}

function levelMarker(level: ThoughtLevel): string {
  switch (level) {
    case 'red':
      return '🔴';
    case 'yellow':
      return '🟡';
    case 'note':
      return '💭';
  }
}

function formatShortTime(iso: string): string {
  const match = iso.match(/T(\d{2}:\d{2})/);
  return match?.[1] ?? iso;
}

export function RightInspectorPanel(props: RightInspectorPanelProps) {
  const {
    collapsed,
    activeTab,
    mainBranch,
    selectedNode,
    thoughts,
    orders,
    orderGroups,
    timeline,
    charter,
    diffGate,
    nodeMetrics,
    latestBuildRun,
    onToggleCollapsed,
    onSelectTab,
    onJumpToNode,
    onRunBuildTest,
    onMergeWorktree,
  } = props;

  const [thoughtFilter, setThoughtFilter] = useState<'all' | ThoughtLevel>('all');
  const [runningBuild, setRunningBuild] = useState(false);
  const [mergingWorktree, setMergingWorktree] = useState(false);

  if (collapsed) {
    return (
      <aside className="studio-right-pane collapsed" aria-label={t('Collapsed inspector rail')}>
        <div
          style={{
            display: 'flex',
            flexDirection: 'column',
            alignItems: 'center',
            gap: 10,
            paddingTop: 8,
          }}
        >
          <button
            type="button"
            className="btn icon-only"
            title={t('Expand Inspector Panel')}
            onClick={onToggleCollapsed}
          >
            <PanelRightOpen size={14} />
          </button>
          {(
            [
              { tab: 'thoughts', icon: <MessageSquareText size={14} />, title: 'Thoughts' },
              { tab: 'charter', icon: <BookOpen size={14} />, title: 'Charter & Decisions' },
              { tab: 'orders', icon: <ClipboardList size={14} />, title: 'Work Orders' },
              { tab: 'diff', icon: <ShieldCheck size={14} />, title: 'Diff & Gate' },
            ] as const
          ).map((item) => (
            <button
              key={item.tab}
              type="button"
              className={`btn icon-only ${activeTab === item.tab ? 'primary' : ''}`}
              title={t(item.title)}
              onClick={() => {
                onSelectTab(item.tab);
                onToggleCollapsed();
              }}
            >
              {item.icon}
            </button>
          ))}
        </div>
      </aside>
    );
  }

  const filteredThoughts = thoughts.filter((thought) =>
    thoughtFilter === 'all' ? true : thought.level === thoughtFilter,
  );

  const relevantOrders = selectedNode
    ? orders.filter(
        (order) => order.from_node === selectedNode.id || order.to_node === selectedNode.id,
      )
    : orders;
  const displayedOrders = relevantOrders.length > 0 ? relevantOrders : orders;

  const groupMap = new Map(orderGroups.map((group) => [group.group_id, group]));

  async function triggerBuild() {
    if (!selectedNode) return;
    setRunningBuild(true);
    try {
      await onRunBuildTest(selectedNode.id);
    } finally {
      setRunningBuild(false);
    }
  }

  async function triggerMergeWorktree() {
    if (!selectedNode) return;
    setMergingWorktree(true);
    try {
      await onMergeWorktree(selectedNode.id);
    } finally {
      setMergingWorktree(false);
    }
  }

  return (
    <aside className="studio-right-pane" aria-label={t('Studio Inspector Panel')}>
      <div className="pane-header">
        <span className="pane-title">{t('Studio Telemetry')}</span>
        <button
          type="button"
          className="btn icon-only sm"
          title={t('Collapse Inspector')}
          onClick={onToggleCollapsed}
        >
          <PanelRightClose size={13} />
        </button>
      </div>

      <div className="tab-bar" role="tablist">
        <button
          type="button"
          role="tab"
          aria-selected={activeTab === 'thoughts'}
          className={`tab-btn ${activeTab === 'thoughts' ? 'active' : ''}`}
          onClick={() => onSelectTab('thoughts')}
        >
          {t('Thoughts')}
        </button>
        <button
          type="button"
          role="tab"
          aria-selected={activeTab === 'charter'}
          className={`tab-btn ${activeTab === 'charter' ? 'active' : ''}`}
          onClick={() => onSelectTab('charter')}
        >
          {t('Charter')}
        </button>
        <button
          type="button"
          role="tab"
          aria-selected={activeTab === 'orders'}
          className={`tab-btn ${activeTab === 'orders' ? 'active' : ''}`}
          onClick={() => onSelectTab('orders')}
        >
          {t('Orders')}
        </button>
        <button
          type="button"
          role="tab"
          aria-selected={activeTab === 'diff'}
          className={`tab-btn ${activeTab === 'diff' ? 'active' : ''}`}
          onClick={() => onSelectTab('diff')}
        >
          {t('Diff & Gate')}
        </button>
      </div>

      <div className="pane-scroll">
        {activeTab === 'thoughts' && (
          <div className="card-stack">
            <div style={{ display: 'flex', alignItems: 'center', gap: 5 }}>
              {(['all', 'red', 'yellow', 'note'] as const).map((level) => (
                <button
                  key={level}
                  type="button"
                  className={`btn sm ${thoughtFilter === level ? 'primary' : ''}`}
                  onClick={() => setThoughtFilter(level)}
                >
                  {level === 'all' ? t('All') : `${levelMarker(level)} ${t(level)}`}
                </button>
              ))}
            </div>

            {filteredThoughts.length === 0 ? (
              <div className="empty-state">{t('No thoughts in this filter.')}</div>
            ) : (
              filteredThoughts.map((thought) => (
                <article
                  key={thought.id}
                  className={`studio-card clickable ${thought.level}`}
                  onClick={() => onJumpToNode(thought.node_id)}
                >
                  <div
                    style={{
                      display: 'flex',
                      alignItems: 'center',
                      justifyContent: 'space-between',
                      gap: 6,
                    }}
                  >
                    <span style={{ fontWeight: 600, fontSize: 12 }}>
                      {levelMarker(thought.level)} {thought.node_display_name}
                    </span>
                    <div style={{ display: 'flex', alignItems: 'center', gap: 5 }}>
                      <span className="pill slate" style={{ height: 18, fontSize: 10 }}>
                        {thought.status}
                      </span>
                      <span className="mono" style={{ fontSize: 10.5, color: 'var(--text-muted)' }}>
                        {formatShortTime(thought.updated_at)}
                      </span>
                    </div>
                  </div>
                  <div style={{ fontSize: 12.4, color: 'var(--text-primary)', lineHeight: 1.4 }}>
                    {thought.summary}
                  </div>
                  <div className="evidence-list">
                    <span className="evidence-tag">{thought.category}</span>
                    {thought.evidence.slice(0, 2).map((ev) => (
                      <span key={ev} className="evidence-tag">
                        {ev}
                      </span>
                    ))}
                  </div>
                </article>
              ))
            )}
          </div>
        )}

        {activeTab === 'charter' && (
          <div className="card-stack">
            <div className="studio-card">
              <div className="pane-title">{t('Effective Standards')}</div>
              <pre
                className="mono"
                style={{
                  margin: 0,
                  whiteSpace: 'pre-wrap',
                  fontSize: 11.5,
                  color: 'var(--text-secondary)',
                  lineHeight: 1.45,
                }}
              >
                {charter?.standards_md ?? t('Select a node to inspect compiled STANDARDS.md.')}
              </pre>
            </div>

            {charter && charter.charter_chain.length > 0 && (
              <div className="studio-card">
                <div className="pane-title">{t('Inherited Node Charter Chain')}</div>
                {charter.charter_chain.map((entry) => (
                  <div
                    key={entry.node_id}
                    style={{
                      paddingTop: 6,
                      borderTop: '1px solid var(--border-subtle)',
                      display: 'flex',
                      flexDirection: 'column',
                      gap: 4,
                    }}
                  >
                    <span className="mono" style={{ fontSize: 11, color: '#7dd3fc' }}>
                      {entry.node_id}
                    </span>
                    <pre
                      className="mono"
                      style={{
                        margin: 0,
                        whiteSpace: 'pre-wrap',
                        fontSize: 11.5,
                        color: 'var(--text-secondary)',
                      }}
                    >
                      {entry.charter_md}
                    </pre>
                  </div>
                ))}
              </div>
            )}

            {charter?.handoff_md && (
              <div className="studio-card" style={{ borderColor: 'var(--accent-violet-border)' }}>
                <div className="pane-title" style={{ color: '#d8b4fe' }}>
                  {t('Active HANDOFF.md (≤10 lines)')}
                </div>
                <pre
                  className="mono"
                  style={{
                    margin: 0,
                    whiteSpace: 'pre-wrap',
                    fontSize: 11.5,
                    color: 'var(--text-secondary)',
                  }}
                >
                  {charter.handoff_md}
                </pre>
              </div>
            )}

            <div className="studio-card">
              <div className="pane-title">{t('Decision Causal Timeline')}</div>
              {timeline.length === 0 ? (
                <div style={{ color: 'var(--text-muted)', fontSize: 12 }}>
                  {t('No causal decisions recorded yet.')}
                </div>
              ) : (
                <div className="timeline-rail" style={{ marginTop: 6 }}>
                  {timeline.map((entry) => (
                    <div key={entry.id} className="timeline-entry">
                      <span
                        className={`timeline-node ${
                          entry.kind === 'thought_raised'
                            ? 'red'
                            : entry.kind === 'commit_landed'
                              ? 'green'
                              : 'yellow'
                        }`}
                      />
                      <div
                        style={{
                          display: 'flex',
                          alignItems: 'center',
                          justifyContent: 'space-between',
                          gap: 6,
                        }}
                      >
                        <span style={{ fontSize: 11, fontWeight: 600, color: 'var(--text-primary)' }}>
                          {entry.kind.replace(/_/g, ' ')}
                        </span>
                        <span className="mono" style={{ fontSize: 10.5, color: 'var(--text-muted)' }}>
                          {formatShortTime(entry.created_at)}
                        </span>
                      </div>
                      <div style={{ fontSize: 12, color: 'var(--text-secondary)', marginTop: 2 }}>
                        {entry.summary}
                      </div>
                      <div style={{ display: 'flex', gap: 5, flexWrap: 'wrap', marginTop: 4 }}>
                        <span className="evidence-tag">{entry.node_id}</span>
                        {entry.thought_id && <span className="evidence-tag">{entry.thought_id}</span>}
                        {entry.work_order_id && (
                          <span className="evidence-tag">{entry.work_order_id}</span>
                        )}
                        {entry.commit_hash && (
                          <span
                            className="evidence-tag"
                            style={{ color: '#86efac', borderColor: 'var(--pulse-green-border)' }}
                          >
                            <GitCommitHorizontal size={10} style={{ verticalAlign: 'middle' }} />{' '}
                            {entry.commit_hash.slice(0, 8)}
                          </span>
                        )}
                      </div>
                    </div>
                  ))}
                </div>
              )}
            </div>
          </div>
        )}

        {activeTab === 'orders' && (
          <div className="card-stack">
            {displayedOrders.length === 0 ? (
              <div className="empty-state">{t('No active work orders for this workspace.')}</div>
            ) : (
              displayedOrders.map((order) => {
                const group = order.group_id ? groupMap.get(order.group_id) : undefined;
                return (
                  <article key={order.id} className="studio-card">
                    <div
                      style={{
                        display: 'flex',
                        alignItems: 'center',
                        justifyContent: 'space-between',
                        gap: 6,
                      }}
                    >
                      <span className="mono" style={{ fontSize: 11, color: '#7dd3fc' }}>
                        {order.from_node} → {order.to_node}
                      </span>
                      <span
                        className={`pill ${
                          order.state === 'rejected' || order.state === 'escalated'
                            ? 'red'
                            : order.state === 'completed'
                              ? 'green'
                              : order.state === 'superseded_by_boss'
                                ? 'violet'
                                : 'yellow'
                        }`}
                        style={{ height: 19, fontSize: 10 }}
                      >
                        {order.state} · r{order.round}/{order.max_rounds}
                      </span>
                    </div>

                    <div style={{ fontWeight: 600, fontSize: 12.5 }}>{order.title}</div>
                    <div style={{ fontSize: 12, color: 'var(--text-secondary)' }}>{order.intent}</div>

                    {order.group_id && (
                      <div style={{ display: 'flex', alignItems: 'center', gap: 6 }}>
                        <span className="pill violet mono" style={{ height: 20, fontSize: 10.5 }}>
                          <Link2 size={10} />
                          {order.group_id}
                        </span>
                        {group && (
                          <span className="tabular" style={{ fontSize: 11, color: 'var(--text-muted)' }}>
                            {t('{completed}/{total} done', { completed: group.completed, total: group.total })}
                            {group.blocked > 0 ? t(' · {blocked} blocked', { blocked: group.blocked }) : ''}
                          </span>
                        )}
                      </div>
                    )}

                    {order.rejection && (
                      <div
                        style={{
                          marginTop: 4,
                          padding: '8px 9px',
                          borderRadius: 6,
                          border: '1px solid var(--pulse-red-border)',
                          background: 'rgba(239, 68, 68, 0.08)',
                          display: 'flex',
                          flexDirection: 'column',
                          gap: 4,
                          fontSize: 11.5,
                        }}
                      >
                        <div style={{ fontWeight: 600, color: '#fca5a5' }}>{t('Structured Rejection')}</div>
                        <div>
                          <strong style={{ color: 'var(--text-secondary)' }}>{t('Rule: ')}</strong>
                          {order.rejection.violated_rule}
                        </div>
                        <div>
                          <strong style={{ color: 'var(--text-secondary)' }}>{t('Alternative: ')}</strong>
                          {order.rejection.alternative}
                        </div>
                        <div>
                          <strong style={{ color: 'var(--text-secondary)' }}>{t('Tradeoff: ')}</strong>
                          {order.rejection.tradeoff}
                        </div>
                      </div>
                    )}
                  </article>
                );
              })
            )}
          </div>
        )}

        {activeTab === 'diff' && (
          <div className="card-stack">
            <div
              className="studio-card"
              style={{
                borderColor: diffGate?.scope_gate_passed === false
                  ? 'var(--pulse-red-border)'
                  : 'var(--pulse-green-border)',
              }}
            >
              <div style={{ display: 'flex', alignItems: 'center', justifyContent: 'space-between' }}>
                <span className="pane-title">{t('Scope Gate & Sandbox Guard')}</span>
                {diffGate?.scope_gate_passed === false ? (
                  <span className="pill red">
                    <ShieldAlert size={11} />
                    {t('BLOCKED')}
                  </span>
                ) : (
                  <span className="pill green">
                    <CheckCircle2 size={11} />
                    {t('PASSED')}
                  </span>
                )}
              </div>

              {diffGate && diffGate.changed_files.length > 0 ? (
                <div className="evidence-list">
                  {diffGate.changed_files.map((file) => (
                    <span key={file} className="evidence-tag">
                      {file}
                    </span>
                  ))}
                </div>
              ) : (
                <span style={{ fontSize: 12, color: 'var(--text-muted)' }}>
                  {t('No modified files attributed to this node.')}
                </span>
              )}

              {diffGate &&
                (diffGate.violations.length > 0 || diffGate.sandbox_violations.length > 0) && (
                  <div style={{ display: 'flex', flexDirection: 'column', gap: 4, marginTop: 4 }}>
                    {diffGate.violations.map((v) => (
                      <span key={v} className="pill red mono" style={{ justifyContent: 'flex-start' }}>
                        <AlertOctagon size={11} /> {v}
                      </span>
                    ))}
                    {diffGate.sandbox_violations.map((v) => (
                      <span key={v} className="pill red mono" style={{ justifyContent: 'flex-start' }}>
                        <AlertOctagon size={11} /> {t('SANDBOX: {violation}', { violation: v })}
                      </span>
                    ))}
                  </div>
                )}

              {diffGate?.worktree_branch && (
                <div
                  style={{
                    display: 'flex',
                    alignItems: 'center',
                    justifyContent: 'space-between',
                    gap: 8,
                    marginTop: 8,
                    padding: '6px 8px',
                    borderRadius: 5,
                    background: 'rgba(56, 189, 248, 0.08)',
                    border: '1px solid rgba(56, 189, 248, 0.25)',
                    fontSize: 11.5,
                  }}
                >
                  <div style={{ display: 'flex', flexDirection: 'column', gap: 2, minWidth: 0 }}>
                    <span className="mono" style={{ color: '#7dd3fc' }}>
                      {diffGate.worktree_branch}
                    </span>
                    <span style={{ color: 'var(--text-secondary)' }}>
                      {diffGate.worktree_ahead_commits > 0
                        ? t('{count} commit(s) ahead of {branch}', { count: diffGate.worktree_ahead_commits, branch: mainBranch })
                        : t('Up to date with {branch}', { branch: mainBranch })}
                    </span>
                  </div>
                  <button
                    type="button"
                    className="btn sm primary"
                    disabled={
                      mergingWorktree ||
                      diffGate.worktree_ahead_commits === 0 ||
                      !diffGate.scope_gate_passed
                    }
                    onClick={() => void triggerMergeWorktree()}
                  >
                    <GitCommitHorizontal size={11} />
                    {mergingWorktree ? t('Merging…') : t('Merge to {branch}', { branch: mainBranch })}
                  </button>
                </div>
              )}
            </div>

            <div className="studio-card">
              <div style={{ display: 'flex', alignItems: 'center', justifyContent: 'space-between' }}>
                <span className="pane-title">{t('Singleflight Build & Attribution')}</span>
                <button
                  type="button"
                  className="btn sm primary"
                  disabled={!selectedNode || runningBuild}
                  onClick={() => void triggerBuild()}
                >
                  <Play size={11} />
                  {t('Run Build/Test')}
                </button>
              </div>

              {latestBuildRun ? (
                <>
                  <div style={{ display: 'flex', alignItems: 'center', gap: 6, flexWrap: 'wrap' }}>
                    <span
                      className={`pill ${
                        latestBuildRun.status === 'passed'
                          ? 'green'
                          : latestBuildRun.status === 'failed'
                            ? 'red'
                            : 'cyan'
                      }`}
                    >
                      {latestBuildRun.status}
                    </span>
                    <span className="pill slate tabular">
                      {t('Self errors: {count}', { count: latestBuildRun.self_error_count })}
                    </span>
                    <span
                      className={`pill tabular ${latestBuildRun.cross_node_error_count > 0 ? 'red' : 'slate'}`}
                    >
                      {t('Cross-node: {count}', { count: latestBuildRun.cross_node_error_count })}
                    </span>
                  </div>

                  {latestBuildRun.diagnostics.map((diag, idx) => (
                    <div
                      key={`${diag.file_path}:${idx}`}
                      style={{
                        padding: '6px 8px',
                        borderRadius: 5,
                        background: 'rgba(0,0,0,0.28)',
                        border: '1px solid var(--border-subtle)',
                        fontSize: 11.5,
                      }}
                    >
                      <div style={{ display: 'flex', justifyContent: 'space-between', gap: 6 }}>
                        <span className="mono" style={{ color: '#fca5a5' }}>
                          {diag.file_path}
                          {diag.line ? `:${diag.line}` : ''}
                        </span>
                        <span className="pill slate" style={{ height: 18, fontSize: 9.5 }}>
                          {diag.attribution}
                        </span>
                      </div>
                      <div style={{ color: 'var(--text-secondary)', marginTop: 2 }}>{diag.message}</div>
                    </div>
                  ))}
                </>
              ) : (
                <span style={{ fontSize: 12, color: 'var(--text-muted)' }}>
                  {t('No recent build run recorded.')}
                </span>
              )}
            </div>

            {nodeMetrics && (
              <div className="studio-card">
                <div className="pane-title">{t('Metrics Delta & Hotspots (No Composite Score)')}</div>
                <div
                  className="tabular"
                  style={{
                    display: 'grid',
                    gridTemplateColumns: '1fr 1fr',
                    gap: 6,
                    fontSize: 11.5,
                  }}
                >
                  <span className="evidence-tag">
                    {t('Max fn Δ: +{lines} lines', { lines: nodeMetrics.code_delta.max_function_lines_delta })}
                  </span>
                  <span className="evidence-tag">
                    {t('Nesting Δ: {delta}', { delta: nodeMetrics.code_delta.max_nesting_delta })}
                  </span>
                  <span className="evidence-tag">
                    {t('Short fn ratio: {percent}%', { percent: Math.round(nodeMetrics.code_delta.short_function_ratio * 100) })}
                  </span>
                  <span className="evidence-tag">
                    {t('TODO/DEMO Δ: {delta}', { delta: nodeMetrics.code_delta.todo_hack_demo_delta })}
                  </span>
                </div>

                {nodeMetrics.code_delta.hotspots.length > 0 && (
                  <div style={{ display: 'flex', flexDirection: 'column', gap: 4, marginTop: 4 }}>
                    <span style={{ fontSize: 11, color: 'var(--text-muted)' }}>{t('Git Hotspots (30d)')}</span>
                    {nodeMetrics.code_delta.hotspots.map((hot) => (
                      <div
                        key={hot.rel_path}
                        style={{
                          display: 'flex',
                          justifyContent: 'space-between',
                          fontSize: 11,
                          padding: '4px 7px',
                          borderRadius: 4,
                          background: 'rgba(245, 158, 11, 0.08)',
                          border: '1px solid var(--pulse-yellow-border)',
                        }}
                      >
                        <span className="mono">{hot.rel_path}</span>
                        <span className="tabular" style={{ color: '#fde68a' }}>
                          {t('{commits} commits · CC {complexity}', { commits: hot.commits_30d, complexity: hot.cyclomatic_approx })}
                        </span>
                      </div>
                    ))}
                  </div>
                )}
              </div>
            )}

            <div className="studio-card">
              <div className="pane-title">{t('Anti-Demo Soft Review Findings')}</div>
              {((diffGate?.anti_demo_findings.length ?? 0) > 0
                ? diffGate!.anti_demo_findings
                : nodeMetrics?.anti_demo_findings ?? []
              ).length === 0 ? (
                <span style={{ fontSize: 12, color: 'var(--text-muted)' }}>
                  {t('No anti-demo / hardcode findings flagged.')}
                </span>
              ) : (
                (
                  (diffGate?.anti_demo_findings.length ?? 0) > 0
                    ? diffGate!.anti_demo_findings
                    : nodeMetrics?.anti_demo_findings ?? []
                ).map((finding, idx) => (
                  <div
                    key={`${finding.rel_path}:${idx}`}
                    style={{
                      padding: '7px 9px',
                      borderRadius: 6,
                      border: '1px solid var(--pulse-yellow-border)',
                      background: 'rgba(245, 158, 11, 0.08)',
                      display: 'flex',
                      flexDirection: 'column',
                      gap: 3,
                      fontSize: 11.5,
                    }}
                  >
                    <div style={{ display: 'flex', justifyContent: 'space-between', gap: 6 }}>
                      <span style={{ display: 'inline-flex', alignItems: 'center', gap: 4, color: '#fde68a', fontWeight: 600 }}>
                        <AlertTriangle size={11} />
                        {finding.category}
                      </span>
                      <span className="agent-chip">{t('reviewer: {agent}', { agent: finding.reviewer_agent })}</span>
                    </div>
                    <span className="mono" style={{ fontSize: 11, color: 'var(--text-secondary)' }}>
                      {finding.rel_path}
                      {finding.line ? `:${finding.line}` : ''}
                    </span>
                    <span>{finding.summary}</span>
                  </div>
                ))
              )}
            </div>
          </div>
        )}
      </div>
    </aside>
  );
}
