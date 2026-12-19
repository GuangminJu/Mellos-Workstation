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
import { t, UI_LANGUAGES, uiLanguage, type UiLanguage } from '../i18n/translate';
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
  readonly onChangeBossFamiliarity: (percent: number | null) => void;
  readonly onChangeVoicePolicy: (policy: VoiceAnnouncePolicy) => void;
  readonly onTogglePttModal: () => void;
  readonly onToggleEmergencyBrake: () => void;
  readonly onChangeLanguage: (language: UiLanguage) => void;
}

const BOSS_FAMILIARITY_STOPS = [0, 25, 50, 75, 100] as const;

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
    onChangeBossFamiliarity,
    onChangeVoicePolicy,
    onTogglePttModal,
    onToggleEmergencyBrake,
    onChangeLanguage,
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
          aria-label={t('Active workspace')}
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
            <option value="">{t('No workspace')}</option>
          ) : (
            workspaces.map((ws) => (
              <option key={ws.id} value={ws.id}>
                {ws.name}
              </option>
            ))
          )}
        </select>

        {activeWorkspace && (
          <span className="pill cyan mono" title={t('Git branch · {path}', { path: activeWorkspace.repo_root })}>
            <GitBranch size={12} />
            {activeWorkspace.branch}
          </span>
        )}

        <nav className="segmented" aria-label={t('Primary views')}>
          <button
            type="button"
            className={`segmented-btn ${activeView === 'studio' ? 'active' : ''}`}
            onClick={() => onSelectView('studio')}
          >
            <LayoutPanelLeft size={13} />
            {t('Studio')}
          </button>
          <button
            type="button"
            className={`segmented-btn ${activeView === 'topology' ? 'active' : ''}`}
            onClick={() => onSelectView('topology')}
          >
            <Network size={13} />
            {t('Topology')}
          </button>
          <button
            type="button"
            className={`segmented-btn ${activeView === 'war-room' ? 'active' : ''}`}
            onClick={() => onSelectView('war-room')}
          >
            <ShieldAlert size={13} />
            {t('War Room')}
          </button>
        </nav>
      </div>

      <div className="topbar-center">
        <div className="depth-slider" role="radiogroup" aria-label={t('Participation Depth')}>
          <span className="depth-slider-label">{t('Depth')}</span>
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
                {t(option.label)}
              </button>
            ))}
          </div>
        </div>

        <select
          className="control-select"
          aria-label={t('How well I know this project')}
          title={t(
            'How much of this project\u2019s code you know. The less you know, the more agents decide technical details themselves and ask you only about what the product should do. Agents read it when they start.',
          )}
          value={activeWorkspace?.boss_familiarity ?? ''}
          disabled={!activeWorkspace}
          onChange={(event) =>
            onChangeBossFamiliarity(event.target.value === '' ? null : Number(event.target.value))
          }
        >
          <option value="">{t('I know: not said')}</option>
          {BOSS_FAMILIARITY_STOPS.map((percent) => (
            <option key={percent} value={percent}>
              {t('I know: {percent}%', { percent })}
            </option>
          ))}
        </select>
      </div>

      <div className="topbar-right">
        <div className="segmented" aria-label={t('Voice mode')}>
          <button
            type="button"
            className={`segmented-btn ${voiceToggle === 'muted' ? 'active' : ''}`}
            title={t('Mute TTS announcements')}
            onClick={() => onChangeVoicePolicy('muted')}
          >
            <VolumeX size={12} />
            {t('Muted')}
          </button>
          <button
            type="button"
            className={`segmented-btn ${voiceToggle === 'red_and_watched' ? 'active' : ''}`}
            title={t('Announce Red alerts and watched Yellow nodes')}
            onClick={() => onChangeVoicePolicy('red_and_watched')}
          >
            <Volume2 size={12} />
            {t('Red+Watched')}
          </button>
          <button
            type="button"
            className={`segmented-btn ${voiceToggle === 'studio_all' ? 'active' : ''}`}
            title={t('Studio voice announcements for active alerts')}
            onClick={() => onChangeVoicePolicy('studio_all')}
          >
            {t('Studio')}
          </button>
        </div>

        <button
          type="button"
          className={`ptt-pill ${pttActive ? 'live' : isSpeaking ? 'speaking' : ''}`}
          title={t('Push-to-Talk ({shortcut} or Windows Win+H). Click to dictate or test routing.', {
            shortcut: pttShortcut ?? t('no hotkey bound'),
          })}
          onClick={onTogglePttModal}
        >
          <Mic size={12} />
          <span>
            {pttActive
              ? t('PTT Live')
              : isSpeaking
                ? `${activeUtterance.nodeDisplayName}`
                : t('PTT · {shortcut}', { shortcut: pttShortcut ?? t('unbound') })}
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
          title={t('Emergency Brake — Tell every agent to stop, and hold agent-to-agent messages and work order completion')}
          onClick={onToggleEmergencyBrake}
        >
          <OctagonAlert size={13} />
          {emergencyActive ? t('PAUSED ALL') : t('Pause All')}
        </button>

        <button
          type="button"
          className={`pill tabular ${pendingBossDecisions > 0 ? 'red' : 'green'}`}
          title={t('Pending BOSS Decisions — click to open War Room')}
          onClick={() => onSelectView('war-room')}
        >
          <AlertTriangle size={11} />
          <span>{t('{count} BOSS', { count: pendingBossDecisions })}</span>
        </button>

        <select
          className="control-select"
          aria-label={t('Language')}
          title={t('Interface language, also told to every agent when it starts')}
          value={uiLanguage()}
          onChange={(event) => {
            const chosen = UI_LANGUAGES.find((entry) => entry.tag === event.target.value);
            if (chosen) onChangeLanguage(chosen.tag);
          }}
        >
          {UI_LANGUAGES.map((entry) => (
            <option key={entry.tag} value={entry.tag}>
              {entry.name}
            </option>
          ))}
        </select>
      </div>
    </header>
  );
}
