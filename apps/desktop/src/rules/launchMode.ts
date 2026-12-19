import { parseNodeId, parseWorkspaceId, type NodeId, type WorkspaceId } from '../domain/identifiers';

export type AppLaunchRoute =
  | {
      readonly kind: 'main';
      readonly initialWorkspaceId: WorkspaceId | null;
      readonly initialNodeId: NodeId | null;
      readonly isPreviewHarness: boolean;
    }
  | {
      readonly kind: 'popup';
      readonly workspaceId: WorkspaceId;
      readonly nodeId: NodeId;
      readonly clickedPath: string | null;
      readonly isPreviewHarness: boolean;
    };

export function parseLaunchRoute(search: string): AppLaunchRoute {
  const params = new URLSearchParams(search);
  const isPreviewHarness = params.get('preview') === '1';

  const rawWorkspace = params.get('workspace');
  const parsedWorkspace = rawWorkspace ? parseWorkspaceId(rawWorkspace) : null;
  const workspaceId = parsedWorkspace && parsedWorkspace.ok ? parsedWorkspace.value : null;

  const rawNode = params.get('node');
  const parsedNode = rawNode ? parseNodeId(rawNode) : null;
  const nodeId = parsedNode && parsedNode.ok ? parsedNode.value : null;

  if (params.get('mode') === 'popup' && workspaceId && nodeId) {
    const clickedPath = params.get('clicked_path')?.trim() ?? '';
    return {
      kind: 'popup',
      workspaceId,
      nodeId,
      clickedPath: clickedPath.length > 0 ? clickedPath : null,
      isPreviewHarness,
    };
  }

  return {
    kind: 'main',
    initialWorkspaceId: workspaceId,
    initialNodeId: nodeId,
    isPreviewHarness,
  };
}
