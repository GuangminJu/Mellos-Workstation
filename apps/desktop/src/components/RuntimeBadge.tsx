import type { RuntimeState, TreeUnitDisplayState } from '../domain/tree';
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

export function subordinatesWorkingLabel(count: number): string {
  return t('Subordinates working ({count})', { count });
}

export function treeUnitStateClass(state: TreeUnitDisplayState): string {
  return state === 'SubordinatesWorking' ? 'subordinates-working' : state.toLowerCase();
}

export function RuntimeDot({ state }: { readonly state: RuntimeState }) {
  return <span className={`runtime-dot ${state.toLowerCase()}`} title={runtimeLabel(state)} />;
}

export function TreeUnitDot({
  displayState,
  ownState,
  workingSubordinates,
}: {
  readonly displayState: TreeUnitDisplayState;
  readonly ownState: RuntimeState;
  readonly workingSubordinates: number;
}) {
  const ownLabel = runtimeLabel(ownState);
  const subLabel =
    workingSubordinates > 0 ? subordinatesWorkingLabel(workingSubordinates) : null;
  const title =
    displayState === 'SubordinatesWorking'
      ? [subLabel, ownLabel].filter(Boolean).join(' · ')
      : [ownLabel, subLabel].filter(Boolean).join(' · ');
  const hasWorkingSubordinatesRing =
    displayState !== 'SubordinatesWorking' &&
    displayState !== 'Working' &&
    workingSubordinates > 0;

  return (
    <span
      className={`runtime-dot ${treeUnitStateClass(displayState)} ${hasWorkingSubordinatesRing ? 'has-working-subordinates' : ''}`}
      title={title}
    />
  );
}

export function RuntimeBadge({ state }: { readonly state: RuntimeState }) {
  return (
    <span className={`runtime-badge ${state.toLowerCase()}`}>
      <span className={`runtime-dot ${state.toLowerCase()}`} />
      {runtimeLabel(state)}
    </span>
  );
}
