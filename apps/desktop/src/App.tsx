import { useLiveWorkstationSession } from './app/useLiveWorkstationSession';
import type { AppLaunchRoute } from './rules/launchMode';
import { WorkstationShell } from './WorkstationShell';

export interface AppProps {
  readonly route: AppLaunchRoute;
}

export function App({ route }: AppProps) {
  const session = useLiveWorkstationSession(route);
  return <WorkstationShell route={route} session={session} />;
}
