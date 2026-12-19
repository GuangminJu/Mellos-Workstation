import { OctagonAlert } from 'lucide-react';
import type { WorkspaceId } from '../domain/identifiers';
import type { WorkspaceSummary } from '../domain/workspace';
import { t, UI_LANGUAGES, uiLanguage, type UiLanguage } from '../i18n/translate';

export interface TopCommandBarProps {
  readonly workspaces: readonly WorkspaceSummary[];
  readonly activeWorkspace: WorkspaceSummary | null;
  readonly onSelectWorkspace: (workspaceId: WorkspaceId) => void;
  readonly onChangeBossFamiliarity: (percent: number | null) => void;
  readonly onToggleEmergencyBrake: () => void;
  readonly onChangeLanguage: (language: UiLanguage) => void;
}

const BOSS_FAMILIARITY_STOPS = [0, 25, 50, 75, 100] as const;

export function TopCommandBar(props: TopCommandBarProps) {
  const {
    workspaces,
    activeWorkspace,
    onSelectWorkspace,
    onChangeBossFamiliarity,
    onToggleEmergencyBrake,
    onChangeLanguage,
  } = props;

  const stopped = activeWorkspace?.emergency_brake_active ?? false;

  return (
    <header className="topbar">
      <div className="topbar-group">
        <div className="brand-mark">
          <span className="brand-dot" />
          <span>Mellos</span>
        </div>

        <select
          className="control-select"
          aria-label={t('Workspace')}
          title={activeWorkspace?.repo_root}
          value={activeWorkspace?.id ?? ''}
          onChange={(event) => {
            const chosen = workspaces.find((workspace) => workspace.id === event.target.value);
            if (chosen) onSelectWorkspace(chosen.id);
          }}
        >
          {workspaces.length === 0 ? (
            <option value="">{t('No workspace')}</option>
          ) : (
            workspaces.map((workspace) => (
              <option key={workspace.id} value={workspace.id}>
                {workspace.name}
              </option>
            ))
          )}
        </select>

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

      <div className="topbar-group">
        <button
          type="button"
          className={`btn danger ${stopped ? 'engaged' : ''}`}
          title={t('Tell every agent to stop, and hold messages between units until you release it')}
          disabled={!activeWorkspace}
          onClick={onToggleEmergencyBrake}
        >
          <OctagonAlert size={13} />
          {stopped ? t('Stopped — release') : t('Emergency stop')}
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
