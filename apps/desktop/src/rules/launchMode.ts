import { parseNodeId, parseWorkspaceId, type NodeId, type WorkspaceId } from '../domain/identifiers';

export type MainViewKind = 'studio' | 'topology' | 'war-room';

export type AppLaunchRoute =
  | {
      readonly kind: 'main';
      readonly initialView: MainViewKind;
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

  const mode = params.get('mode');
  if (mode === 'popup' && workspaceId && nodeId) {
    const rawClicked = params.get('clicked_path');
    return {
      kind: 'popup',
      workspaceId,
      nodeId,
      clickedPath: rawClicked && rawClicked.trim().length > 0 ? rawClicked.trim() : null,
      isPreviewHarness,
    };
  }

  const rawView = params.get('view');
  let initialView: MainViewKind = 'studio';
  if (rawView === 'topology') {
    initialView = 'topology';
  } else if (rawView === 'war-room') {
    initialView = 'war-room';
  }

  return {
    kind: 'main',
    initialView,
    initialWorkspaceId: workspaceId,
    initialNodeId: nodeId,
    isPreviewHarness,
  };
}
