import { RUNTIME_STATES, type TreeSnapshot } from '../domain/tree';
import { t } from '../i18n/translate';
import type { WorkstationState } from '../state/workstationState';
import { RuntimeDot } from './RuntimeBadge';

export interface StatusBarProps {
  readonly connectionPhase: WorkstationState['connectionPhase'];
  readonly daemonVersion: string | null;
  readonly tree: TreeSnapshot | null;
}

/** One line of facts about the daemon and the open project. */
export function StatusBar({ connectionPhase, daemonVersion, tree }: StatusBarProps) {
  return (
    <footer className="statusbar">
      <span className={`statusbar-link ${connectionPhase}`}>mellosd {connectionPhase}</span>
      {daemonVersion && <span title={t('Version of the running daemon')}>{daemonVersion}</span>}
      {tree && (
        <>
          <span className="statusbar-path" title={tree.workspace.repo_root}>
            {tree.workspace.repo_root}
          </span>
          <span className="statusbar-counts tabular">
            {RUNTIME_STATES.map((state) => (
              <span key={state} className="statusbar-count">
                <RuntimeDot state={state} />
                {tree.nodes.filter((node) => node.runtime_state === state).length}
              </span>
            ))}
          </span>
        </>
      )}
    </footer>
  );
}
