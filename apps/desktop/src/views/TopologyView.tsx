import { useMemo, useState } from 'react';
import {
  AlertOctagon,
  ArrowUpRight,
  Cpu,
  Crown,
  FlaskConical,
  Lock,
  Maximize2,
  ShieldCheck,
  Terminal,
  ZoomIn,
  ZoomOut,
} from 'lucide-react';
import type { Thought, WorkOrder } from '../domain/governance';
import type { NodeId } from '../domain/identifiers';
import { nodeStanding } from '../domain/topology';
import type { NodeStanding, PulseColor, TreeNode, TreeSnapshot } from '../domain/topology';
import { t } from '../i18n/translate';
import { computeTopologyLayout } from '../rules/topologyGraph';

export interface TopologyViewProps {
  readonly snapshot: TreeSnapshot | null;
  readonly selectedNodeId: NodeId | null;
  readonly thoughts: readonly Thought[];
  readonly orders: readonly WorkOrder[];
  readonly onSelectNode: (nodeId: NodeId) => void;
  readonly onJumpToStudio: (nodeId: NodeId) => void;
  readonly onOpenPopup: (node: TreeNode) => void;
}

function pulseStroke(pulse: PulseColor): string {
  switch (pulse) {
    case 'red':
      return '#ef4444';
    case 'yellow':
      return '#f59e0b';
    case 'green':
      return '#22c55e';
  }
}

function modeBadgeColor(mode: NodeStanding): string {
  switch (mode) {
    case 'manager':
      return '#38bdf8';
    case 'leaf':
      return '#94a3b8';
    case 'contract':
      return '#22d3ee';
    case 'frozen':
      return '#64748b';
    case 'sandbox':
      return '#a78bfa';
  }
}

function shortRuntimeLabel(state: TreeNode['runtime_state']): string {
  switch (state) {
    case 'Working':
      return t('Working');
    case 'Dormant':
      return t('Dormant');
    case 'NeedsApproval':
      return t('Approval');
    case 'PausedForBoss':
      return t('Paused');
    case 'Crashed':
      return t('Crashed');
  }
}

function renderModeBadgeIcon(mode: NodeStanding) {
  switch (mode) {
    case 'manager':
      return <Crown size={13} color="#38bdf8" />;
    case 'leaf':
      return <Cpu size={13} color="#94a3b8" />;
    case 'contract':
      return <ShieldCheck size={13} color="#22d3ee" />;
    case 'frozen':
      return <Lock size={13} color="#64748b" />;
    case 'sandbox':
      return <FlaskConical size={13} color="#a78bfa" />;
  }
}

