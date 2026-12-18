import type { AppLaunchRoute } from '../rules/launchMode';
import { WorkstationShell } from '../WorkstationShell';
import { usePreviewWorkstationSession } from './usePreviewWorkstationSession';

export interface PreviewAppProps {
  readonly route: AppLaunchRoute;
}

export function PreviewApp({ route }: PreviewAppProps) {
  const session = usePreviewWorkstationSession(route);
  return <WorkstationShell route={route} session={session} />;
}
