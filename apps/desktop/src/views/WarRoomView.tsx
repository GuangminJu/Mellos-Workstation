import { useState } from 'react';
import {
  AlertOctagon,
  CheckCircle2,
  FolderX,
  ShieldAlert,
  ShieldCheck,
  Terminal,
  XCircle,
} from 'lucide-react';
import { BriefConflictCard } from '../components/BriefConflictCard';
import type { DirectoryDeleteApproval, Thought, Waiver } from '../domain/governance';
import type { NodeId } from '../domain/identifiers';
import type { PastedScreenshotDraft } from '../rules/screenshotClipboard';
import type { TriageCategory, TriageSummary } from '../rules/triageDerivation';

export interface WarRoomViewProps {
  readonly triage: TriageSummary;
  readonly onJumpToStudio: (nodeId: NodeId) => void;
  readonly onRuleAndNotifyBoth: (
    thought: Thought,
    rulingText: string,
    screenshots: readonly PastedScreenshotDraft[],
  ) => Promise<boolean>;
  readonly onApproveWaiverFromConflict: (
    thought: Thought,
    rulingText: string,
    screenshots: readonly PastedScreenshotDraft[],
  ) => Promise<boolean>;
  readonly onTrackInWatchlist: (thought: Thought, note: string) => Promise<void>;
  readonly onApproveDelete: (approval: DirectoryDeleteApproval, note: string) => Promise<void>;
  readonly onRejectDelete: (approval: DirectoryDeleteApproval, reason: string) => Promise<void>;
  readonly onApproveWaiver: (waiver: Waiver, note: string) => Promise<void>;
  readonly onRejectWaiver: (waiver: Waiver, reason: string) => Promise<void>;
  readonly onError: (text: string) => void;
}

const FILTER_LABELS: readonly { readonly id: 'all' | TriageCategory; readonly label: string }[] = [
  { id: 'all', label: 'All' },
  { id: 'red_alert', label: 'Red Alerts' },
  { id: 'yellow_review', label: 'Yellow Review' },
  { id: 'delete_approval', label: 'Delete Approvals' },
  { id: 'waiver', label: 'Waivers' },
  { id: 'gate_alarm', label: 'Gate & Boundary' },
  { id: 'needs_approval', label: 'Needs Approval' },
];

function categoryBadgeLabel(category: TriageCategory): string {
  switch (category) {
    case 'red_alert':
      return 'red alert';
    case 'yellow_review':
      return 'yellow review';
    case 'delete_approval':
      return 'delete approval';
    case 'waiver':
      return 'waiver';
    case 'gate_alarm':
      return 'gate alarm';
    case 'needs_approval':
      return 'needs approval';
  }
}

