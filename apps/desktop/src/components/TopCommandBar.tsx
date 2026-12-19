import {
  AlertTriangle,
  GitBranch,
  LayoutPanelLeft,
  Mic,
  Network,
  OctagonAlert,
  ShieldAlert,
  Volume2,
  VolumeX,
} from 'lucide-react';
import { parseWorkspaceId, type WorkspaceId } from '../domain/identifiers';
import type {
  ParticipationMode,
  VoiceAnnouncePolicy,
  WorkspaceSummary,
} from '../domain/workspace';
import type { MainViewKind } from '../rules/launchMode';
import type { ActiveVoiceUtterance } from '../state/workstationState';

export interface TopCommandBarProps {
  readonly workspaces: readonly WorkspaceSummary[];
  readonly activeWorkspace: WorkspaceSummary | null;
  readonly activeView: MainViewKind;
  readonly pendingBossDecisions: number;
  readonly pttActive: boolean;
  readonly pttShortcut: string | null;
  readonly activeUtterance: ActiveVoiceUtterance | null;
  readonly onSelectWorkspace: (workspaceId: WorkspaceId) => void;
  readonly onSelectView: (view: MainViewKind) => void;
  readonly onChangeParticipation: (mode: ParticipationMode) => void;
  readonly onChangeVoicePolicy: (policy: VoiceAnnouncePolicy) => void;
  readonly onTogglePttModal: () => void;
  readonly onToggleEmergencyBrake: () => void;
}

type UiVoiceToggle = 'muted' | 'red_and_watched' | 'studio_all';

function normalizeVoiceToggle(policy: VoiceAnnouncePolicy | undefined): UiVoiceToggle {
  if (policy === 'muted') return 'muted';
  if (policy === 'studio_all') return 'studio_all';
  return 'red_and_watched';
}

export function TopCommandBar(props: TopCommandBarProps) {
  const {
    workspaces,
    activeWorkspace,
    activeView,
    pendingBossDecisions,
    pttActive,
    pttShortcut,
    activeUtterance,
    onSelectWorkspace,
    onSelectView,
    onChangeParticipation,
    onChangeVoicePolicy,
    onTogglePttModal,
    onToggleEmergencyBrake,
  } = props;

  const participation: ParticipationMode = activeWorkspace?.participation_mode ?? 'lead';
  const voiceToggle = normalizeVoiceToggle(activeWorkspace?.voice_config.announce_policy);
  const emergencyActive = activeWorkspace?.emergency_brake_active ?? false;
  const isSpeaking = activeUtterance?.state === 'speaking';

  return (
    <header className="topbar">
      <div className="topbar-left">
        <div className="brand-mark">
          <span className="brand-dot" />
          <span>Mellos</span>
        </div>

        <select
          className="control-select"
          aria-label="Active workspace"
          value={activeWorkspace?.id ?? ''}
          onChange={(event) => {
            const matched = workspaces.find((ws) => ws.id === event.target.value);
            if (matched) {
              onSelectWorkspace(matched.id);
              return;
            }
            const parsed = parseWorkspaceId(event.target.value);
            if (parsed.ok) {
              onSelectWorkspace(parsed.value);
            }
          }}
        >
          {workspaces.length === 0 ? (
            <option value="">No workspace</option>
          ) : (
            workspaces.map((ws) => (
              <option key={ws.id} value={ws.id}>
                {ws.name}
              </option>
            ))
          )}
        </select>

        {activeWorkspace && (
          <span className="pill cyan mono" title={`Git branch · ${activeWorkspace.repo_root}`}>
            <GitBranch size={12} />
            {activeWorkspace.branch}
          </span>
        )}

        <nav className="segmented" aria-label="Primary views">
          <button
            type="button"
            className={`segmented-btn ${activeView === 'studio' ? 'active' : ''}`}
            onClick={() => onSelectView('studio')}
          >
            <LayoutPanelLeft size={13} />
            Studio
          </button>
          <button
            type="button"
            className={`segmented-btn ${activeView === 'topology' ? 'active' : ''}`}
            onClick={() => onSelectView('topology')}
          >
            <Network size={13} />
            Topology
          </button>
          <button
            type="button"
            className={`segmented-btn ${activeView === 'war-room' ? 'active' : ''}`}
            onClick={() => onSelectView('war-room')}
          >
            <ShieldAlert size={13} />
            War Room
          </button>
        </nav>
      </div>

      <div className="topbar-center">
        <div className="depth-slider" role="radiogroup" aria-label="Participation Depth">
          <span className="depth-slider-label">Depth</span>
          <div className="depth-track">
            {(
              [
                { value: 'co_create', label: 'CoCreate' },
                { value: 'lead', label: 'Lead' },
                { value: 'focus', label: 'Focus' },
              ] as const
            ).map((option) => (
              <button
                key={option.value}
                type="button"
                role="radio"
                aria-checked={participation === option.value}
                data-mode={option.value}
                className={`depth-stop ${participation === option.value ? 'active' : ''}`}
                onClick={() => onChangeParticipation(option.value)}
              >
                {option.label}
              </button>
            ))}
          </div>
        </div>
      </div>

      <div className="topbar-right">
        <div className="segmented" aria-label="Voice mode">
          <button
            type="button"
            className={`segmented-btn ${voiceToggle === 'muted' ? 'active' : ''}`}
            title="Mute TTS announcements"
            onClick={() => onChangeVoicePolicy('muted')}
          >
            <VolumeX size={12} />
            Muted
          </button>
          <button
            type="button"
            className={`segmented-btn ${voiceToggle === 'red_and_watched' ? 'active' : ''}`}
            title="Announce Red alerts and watched Yellow nodes"
            onClick={() => onChangeVoicePolicy('red_and_watched')}
          >
            <Volume2 size={12} />
            Red+Watched
          </button>
          <button
            type="button"
            className={`segmented-btn ${voiceToggle === 'studio_all' ? 'active' : ''}`}
            title="Studio voice announcements for active alerts"
            onClick={() => onChangeVoicePolicy('studio_all')}
          >
            Studio
          </button>
        </div>

        <button
          type="button"
          className={`ptt-pill ${pttActive ? 'live' : isSpeaking ? 'speaking' : ''}`}
          title={`Push-to-Talk (${pttShortcut ?? 'no hotkey bound'} or Windows Win+H). Click to dictate or test routing.`}
          onClick={onTogglePttModal}
        >
          <Mic size={12} />
          <span>
            {pttActive
              ? 'PTT Live'
              : isSpeaking
                ? `${activeUtterance.nodeDisplayName}`
                : `PTT · ${pttShortcut ?? 'unbound'}`}
          </span>
          <span className="waveform" aria-hidden="true">
            <span className="waveform-bar" />
            <span className="waveform-bar" />
            <span className="waveform-bar" />
            <span className="waveform-bar" />
            <span className="waveform-bar" />
          </span>
        </button>

        <button
          type="button"
          className={`btn danger ${emergencyActive ? 'engaged' : ''}`}
          title="Emergency Brake — Tell every agent to stop, and hold agent-to-agent messages and work order completion"
          onClick={onToggleEmergencyBrake}
        >
          <OctagonAlert size={13} />
          {emergencyActive ? 'PAUSED ALL' : 'Pause All'}
        </button>

        <button
          type="button"
          className={`pill tabular ${pendingBossDecisions > 0 ? 'red' : 'green'}`}
          title="Pending BOSS Decisions — click to open War Room"
          onClick={() => onSelectView('war-room')}
        >
          <AlertTriangle size={11} />
          <span>{pendingBossDecisions} BOSS</span>
        </button>
      </div>
    </header>
  );
}
