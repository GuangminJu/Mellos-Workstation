import { RUNTIME_STATES, type TreeSnapshot } from '../domain/tree';
import { t } from '../i18n/translate';
import type { WorkstationState } from '../state/workstationState';
import { RuntimeDot } from './RuntimeBadge';

export interface StatusBarProps {
  readonly connectionPhase: WorkstationState['connectionPhase'];
  readonly daemonVersion: string | null;
  readonly tree: TreeSnapshot | null;
}

function connectionPhaseLabel(phase: WorkstationState['connectionPhase']): string {
  switch (phase) {
    case 'connecting':
      return t('mellosd connecting');
    case 'connected':
      return t('mellosd connected');
    case 'offline':
      return t('mellosd offline');
    case 'preview':
      return t('mellosd preview');
  }
}

/** One line of facts about the daemon and the open project. */
export function StatusBar({ connectionPhase, daemonVersion, tree }: StatusBarProps) {
  return (
    <footer className="statusbar">
      <span className={`statusbar-link ${connectionPhase}`}>{connectionPhaseLabel(connectionPhase)}</span>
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
