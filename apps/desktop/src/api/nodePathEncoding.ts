import type { NodeId, WorkspaceId } from '../domain/identifiers';

export const RESERVED_ROOT_SEGMENT = '~root';

export function encodeNodeSegment(nodeId: NodeId | string): string {
  if (nodeId === '.') {
    return RESERVED_ROOT_SEGMENT;
  }
  return encodeURIComponent(nodeId);
}

export function encodeWorkspaceSegment(workspaceId: WorkspaceId | string): string {
  return encodeURIComponent(workspaceId);
}