export function WarRoomView(props: WarRoomViewProps) {
  const {
    triage,
    onJumpToStudio,
    onRuleAndNotifyBoth,
    onApproveWaiverFromConflict,
    onTrackInWatchlist,
    onApproveDelete,
    onRejectDelete,
    onApproveWaiver,
    onRejectWaiver,
    onError,
  } = props;

  const [filter, setFilter] = useState<'all' | TriageCategory>('all');
  const [selectedKey, setSelectedKey] = useState<string | null>(triage.items[0]?.key ?? null);
  const [decisionNote, setDecisionNote] = useState('');
  const [busy, setBusy] = useState(false);

  const visibleItems = triage.items.filter((item) =>
    filter === 'all' ? true : item.category === filter,
  );
  const selectedItem =
    visibleItems.find((item) => item.key === selectedKey) ?? visibleItems[0] ?? null;

  return (
    <div className="war-room-layout">
      <section className="war-room-queue" aria-label="BOSS Decision Triage Queue">
        <div className="pane-header">
          <span className="pane-title">War Room · BOSS Queue</span>
          <div style={{ display: 'flex', alignItems: 'center', gap: 5 }}>
            <span className={`pill tabular ${triage.totalPendingCount > 0 ? 'red' : 'green'}`}>
              {triage.totalPendingCount} blocking
            </span>
            <span className="pill slate tabular">{triage.totalOpenCount} open</span>
          </div>
        </div>

        <div className="war-filter-bar">
          {FILTER_LABELS.map((entry) => {
            const count =
              entry.id === 'all' ? triage.items.length : triage.countsByCategory[entry.id];
            return (
              <button
                key={entry.id}
                type="button"
                className={`btn sm ${filter === entry.id ? 'primary' : ''}`}
                onClick={() => setFilter(entry.id)}
              >
                <span>{entry.label}</span>
                <span className="tabular" style={{ opacity: 0.78 }}>
                  ({count})
                </span>
              </button>
            );
          })}
        </div>

        <div className="pane-scroll">
          {visibleItems.length === 0 ? (
            <div className="empty-state">
              <CheckCircle2 size={22} color="#22c55e" />
              <span>All BOSS decisions in this queue are clear.</span>
            </div>
          ) : (
            visibleItems.map((item) => {
              const isSelected = selectedItem?.key === item.key;
              return (
                <div
                  key={item.key}
                  className={`queue-item ${item.severity} ${isSelected ? 'selected' : ''}`}
                  onClick={() => setSelectedKey(item.key)}
                >
                  <div style={{ display: 'flex', justifyContent: 'space-between', gap: 6 }}>
                    <span style={{ fontWeight: 600, fontSize: 12.5 }}>{item.title}</span>
                    <span
                      className={`pill ${item.severity === 'critical' ? 'red' : 'yellow'}`}
                      style={{ height: 18, fontSize: 9.5 }}
                    >
                      {categoryBadgeLabel(item.category)}
                    </span>
                  </div>
                  <div style={{ fontSize: 12, color: 'var(--text-secondary)' }}>{item.summary}</div>
                  <div style={{ display: 'flex', justifyContent: 'space-between', fontSize: 11, color: 'var(--text-muted)' }}>
                    <span className="mono">{item.nodeId}</span>
                    <span>{item.nodeDisplayName}</span>
                  </div>
                </div>
              );
            })
          )}
        </div>
      </section>

      <section className="war-room-detail" aria-label="Decision Detail Bench">
        {!selectedItem ? (
          <div className="empty-state" style={{ marginTop: 90 }}>
            <CheckCircle2 size={28} color="#22c55e" />
            <span style={{ fontSize: 14, color: 'var(--text-primary)' }}>
              Studio is healthy — no pending BOSS rulings.
            </span>
          </div>
        ) : (
          <>
            <div style={{ display: 'flex', alignItems: 'center', justifyContent: 'space-between', gap: 12 }}>
              <div style={{ display: 'flex', flexDirection: 'column', gap: 4 }}>
                <div style={{ display: 'flex', alignItems: 'center', gap: 8 }}>
                  <span className={`pill ${selectedItem.severity === 'critical' ? 'red' : 'yellow'}`}>
                    {categoryBadgeLabel(selectedItem.category).toUpperCase()}
                  </span>
                  <span className="mono" style={{ color: '#7dd3fc', fontSize: 12 }}>
                    {selectedItem.nodeId}
                  </span>
                </div>
                <h2 style={{ margin: 0, fontSize: 18, fontWeight: 600 }}>{selectedItem.title}</h2>
              </div>

              <button
                type="button"
                className="btn primary"
                onClick={() => onJumpToStudio(selectedItem.nodeId)}
              >
                <Terminal size={13} />
                Jump to Studio Node
              </button>
            </div>

            {(selectedItem.category === 'red_alert' || selectedItem.category === 'yellow_review') && (
              <div
                style={{
                  borderRadius: 10,
                  overflow: 'hidden',
                  border: '1px solid var(--border-default)',
                }}
              >
                <BriefConflictCard
                  key={selectedItem.thought.id}
                  thought={selectedItem.thought}
                  splitActive={false}
                  onRuleAndNotifyBoth={onRuleAndNotifyBoth}
                  onApproveWaiver={onApproveWaiverFromConflict}
                  onTrackInWatchlist={onTrackInWatchlist}
                  onToggleSplitTerminal={() => onJumpToStudio(selectedItem.nodeId)}
                  onError={onError}
                />
              </div>
            )}

            {selectedItem.category === 'delete_approval' && (
              <div className="studio-card" style={{ gap: 12, padding: 16 }}>
                <div style={{ display: 'flex', alignItems: 'center', gap: 8, color: '#fca5a5', fontWeight: 600 }}>
                  <FolderX size={16} />
                  Non-Empty / Managed Directory Deletion Requires BOSS Sign-Off
                </div>
                <div style={{ display: 'grid', gridTemplateColumns: '1fr 1fr', gap: 10 }}>
                  <div className="evidence-tag">Target: {selectedItem.approval.target_rel_path}</div>
                  <div className="evidence-tag">
                    Requested by: {selectedItem.approval.requested_by_node}
                  </div>
                  <div className="evidence-tag">
                    Files inside: {selectedItem.approval.file_count} (non-empty:{' '}
                    {selectedItem.approval.is_non_empty ? 'yes' : 'no'})
                  </div>
                  <div className="evidence-tag">
                    Managed node: {selectedItem.approval.is_managed ? 'yes' : 'no'}
                  </div>
                </div>
                <div style={{ color: 'var(--text-secondary)', fontSize: 13 }}>
                  <strong>Reason:</strong> {selectedItem.approval.reason}
                </div>
                <input
                  type="text"
                  className="studio-input"
                  placeholder="Optional BOSS audit note or rejection reason…"
                  value={decisionNote}
                  onChange={(event) => setDecisionNote(event.target.value)}
                />
                <div style={{ display: 'flex', gap: 8 }}>
                  <button
                    type="button"
                    className="btn danger"
                    disabled={busy}
                    onClick={async () => {
                      setBusy(true);
                      try {
                        await onApproveDelete(
                          selectedItem.approval,
                          decisionNote.trim() || 'Confirmed unused by BOSS',
                        );
                        setDecisionNote('');
                      } finally {
                        setBusy(false);
                      }
                    }}
                  >
                    <CheckCircle2 size={13} />
                    Approve Deletion &amp; Reload Tree
                  </button>
                  <button
                    type="button"
                    className="btn"
                    disabled={busy}
                    onClick={async () => {
                      setBusy(true);
                      try {
                        await onRejectDelete(
                          selectedItem.approval,
                          decisionNote.trim() || 'Keep directory until verified safe',
                        );
                        setDecisionNote('');
                      } finally {
                        setBusy(false);
                      }
                    }}
                  >
                    <XCircle size={13} />
                    Reject Delete
                  </button>
                </div>
              </div>
            )}

            {selectedItem.category === 'waiver' && (
              <div className="studio-card" style={{ gap: 12, padding: 16 }}>
                <div style={{ display: 'flex', alignItems: 'center', gap: 8, color: '#fde68a', fontWeight: 600 }}>
                  <ShieldCheck size={16} />
                  {selectedItem.waiver.status === 'expired'
                    ? 'Expired Waiver — Renew or Reject'
                    : 'BOSS-Only Waiver Approval'}
                </div>
                <div style={{ fontSize: 13 }}>
                  <strong>Rule:</strong> {selectedItem.waiver.rule}
                </div>
                <div style={{ fontSize: 13, color: 'var(--text-secondary)' }}>
                  <strong>Reason:</strong> {selectedItem.waiver.reason}
                </div>
                <div className="evidence-list">
                  <span className="evidence-tag">Expires: {selectedItem.waiver.expires_at}</span>
                  {selectedItem.waiver.scope_files.map((file) => (
                    <span key={file} className="evidence-tag">
                      {file}
                    </span>
                  ))}
                </div>
                <input
                  type="text"
                  className="studio-input"
                  placeholder="BOSS approval note or rejection directive…"
                  value={decisionNote}
                  onChange={(event) => setDecisionNote(event.target.value)}
                />
                <div style={{ display: 'flex', gap: 8 }}>
                  <button
                    type="button"
                    className="btn warning"
                    disabled={busy}
                    onClick={async () => {
                      setBusy(true);
                      try {
                        await onApproveWaiver(
                          selectedItem.waiver,
                          decisionNote.trim() || 'Approved temporary BOSS waiver',
                        );
                        setDecisionNote('');
                      } finally {
                        setBusy(false);
                      }
                    }}
                  >
                    <ShieldCheck size={13} />
                    Approve Waiver (Write waivers.toml)
                  </button>
                  <button
                    type="button"
                    className="btn danger"
                    disabled={busy}
                    onClick={async () => {
                      setBusy(true);
                      try {
                        await onRejectWaiver(
                          selectedItem.waiver,
                          decisionNote.trim() || 'Fix boundary cleanly instead of waiving',
                        );
                        setDecisionNote('');
                      } finally {
                        setBusy(false);
                      }
                    }}
                  >
                    <XCircle size={13} />
                    Reject Waiver
                  </button>
                </div>
              </div>
            )}

            {selectedItem.category === 'gate_alarm' && (
              <div className="studio-card" style={{ gap: 12, padding: 16, borderColor: 'var(--pulse-red-border)' }}>
                <div style={{ display: 'flex', alignItems: 'center', gap: 8, color: '#fca5a5', fontWeight: 600 }}>
                  <ShieldAlert size={16} />
                  Unbypassable Boundary / Sandbox Isolation Alarm
                </div>
                <div style={{ color: 'var(--text-secondary)', fontSize: 13 }}>
                  {selectedItem.summary}
                </div>
                <div style={{ display: 'flex', flexDirection: 'column', gap: 6 }}>
                  {selectedItem.violations.map((v) => (
                    <span key={v} className="pill red mono" style={{ justifyContent: 'flex-start' }}>
                      <AlertOctagon size={12} /> {v}
                    </span>
                  ))}
                  {selectedItem.sandboxViolations.map((v) => (
                    <span key={v} className="pill red mono" style={{ justifyContent: 'flex-start' }}>
                      <AlertOctagon size={12} /> SANDBOX ISOLATION: {v}
                    </span>
                  ))}
                </div>
                <div>
                  <button
                    type="button"
                    className="btn primary"
                    onClick={() => onJumpToStudio(selectedItem.nodeId)}
                  >
                    <Terminal size={13} />
                    Inspect Node &amp; Diff Gate
                  </button>
                </div>
              </div>
            )}

            {selectedItem.category === 'needs_approval' && (
              <div className="studio-card" style={{ gap: 12, padding: 16 }}>
                <div style={{ fontWeight: 600, fontSize: 14 }}>
                  Session Awaiting BOSS Input · {selectedItem.node.display_name}
                </div>
                <div style={{ color: 'var(--text-secondary)', fontSize: 13 }}>
                  {selectedItem.summary}
                </div>
                <div>
                  <button
                    type="button"
                    className="btn primary"
                    onClick={() => onJumpToStudio(selectedItem.nodeId)}
                  >
                    <Terminal size={13} />
                    Attach to Live Terminal
                  </button>
                </div>
              </div>
            )}
          </>
        )}
      </section>
    </div>
  );
}
