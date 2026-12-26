import { ClipboardList, FolderGit2, Languages, OctagonAlert } from 'lucide-react';
import type { WorkspaceSummary } from '../domain/workspace';
import { WindowControls } from './WindowControls';
import { t, UI_LANGUAGES, uiLanguage, type UiLanguage } from '../i18n/translate';

export interface TopCommandBarProps {
  readonly activeWorkspace: WorkspaceSummary | null;
  readonly activeTicketCount: number;
  readonly inReviewTicketCount: number;
  readonly onOpenTickets: () => void;
  readonly onToggleEmergencyBrake: () => void;
  readonly onChangeLanguage: (language: UiLanguage) => void;
}

export function TopCommandBar(props: TopCommandBarProps) {
  const {
    activeWorkspace,
    activeTicketCount,
    inReviewTicketCount,
    onOpenTickets,
    onToggleEmergencyBrake,
    onChangeLanguage,
  } = props;

  const stopped = activeWorkspace?.emergency_brake_active ?? false;

  return (
    <header className="topbar" data-tauri-drag-region>
      <div className="topbar-group" data-tauri-drag-region>
        <div className="brand-mark" data-tauri-drag-region>
          <span className="brand-dot" />
          <span>MELLOS</span>
        </div>

        <FolderGit2 size={13} className="topbar-icon" />
        <span className="topbar-project" title={activeWorkspace?.repo_root} data-tauri-drag-region>
          {activeWorkspace?.name ?? t('No workspace')}
        </span>
      </div>

      <div className="topbar-group" data-tauri-drag-region>
        <button
          type="button"
          className={`btn topbar-ticket-btn ${inReviewTicketCount > 0 ? 'has-review' : ''}`}
          title={t('Open workspace ticket board')}
          disabled={!activeWorkspace}
          onClick={onOpenTickets}
        >
          <ClipboardList size={13} />
          <span>{t('Tickets')}</span>
          {activeTicketCount > 0 && (
            <span className="topbar-ticket-badge mono tabular">{activeTicketCount}</span>
          )}
          {inReviewTicketCount > 0 && (
            <span
              className="topbar-ticket-review-dot"
              title={t('{count} in review', { count: inReviewTicketCount })}
            />
          )}
        </button>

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

        <Languages size={13} className="topbar-icon" />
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
        <WindowControls />
      </div>
    </header>
  );
}
