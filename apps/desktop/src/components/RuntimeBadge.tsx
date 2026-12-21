import type { RuntimeState } from '../domain/tree';
import { t } from '../i18n/translate';

export function runtimeLabel(state: RuntimeState): string {
  switch (state) {
    case 'Working':
      return t('Working');
    case 'Waiting':
      return t('Waiting');
    case 'Blocked':
      return t('Needs an answer');
    case 'Failed':
      return t('Stopped on an error');
    case 'Dormant':
      return t('Not running');
    case 'Crashed':
      return t('Crashed');
  }
}

export function RuntimeDot({ state }: { readonly state: RuntimeState }) {
  return <span className={`runtime-dot ${state.toLowerCase()}`} title={runtimeLabel(state)} />;
}

export function RuntimeBadge({ state }: { readonly state: RuntimeState }) {
  return (
    <span className={`runtime-badge ${state.toLowerCase()}`}>
      <span className={`runtime-dot ${state.toLowerCase()}`} />
      {runtimeLabel(state)}
    </span>
  );
}