export function TopologyView(props: TopologyViewProps) {
  const { snapshot, selectedNodeId, thoughts, orders, onSelectNode, onJumpToStudio, onOpenPopup } =
    props;

  const [zoom, setZoom] = useState(1);

  const layout = useMemo(() => {
    if (!snapshot) return null;
    return computeTopologyLayout(snapshot);
  }, [snapshot]);

  if (!snapshot || !layout) {
    return (
      <div className="topology-layout">
        <div className="empty-state" style={{ margin: 'auto' }}>
          {t('No topology snapshot loaded.')}
        </div>
      </div>
    );
  }

  const activeNode =
    snapshot.nodes.find((node) => node.id === selectedNodeId) ?? snapshot.nodes[0] ?? null;
  const activeThoughts = activeNode
    ? thoughts.filter((thought) => thought.node_id === activeNode.id && thought.status !== 'resolved')
    : [];
  const activeEdges = activeNode
    ? snapshot.dependency_edges.filter(
        (edge) => edge.from_node === activeNode.id || edge.to_node === activeNode.id,
      )
    : [];
  const activeOrders = activeNode
    ? orders.filter((order) => order.from_node === activeNode.id || order.to_node === activeNode.id)
    : [];

  const illegalCount = snapshot.dependency_edges.filter((edge) => edge.illegal).length;

  return (
    <div className="topology-layout">
      <div className="topology-canvas-wrap">
        <div
          style={{
            position: 'absolute',
            top: 12,
            left: 14,
            zIndex: 10,
            display: 'flex',
            alignItems: 'center',
            gap: 8,
            flexWrap: 'wrap',
          }}
        >
          <span className="pill green">{t('Healthy Org Path')}</span>
          <span className="pill yellow">{t('Yellow / Active Orders')}</span>
          <span className="pill red">
            {t('Red Pulse / Illegal Dependency ({count})', { count: illegalCount })}
          </span>
          <span className="pill cyan">{t('Declared Dependency')}</span>
        </div>

        <div
          style={{
            position: 'absolute',
            top: 12,
            right: 14,
            zIndex: 10,
            display: 'flex',
            alignItems: 'center',
            gap: 5,
          }}
        >
          <button
            type="button"
            className="btn icon-only sm"
            title={t('Zoom Out')}
            onClick={() => setZoom((z) => Math.max(0.65, Number((z - 0.1).toFixed(2))))}
          >
            <ZoomOut size={13} />
          </button>
          <span className="pill slate tabular">{Math.round(zoom * 100)}%</span>
          <button
            type="button"
            className="btn icon-only sm"
            title={t('Zoom In')}
            onClick={() => setZoom((z) => Math.min(1.5, Number((z + 0.1).toFixed(2))))}
          >
            <ZoomIn size={13} />
          </button>
          <button
            type="button"
            className="btn icon-only sm"
            title={t('Reset Zoom')}
            onClick={() => setZoom(1)}
          >
            <Maximize2 size={13} />
          </button>
        </div>

        <div style={{ width: '100%', height: '100%', overflow: 'auto', padding: '44px 12px 24px' }}>
          <svg
            width={zoom === 1 ? '100%' : layout.width * zoom}
            height={zoom === 1 ? undefined : layout.height * zoom}
            viewBox={`0 0 ${layout.width} ${layout.height}`}
            preserveAspectRatio="xMidYMin meet"
            style={{ display: 'block', margin: '0 auto', maxWidth: zoom === 1 ? '100%' : undefined }}
            role="img"
            aria-label={t('Global Topology and Dependency Heat Map')}
          >
            <defs>
              <pattern id="topo-grid" width="28" height="28" patternUnits="userSpaceOnUse">
                <path
                  d="M 28 0 L 0 0 0 28"
                  fill="none"
                  stroke="rgba(255,255,255,0.032)"
                  strokeWidth="1"
                />
              </pattern>
              <marker
                id="arrow-declared"
                viewBox="0 0 10 10"
                refX="8"
                refY="5"
                markerWidth="6"
                markerHeight="6"
                orient="auto"
              >
                <path d="M 0 1 L 10 5 L 0 9 z" fill="#38bdf8" />
              </marker>
              <marker
                id="arrow-warm"
                viewBox="0 0 10 10"
                refX="8"
                refY="5"
                markerWidth="6"
                markerHeight="6"
                orient="auto"
              >
                <path d="M 0 1 L 10 5 L 0 9 z" fill="#f59e0b" />
              </marker>
              <marker
                id="arrow-illegal"
                viewBox="0 0 10 10"
                refX="8"
                refY="5"
                markerWidth="7"
                markerHeight="7"
                orient="auto"
              >
                <path d="M 0 1 L 10 5 L 0 9 z" fill="#ef4444" />
              </marker>
            </defs>

            <rect width={layout.width} height={layout.height} fill="url(#topo-grid)" rx="10" />

            {/* Structural Org Tree Edges */}
            {layout.structuralEdges.map((edge) => {
              const stroke = pulseStroke(edge.pulse);
              const width = edge.pulse === 'red' ? 3 : edge.pulse === 'yellow' ? 2.4 : 1.7;
              return (
                <g key={edge.id}>
                  {edge.pulse !== 'green' && (
                    <path
                      d={edge.pathD}
                      fill="none"
                      stroke={stroke}
                      strokeWidth={width + 5}
                      strokeOpacity={0.18}
                    />
                  )}
                  <path
                    d={edge.pathD}
                    fill="none"
                    stroke={stroke}
                    strokeWidth={width}
                    strokeOpacity={edge.pulse === 'green' ? 0.52 : 0.95}
                  />
                </g>
              );
            })}

            {/* Cross-Node Dependency & Work-Order Heat Arcs */}
            {layout.crossEdges.map((arc) => {
              const stroke =
                arc.heat === 'illegal'
                  ? '#ef4444'
                  : arc.heat === 'hot'
                    ? '#fb923c'
                    : arc.heat === 'warm'
                      ? '#f59e0b'
                      : '#38bdf8';
              const markerEnd =
                arc.heat === 'illegal'
                  ? 'url(#arrow-illegal)'
                  : arc.heat === 'declared'
                    ? 'url(#arrow-declared)'
                    : 'url(#arrow-warm)';
              const dash = arc.heat === 'illegal' ? '6 4' : arc.heat === 'declared' ? '4 4' : undefined;
              const labelText = arc.edge.illegal
                ? t('ILLEGAL DEP')
                : arc.edge.active_order_count > 0
                  ? t('{count} active order(s)', { count: arc.edge.active_order_count })
                  : t('allowed dep');
              const pillWidth = Math.max(76, labelText.length * 6.8 + 16);

              return (
                <g key={arc.id}>
                  {arc.heat === 'illegal' && (
                    <path
                      d={arc.pathD}
                      fill="none"
                      stroke="#ef4444"
                      strokeWidth={7}
                      strokeOpacity={0.22}
                    />
                  )}
                  <path
                    d={arc.pathD}
                    fill="none"
                    stroke={stroke}
                    strokeWidth={arc.heat === 'illegal' ? 2.6 : arc.heat === 'hot' ? 2.4 : 1.7}
                    strokeDasharray={dash}
                    strokeOpacity={0.92}
                    markerEnd={markerEnd}
                  />
                  <rect
                    x={arc.labelX - pillWidth / 2}
                    y={arc.labelY - 10}
                    width={pillWidth}
                    height={20}
                    rx={10}
                    fill={arc.heat === 'illegal' ? '#3b0c12' : '#121824'}
                    stroke={stroke}
                    strokeWidth={1}
                  />
                  <text
                    x={arc.labelX}
                    y={arc.labelY + 3.5}
                    textAnchor="middle"
                    fill={arc.heat === 'illegal' ? '#fecaca' : '#cbd5e1'}
                    fontSize={10}
                    fontWeight={600}
                    fontFamily="JetBrains Mono, monospace"
                  >
                    {labelText}
                  </text>
                </g>
              );
            })}

            {/* Org Node Cards */}
            {layout.nodes.map((box) => {
              const isSelected = box.node.id === activeNode?.id;
              const stroke = pulseStroke(box.effectivePulse);
              const modeAccent = modeBadgeColor(nodeStanding(box.node));

              return (
                <g
                  key={box.node.id}
                  transform={`translate(${box.x}, ${box.y})`}
                  style={{ cursor: 'pointer' }}
                  onClick={() => onSelectNode(box.node.id)}
                >
                  {box.effectivePulse !== 'green' && (
                    <rect
                      x={-4}
                      y={-4}
                      width={box.width + 8}
                      height={box.height + 8}
                      rx={12}
                      fill="none"
                      stroke={stroke}
                      strokeOpacity={0.24}
                      strokeWidth={4}
                    />
                  )}
                  <rect
                    width={box.width}
                    height={box.height}
                    rx={9}
                    fill={isSelected ? '#1a2334' : '#121722'}
                    stroke={isSelected ? '#38bdf8' : stroke}
                    strokeWidth={isSelected ? 2 : box.effectivePulse === 'green' ? 1.2 : 1.8}
                  />
                  <rect
                    x={0}
                    y={0}
                    width={4}
                    height={box.height}
                    rx={2}
                    fill={stroke}
                  />
                  <circle cx={18} cy={22} r={4.5} fill={stroke} />
                  <text
                    x={30}
                    y={26}
                    fill="#eef2f8"
                    fontSize={13}
                    fontWeight={600}
                    fontFamily="Inter, Segoe UI, sans-serif"
                  >
                    {box.node.display_name}
                  </text>
                  <text
                    x={16}
                    y={46}
                    fill="#94a3b8"
                    fontSize={10.5}
                    fontFamily="JetBrains Mono, monospace"
                  >
                    {box.node.rel_dir || snapshot.workspace.name}
                  </text>

                  <rect
                    x={14}
                    y={55}
                    width={58}
                    height={18}
                    rx={4}
                    fill="rgba(255,255,255,0.05)"
                    stroke={modeAccent}
                    strokeOpacity={0.55}
                  />
                  <text
                    x={43}
                    y={67}
                    textAnchor="middle"
                    fill={modeAccent}
                    fontSize={9}
                    fontWeight={600}
                    fontFamily="JetBrains Mono, monospace"
                  >
                    {t(nodeStanding(box.node)).toUpperCase()}
                  </text>

                  <text
                    x={78}
                    y={67}
                    fill="#cbd5e1"
                    fontSize={9.2}
                    fontFamily="JetBrains Mono, monospace"
                  >
                    {box.node.agent ?? t('no-AI')} · {shortRuntimeLabel(box.node.runtime_state)}
                  </text>

                  {box.bubbledRed > 0 && (
                    <g transform={`translate(${box.width - 28}, 11)`}>
                      <rect width={20} height={18} rx={9} fill="#ef4444" />
                      <text
                        x={10}
                        y={12.5}
                        textAnchor="middle"
                        fill="#ffffff"
                        fontSize={10}
                        fontWeight={700}
                      >
                        {box.bubbledRed}
                      </text>
                    </g>
                  )}
                </g>
              );
            })}
          </svg>
        </div>
      </div>

      <aside className="topology-inspector">
        <div className="pane-header">
          <span className="pane-title">{t('Topology Inspector')}</span>
          {activeNode && (
            <span className={`pill ${activeNode.effective_pulse}`}>
              {activeNode.effective_pulse.toUpperCase()}
            </span>
          )}
        </div>

        <div className="pane-scroll">
          {activeNode ? (
            <div className="card-stack">
              <div className="studio-card">
                <div style={{ display: 'flex', alignItems: 'center', gap: 8 }}>
                  {renderModeBadgeIcon(nodeStanding(activeNode))}
                  <span style={{ fontWeight: 600, fontSize: 14 }}>{activeNode.display_name}</span>
                </div>
                <span className="mono" style={{ fontSize: 11.5, color: 'var(--text-muted)' }}>
                  {activeNode.rel_dir || snapshot.workspace.repo_root}
                </span>
                <div style={{ display: 'flex', flexWrap: 'wrap', gap: 5, marginTop: 4 }}>
                  <span className="pill slate mono">{t(nodeStanding(activeNode))}</span>
                  <span className="pill slate mono">{activeNode.agent ?? t('no-AI')}</span>
                  <span className="pill cyan">{activeNode.boundary_level}</span>
                  <span className="pill slate">{activeNode.runtime_state}</span>
                </div>
                <div style={{ display: 'flex', gap: 6, marginTop: 8 }}>
                  <button
                    type="button"
                    className="btn sm primary"
                    style={{ flex: 1 }}
                    onClick={() => onJumpToStudio(activeNode.id)}
                  >
                    <Terminal size={12} />
                    {t('Open in Studio')}
                  </button>
                  <button
                    type="button"
                    className="btn sm"
                    onClick={() => onOpenPopup(activeNode)}
                  >
                    <ArrowUpRight size={12} />
                    {t('Popup')}
                  </button>
                </div>
              </div>

              <div className="studio-card">
                <div className="pane-title">
                  {t('Dependency & Heat Edges ({count})', { count: activeEdges.length })}
                </div>
                {activeEdges.length === 0 ? (
                  <span style={{ fontSize: 12, color: 'var(--text-muted)' }}>
                    {t('No cross-node edges connected to this node.')}
                  </span>
                ) : (
                  activeEdges.map((edge, idx) => (
                    <div
                      key={`${edge.from_node}-${edge.to_node}-${idx}`}
                      style={{
                        padding: '7px 8px',
                        borderRadius: 6,
                        border: `1px solid ${edge.illegal ? 'var(--pulse-red-border)' : 'var(--border-subtle)'}`,
                        background: edge.illegal ? 'rgba(239,68,68,0.09)' : 'rgba(0,0,0,0.2)',
                        fontSize: 11.5,
                      }}
                    >
                      <div style={{ display: 'flex', justifyContent: 'space-between', gap: 6 }}>
                        <span className="mono">
                          {edge.from_node} → {edge.to_node}
                        </span>
                        {edge.illegal ? (
                          <span className="pill red" style={{ height: 18, fontSize: 10 }}>
                            <AlertOctagon size={10} /> {t('ILLEGAL')}
                          </span>
                        ) : (
                          <span className="pill cyan" style={{ height: 18, fontSize: 10 }}>
                            {t('{count} orders', { count: edge.active_order_count })}
                          </span>
                        )}
                      </div>
                      {edge.reason && (
                        <div style={{ color: '#fca5a5', marginTop: 4 }}>{edge.reason}</div>
                      )}
                    </div>
                  ))
                )}
              </div>

              <div className="studio-card">
                <div className="pane-title">
                  {t('Active Alerts ({count})', { count: activeThoughts.length })}
                </div>
                {activeThoughts.length === 0 ? (
                  <span style={{ fontSize: 12, color: 'var(--text-muted)' }}>
                    {t('No active Yellow/Red alerts on this node.')}
                  </span>
                ) : (
                  activeThoughts.map((thought) => (
                    <div key={thought.id} style={{ fontSize: 12, color: 'var(--text-secondary)' }}>
                      <strong style={{ color: thought.level === 'red' ? '#fca5a5' : '#fde68a' }}>
                        [{thought.level.toUpperCase()}]
                      </strong>{' '}
                      {thought.summary}
                    </div>
                  ))
                )}
              </div>

              <div className="studio-card">
                <div className="pane-title">
                  {t('Linked Work Orders ({count})', { count: activeOrders.length })}
                </div>
                {activeOrders.length === 0 ? (
                  <span style={{ fontSize: 12, color: 'var(--text-muted)' }}>
                    {t('No linked orders.')}
                  </span>
                ) : (
                  activeOrders.map((order) => (
                    <div key={order.id} style={{ fontSize: 12 }}>
                      <span className="mono" style={{ color: '#7dd3fc' }}>
                        {order.id}
                      </span>{' '}
                      · {order.title} ({order.state})
                    </div>
                  ))
                )}
              </div>
            </div>
          ) : null}
        </div>
      </aside>
    </div>
  );
}
