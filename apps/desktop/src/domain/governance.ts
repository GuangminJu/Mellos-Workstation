import type {
  ApprovalId,
  IsoTimestamp,
  NodeId,
  OrderGroupId,
  ThoughtId,
  WaiverId,
  WorkOrderId,
  WorkspaceId,
} from './identifiers';
import { err, ok, type Result } from './result';

export type BossTrigger =
  | 'direct_terminal'
  | 'brief_card'
  | 'conflict_ruling'
  | 'voice_command'
  | 'triage_approval'
  | 'right_click_open';

export type SystemEventKind =
  | 'cold_start_git_diff'
  | 'boundary_block'
  | 'build_failure'
  | 'scope_gate_result'
  | 'waiver_expired'
  | 'boss_override_cc'
  | 'branch_switched'
  | 'emergency_brake'
  | 'handoff_initiated';

export type SenderIdentity =
  | { readonly role: 'boss'; readonly trigger: BossTrigger; readonly clicked_path: string | null }
  | { readonly role: 'manager'; readonly node_id: NodeId }
  | { readonly role: 'peer'; readonly node_id: NodeId }
  | { readonly role: 'system'; readonly event_kind: SystemEventKind };

export type ThoughtLevel = 'note' | 'yellow' | 'red';

export type ThoughtCategory =
  | 'generality_erosion'
  | 'hardcode_or_demo_risk'
  | 'boundary_leak'
  | 'design_tradeoff'
  | 'ambiguous_requirement'
  | 'dependency_conflict'
  | 'progress_note';

export type ThoughtStatus = 'open' | 'watchlist' | 'resolved';

export interface ThoughtOption {
  readonly id: string;
  readonly label: string;
  readonly tradeoff: string;
}

export interface ConflictContext {
  readonly parent_node_id: NodeId;
  readonly parent_display_name: string;
  readonly work_order_id: WorkOrderId;
  readonly work_order_title: string;
  readonly parent_intent: string;
  readonly parent_acceptance_criteria: readonly string[];
  readonly child_reason: string;
}

export interface Thought {
  readonly id: ThoughtId;
  readonly workspace_id: WorkspaceId;
  readonly branch: string;
  readonly node_id: NodeId;
  readonly node_display_name: string;
  readonly level: ThoughtLevel;
  readonly category: ThoughtCategory;
  readonly status: ThoughtStatus;
  readonly summary: string;
  readonly evidence: readonly string[];
  readonly options: readonly ThoughtOption[];
  readonly conflict_context: ConflictContext | null;
  readonly boss_reply: string | null;
  readonly resolution: string | null;
  readonly created_at: IsoTimestamp;
  readonly updated_at: IsoTimestamp;
}

export type OrderState =
  | 'open'
  | 'accepted'
  | 'countered'
  | 'rejected'
  | 'escalated'
  | 'superseded_by_boss'
  | 'completed'
  | 'withdrawn';

export interface RejectionPayload {
  readonly violated_rule: string;
  readonly alternative: string;
  readonly tradeoff: string;
}

export function createRejectionPayload(
  violatedRule: string,
  alternative: string,
  tradeoff: string,
): Result<RejectionPayload, 'empty_violated_rule' | 'empty_alternative' | 'empty_tradeoff'> {
  const cleanRule = violatedRule.trim();
  if (cleanRule.length === 0) {
    return err('empty_violated_rule');
  }
  const cleanAlternative = alternative.trim();
  if (cleanAlternative.length === 0) {
    return err('empty_alternative');
  }
  const cleanTradeoff = tradeoff.trim();
  if (cleanTradeoff.length === 0) {
    return err('empty_tradeoff');
  }
  return ok({
    violated_rule: cleanRule,
    alternative: cleanAlternative,
    tradeoff: cleanTradeoff,
  });
}

export interface WorkOrder {
  readonly id: WorkOrderId;
  readonly workspace_id: WorkspaceId;
  readonly branch: string;
  readonly group_id: OrderGroupId | null;
  readonly from_node: NodeId;
  readonly to_node: NodeId;
  readonly sender_identity: SenderIdentity;
  readonly title: string;
  readonly intent: string;
  readonly acceptance_criteria: readonly string[];
  readonly state: OrderState;
  readonly round: number;
  readonly max_rounds: number;
  readonly rejection: RejectionPayload | null;
  readonly completion_summary: string | null;
  readonly verification_notes: string | null;
  readonly created_at: IsoTimestamp;
  readonly updated_at: IsoTimestamp;
}

export interface WorkOrderGroupSummary {
  readonly group_id: OrderGroupId;
  readonly total: number;
  readonly completed: number;
  readonly blocked: number;
  readonly order_ids: readonly WorkOrderId[];
}

export type WaiverStatus = 'pending_boss' | 'approved' | 'rejected' | 'expired';

export interface Waiver {
  readonly id: WaiverId;
  readonly workspace_id: WorkspaceId;
  readonly node_id: NodeId;
  readonly rule: string;
  readonly reason: string;
  readonly scope_files: readonly string[];
  readonly status: WaiverStatus;
  readonly expires_at: IsoTimestamp;
  readonly approved_by_boss_at: IsoTimestamp | null;
  readonly created_at: IsoTimestamp;
}

export type DirectoryDeleteApprovalStatus = 'pending_boss' | 'approved' | 'rejected';

export interface DirectoryDeleteApproval {
  readonly id: ApprovalId;
  readonly workspace_id: WorkspaceId;
  readonly requested_by_node: NodeId;
  readonly target_rel_path: string;
  readonly target_node_id: NodeId | null;
  readonly is_non_empty: boolean;
  readonly is_managed: boolean;
  readonly file_count: number;
  readonly reason: string;
  readonly status: DirectoryDeleteApprovalStatus;
  readonly decided_at: IsoTimestamp | null;
  readonly created_at: IsoTimestamp;
}

export type TimelineKind =
  | 'thought_raised'
  | 'boss_ruling'
  | 'conflict_ruled'
  | 'waiver_decided'
  | 'directory_approval'
  | 'order_completed'
  | 'commit_landed';

export interface TimelineEntry {
  readonly id: string;
  readonly workspace_id: WorkspaceId;
  readonly branch: string;
  readonly node_id: NodeId;
  readonly kind: TimelineKind;
  readonly summary: string;
  readonly thought_id: ThoughtId | null;
  readonly work_order_id: WorkOrderId | null;
  readonly group_id: OrderGroupId | null;
  readonly waiver_id: WaiverId | null;
  readonly commit_hash: string | null;
  readonly actor: SenderIdentity;
  readonly created_at: IsoTimestamp;
}
