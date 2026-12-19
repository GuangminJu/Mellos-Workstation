use std::sync::Arc;

use mellos_core::data::identity::SenderIdentity;
use mellos_core::data::node::{AgentKind, ContractApprover, DirectoryMode, GitMode, NodeId};
use mellos_core::data::paths::{DirSegment, RelDirPath, RelFilePath, RelGlob};
use mellos_core::data::text::NonEmptyText;
use mellos_core::data::thought::{
    NodeGateState, NodeRuntimeState, PulseColor, Thought, ThoughtCategory, ThoughtId,
    ThoughtLevel, ThoughtOption, ThoughtParams, ThoughtStatus,
};
use mellos_core::data::timestamp::TimestampMs;
use mellos_core::data::waiver::{WaiverId, WaiverRequest, WaiverRequestParams};
use mellos_core::data::work_order::WorkOrderId;
use mellos_core::rules::directory_lifecycle::{
    CreateDirPlan, CreateDirSpec, DeleteDirPlan, plan_create_dir, plan_delete_dir,
};
use mellos_core::rules::pulse_routing::compute_tree_pulses;
use mellos_core::rules::voice_policy::VoiceEvent;
use mellos_store::approvals::ApprovalRepository;
use mellos_store::metrics_repo::BuildRunKind;
use mellos_store::thoughts::ThoughtRepository;
use mellos_store::work_orders::WorkOrderRepository;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::api_error::{ApiError, ApiErrorCode};
use crate::boss_actions::{PromoteChildInput, PromoteNodeRequest, derive_node_id_from_dir};
use crate::work_order_governance::{
    CompleteOrderRequest, CreateOrderRequest, RespondOrderRequest,
};
use crate::build_runner::BuildJobSpec;
use crate::dto::{RejectionPayloadDto, ThoughtOptionDto, WorkOrderDto};
use crate::events::ServerEvent;
use crate::id_gen::{generate_prefixed_id, now_timestamp_ms};
use crate::orchestrator::Orchestrator;
use crate::security::AgentPrincipal;
use crate::workspace_loader::{
    inspect_directory_contents, node_abs_dir, write_charter_md, write_node_toml,
};

#[derive(Deserialize)]
struct ShareThoughtInput {
    level: String,
    category: String,
    summary: String,
    evidence: Vec<String>,
    #[serde(default)]
    options: Vec<ThoughtOptionDto>,
    related_order_id: Option<String>,
}

#[derive(Deserialize)]
struct ResolveThoughtInput {
    thought_id: String,
    resolution: String,
}

#[derive(Deserialize)]
struct ReportStatusInput {
    summary: String,
    state_hint: String,
}

#[derive(Deserialize)]
struct CreateDirUnitInput {
    parent_node: String,
    name: String,
    mode: String,
    agent: Option<String>,
    mission: String,
    non_goals: String,
    #[serde(default)]
    allowed_deps: Vec<String>,
    #[serde(default)]
    own_writable_globs: Vec<String>,
    expires_at: Option<String>,
}

#[derive(Deserialize)]
struct RequestDeleteDirInput {
    target_rel_path: String,
    reason: String,
}

#[derive(Deserialize)]
struct PromoteLeafInput {
    target_node: String,
    #[serde(default)]
    own_writable_globs: Vec<String>,
    child_specs: Vec<PromoteChildInput>,
}

#[derive(Deserialize)]
struct OpenWorkOrderInput {
    to_node: String,
    title: String,
    intent: String,
    acceptance_criteria: Vec<String>,
    group_id: Option<String>,
}

#[derive(Deserialize)]
struct RespondWorkOrderInput {
    order_id: String,
    action: String,
    reason: String,
    violated_rule: Option<String>,
    alternative: Option<String>,
    tradeoff: Option<String>,
}

#[derive(Default, Deserialize)]
struct ListInboxInput {
    filter: Option<String>,
}

#[derive(Deserialize)]
struct CompleteWorkOrderInput {
    order_id: String,
    summary: String,
    verification_notes: String,
}

#[derive(Deserialize)]
struct RequestWaiverInput {
    rule: String,
    reason: String,
    expires_at: String,
    scope_files: Vec<String>,
}

#[derive(Default, Deserialize)]
struct GetTreeTopologyInput {
    #[serde(default = "default_scope_self")]
    scope: String,
}

fn default_scope_self() -> String {
    "self".to_owned()
}

#[derive(Deserialize)]
struct RunBuildTestInput {
    kind: String,
    #[serde(default = "default_wait_true")]
    wait: bool,
}

const fn default_wait_true() -> bool {
    true
}

#[derive(Serialize)]
struct InboxConflictRuling {
    thought_id: ThoughtId,
    ruling: String,
    work_order_id: Option<WorkOrderId>,
    created_at: TimestampMs,
}

#[derive(Serialize)]
struct ActiveAlertSummary {
    thought_id: ThoughtId,
    node_id: NodeId,
    level: ThoughtLevel,
    summary: String,
}

impl Orchestrator {
    pub(crate) fn tool_share_thought(
        &self,
        principal: &AgentPrincipal,
        payload: Value,
    ) -> Result<Value, ApiError> {
        let input: ShareThoughtInput = parse_tool_input("share_thought", payload)?;
        let level = ThoughtLevel::parse(&input.level).ok_or_else(|| {
            ApiError::invalid_request(format!("invalid thought level '{}'", input.level))
        })?;
        let category = ThoughtCategory::parse(&input.category).ok_or_else(|| {
            ApiError::invalid_request(format!("invalid thought category '{}'", input.category))
        })?;
        let evidence: Vec<RelFilePath> = input
            .evidence
            .iter()
            .map(|p| {
                RelFilePath::parse(p)
                    .map_err(|err| ApiError::invalid_request(format!("invalid evidence '{p}': {err}")))
            })
            .collect::<Result<_, _>>()?;
        let options: Vec<ThoughtOption> = input
            .options
            .into_iter()
            .map(|o| {
                Ok(ThoughtOption {
                    id: NonEmptyText::parse(&o.id)
                        .map_err(|_| ApiError::invalid_request("option.id cannot be empty"))?,
                    label: NonEmptyText::parse(&o.label)
                        .map_err(|_| ApiError::invalid_request("option.label cannot be empty"))?,
                    tradeoff: NonEmptyText::parse(&o.tradeoff)
                        .map_err(|_| ApiError::invalid_request("option.tradeoff cannot be empty"))?,
                })
            })
            .collect::<Result<_, ApiError>>()?;

        let related_order_id = match input.related_order_id {
            Some(raw) if !raw.trim().is_empty() => Some(WorkOrderId::parse(&raw).map_err(|err| {
                ApiError::invalid_request(format!("invalid related_order_id: {err}"))
            })?),
            _ => None,
        };
        let related_order = match &related_order_id {
            Some(oid) => {
                let conn = self
                    .store
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                WorkOrderRepository::new(conn.conn())
                    .get_in_workspace(&principal.workspace_id, oid)?
            }
            None => None,
        };

        let now = now_timestamp_ms();
        let tid = ThoughtId::parse(&generate_prefixed_id("tht")).expect("valid tid");
        let thought = Thought::new(ThoughtParams {
            id: tid.clone(),
            node_id: principal.node_id.clone(),
            level,
            category,
            summary: input.summary,
            evidence,
            options,
            related_order_id,
            status: ThoughtStatus::Open,
            created_at: now,
        })
        .map_err(|err| ApiError::unprocessable(ApiErrorCode::InvalidRequest, err.to_string(), json!({})))?;

        let (_, soft_paused, voice_queued) = self.persist_and_broadcast_thought(
            &principal.workspace_id,
            &thought,
            related_order.as_ref(),
        )?;

        let pulse_color = match level {
            ThoughtLevel::Note => PulseColor::Green,
            ThoughtLevel::Yellow => PulseColor::Yellow,
            ThoughtLevel::Red => PulseColor::Red,
        };

        Ok(json!({
            "thought_id": tid,
            "pulse_color": pulse_color,
            "soft_paused": soft_paused,
            "voice_queued": voice_queued,
        }))
    }

    pub(crate) fn tool_resolve_thought(
        &self,
        principal: &AgentPrincipal,
        payload: Value,
    ) -> Result<Value, ApiError> {
        let input: ResolveThoughtInput = parse_tool_input("resolve_thought", payload)?;
        let tid = ThoughtId::parse(&input.thought_id)
            .map_err(|err| ApiError::invalid_request(format!("invalid thought_id: {err}")))?;
        let resolution = NonEmptyText::parse(&input.resolution)
            .map_err(|_| ApiError::invalid_request("resolution cannot be empty"))?;
        let now = now_timestamp_ms();

        let (thought, has_boss_reply) = {
            let conn = self
                .store
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let repo = ThoughtRepository::new(conn.conn());
            let thought = repo
                .get_in_workspace(&principal.workspace_id, &tid)?
                .ok_or_else(|| {
                    ApiError::not_found(
                        ApiErrorCode::ThoughtNotFound,
                        format!("thought '{tid}' not found"),
                    )
                })?;
            let replies = repo.list_replies(&tid)?;
            let boss_replied = replies.iter().any(|r| r.sender_role.as_str() == "boss");
            (thought, boss_replied)
        };

        let authorized = self.with_workspace(&principal.workspace_id, |ws| {
            let is_author = thought.node_id() == &principal.node_id;
            let is_anc_manager = ws
                .config
                .topology
                .get(&principal.node_id)
                .is_some_and(|n| n.mode().is_manager())
                && ws
                    .config
                    .topology
                    .is_ancestor_of(&principal.node_id, thought.node_id());
            Ok(is_author || is_anc_manager)
        })?;
        if !authorized {
            return Err(ApiError::forbidden_channel(
                "only the thought author or an ancestor Manager may resolve this thought",
            ));
        }

        let requires_boss_confirm = thought.level() == ThoughtLevel::Red
            && (matches!(
                thought.category(),
                ThoughtCategory::GeneralityErosion
                    | ThoughtCategory::HardcodeOrDemoRisk
                    | ThoughtCategory::BoundaryLeak
                    | ThoughtCategory::DependencyConflict
            ) || thought.related_order_id().is_some())
            && !has_boss_reply;

        let resolved_status = ThoughtStatus::Resolved {
            resolution,
            resolved_at: now,
        };
        {
            let conn = self
                .store
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            ThoughtRepository::new(conn.conn()).update_status(&tid, &resolved_status, now)?;
        }

        let soft_pause_lifted = self.with_workspace_mut(&principal.workspace_id, |ws| {
            let mut lifted = false;
            if !requires_boss_confirm
                && let Some(live) = ws.nodes_runtime.get_mut(thought.node_id())
                && matches!(&live.gate_state, NodeGateState::SoftPaused { thought_id, .. } if thought_id == &tid)
            {
                live.gate_state = NodeGateState::Open;
                lifted = true;
                self.sync_terminal_pause_state(ws, thought.node_id());
                self.persist_node_session(ws, thought.node_id(), now)?;
            }
            let active = {
                let conn = self
                    .store
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                ThoughtRepository::new(conn.conn())
                    .list_active_for_pulse_recovery(&ws.id, &ws.branch)?
            };
            let pulses = compute_tree_pulses(&ws.config.topology, &active);
            self.emit_pulse_changed(ws, thought.node_id(), &pulses);
            Ok(lifted)
        })?;

        Ok(json!({
            "thought_id": tid,
            "status": "resolved",
            "soft_pause_lifted": soft_pause_lifted,
        }))
    }

    pub(crate) fn tool_report_status(
        &self,
        principal: &AgentPrincipal,
        payload: Value,
    ) -> Result<Value, ApiError> {
        let input: ReportStatusInput = parse_tool_input("report_status", payload)?;
        let summary = NonEmptyText::parse(&input.summary)
            .map_err(|_| ApiError::invalid_request("summary cannot be empty"))?;
        if summary.as_str().chars().count() > 200 {
            return Err(ApiError::invalid_request(
                "status summary cannot exceed 200 characters",
            ));
        }

        let next_runtime = match input.state_hint.trim() {
            "idle" | "working" => NodeRuntimeState::Working,
            "waiting_peer" => NodeRuntimeState::NeedsApproval,
            "blocked" => NodeRuntimeState::PausedForBoss,
            other => {
                return Err(ApiError::invalid_request(format!(
                    "invalid state_hint '{other}' (expected idle|working|waiting_peer|blocked)"
                )));
            }
        };
        let now = now_timestamp_ms();
        let evt = self.with_workspace_mut(&principal.workspace_id, |ws| {
            let live = ws.nodes_runtime.get_mut(&principal.node_id).ok_or_else(|| {
                ApiError::not_found(ApiErrorCode::NodeNotFound, "caller node not found")
            })?;
            live.runtime_state = next_runtime;
            live.last_active_at = now;
            let evt = ServerEvent::NodeRuntimeChanged {
                node_id: principal.node_id.clone(),
                branch: ws.branch.as_str().to_owned(),
                runtime_state: live.runtime_state,
                gate_state: crate::orchestrator::effective_gate_state(
                    ws.emergency_brake_active,
                    ws.emergency_brake_reason.as_ref(),
                    &live.gate_state,
                ),
                agent: live.active_agent.clone(),
                active_pty_id: live.active_pty_id.as_ref().map(|p| p.as_str().to_owned()),
                session_id: live.session_id.as_ref().map(|s| s.as_str().to_owned()),
                failover_recommended: false,
                error_reason: None,
            };
            self.persist_node_session(ws, &principal.node_id, now)?;
            Ok(evt)
        })?;
        let _ = self.events.publish(principal.workspace_id.clone(), evt);

        Ok(json!({
            "recorded": true,
            "runtime_state": next_runtime,
        }))
    }

    pub(crate) fn tool_create_directory_unit(
        &self,
        principal: &AgentPrincipal,
        payload: Value,
    ) -> Result<Value, ApiError> {
        let input: CreateDirUnitInput = parse_tool_input("create_directory_unit", payload)?;
        let parent_id = NodeId::parse(&input.parent_node)
            .map_err(|err| ApiError::invalid_request(format!("invalid parent_node: {err}")))?;
        let dir_seg = DirSegment::parse(&input.name)
            .map_err(|err| ApiError::invalid_request(format!("invalid name: {err}")))?;
        let display_name = NonEmptyText::parse(&input.name)
            .map_err(|_| ApiError::invalid_request("name cannot be empty"))?;
        let mode = build_mode_from_tool_input(
            &input.mode,
            &input.allowed_deps,
            &input.own_writable_globs,
            input.expires_at.as_deref(),
        )?;
        let agent = match input.agent.as_deref() {
            Some(raw) if !raw.trim().is_empty() => Some(AgentKind::parse(raw).map_err(|err| {
                ApiError::invalid_request(format!("invalid agent '{raw}': {err}"))
            })?),
            _ => None,
        };

        let (repo_root, new_node) = self.with_workspace(&principal.workspace_id, |ws| {
            let parent = ws.config.topology.get(&parent_id).ok_or_else(|| {
                ApiError::not_found(ApiErrorCode::NodeNotFound, format!("parent '{parent_id}' not found"))
            })?;
            let child_dir = parent.dir().join_segment(&dir_seg);
            let child_id = derive_node_id_from_dir(&child_dir);
            let actor = SenderIdentity::manager(principal.node_id.clone());
            match plan_create_dir(
                &ws.config.topology,
                &actor,
                CreateDirSpec {
                    parent_id: parent_id.clone(),
                    dir_name: dir_seg.clone(),
                    node_id: child_id,
                    display_name: display_name.clone(),
                    mode: mode.clone(),
                    agent: agent.clone(),
                    fallback_agents: Vec::new(),
                    git_mode: GitMode::Inherit,
                    watch_voice: false,
                },
            ) {
                CreateDirPlan::Allowed { new_node, .. } => Ok((ws.repo_root.clone(), *new_node)),
                CreateDirPlan::Denied(denial) => {
                    let msg = format!("{denial:?}");
                    let code = if msg.to_ascii_lowercase().contains("sandbox") {
                        ApiErrorCode::SandboxIsolationViolation
                    } else {
                        ApiErrorCode::TopologyValidationFailed
                    };
                    Err(ApiError::unprocessable(code, msg, json!({ "denial": denial })))
                }
            }
        })?;

        let abs = node_abs_dir(&repo_root, new_node.dir());
        std::fs::create_dir_all(&abs).map_err(|err| ApiError::internal(err.to_string()))?;
        write_node_toml(&repo_root, &new_node).map_err(|err| ApiError::internal(err.to_string()))?;
        write_charter_md(
            &repo_root,
            new_node.dir(),
            new_node.display_name().as_str(),
            Some(&input.mission),
            Some(&input.non_goals),
        )
        .map_err(|err| ApiError::internal(err.to_string()))?;

        self.reload_workspace(&principal.workspace_id)?;

        Ok(json!({
            "created_node_id": new_node.id(),
            "rel_dir": new_node.dir().as_str(),
            "topology_reloaded": true,
        }))
    }

    pub(crate) fn tool_request_delete_directory(
        &self,
        principal: &AgentPrincipal,
        payload: Value,
    ) -> Result<Value, ApiError> {
        let input: RequestDeleteDirInput = parse_tool_input("request_delete_directory", payload)?;
        let target_dir = RelDirPath::parse(&input.target_rel_path)
            .map_err(|err| ApiError::invalid_request(format!("invalid target_rel_path: {err}")))?;
        let reason = NonEmptyText::parse(&input.reason)
            .map_err(|_| ApiError::invalid_request("reason cannot be empty"))?;

        let (repo_root, is_empty, file_count, target_node_id, is_managed, plan) =
            self.with_workspace(&principal.workspace_id, |ws| {
                let caller = ws.config.topology.get(&principal.node_id).ok_or_else(|| {
                    ApiError::not_found(ApiErrorCode::NodeNotFound, "caller node not found")
                })?;
                if !caller.mode().is_manager() {
                    return Err(ApiError::forbidden_channel(
                        "only Manager nodes may call request_delete_directory",
                    ));
                }
                let abs = node_abs_dir(&ws.repo_root, &target_dir);
                let (empty, count) = inspect_directory_contents(&abs).unwrap_or((true, 0));
                let managed_at = ws.config.topology.get_by_dir(&target_dir);
                let managed_desc = ws.config.topology.managed_descendants_under(&target_dir);
                let is_managed = managed_at.is_some() || !managed_desc.is_empty();
                let actor = SenderIdentity::manager(principal.node_id.clone());
                let plan = plan_delete_dir(&ws.config.topology, &actor, &target_dir, empty);
                Ok((
                    ws.repo_root.clone(),
                    empty,
                    count,
                    managed_at.map(|n| n.id().clone()),
                    is_managed,
                    plan,
                ))
            })?;

        match plan {
            DeleteDirPlan::AllowedImmediate { target } => {
                let abs = node_abs_dir(&repo_root, &target);
                if abs.exists() {
                    std::fs::remove_dir(&abs)
                        .map_err(|err| ApiError::internal(format!("failed deleting empty dir: {err}")))?;
                }
                self.reload_workspace(&principal.workspace_id)?;
                Ok(json!({
                    "status": "deleted",
                    "approval_id": null,
                }))
            }
            DeleteDirPlan::RequiresBossApproval { target, .. } => {
                let approval = self.create_pending_delete_approval(
                    &principal.workspace_id,
                    &principal.node_id,
                    &target,
                    target_node_id,
                    !is_empty,
                    is_managed,
                    file_count,
                    &reason,
                )?;
                Ok(json!({
                    "status": "pending_boss_approval",
                    "approval_id": approval.id,
                }))
            }
            DeleteDirPlan::Denied(denial) => Err(ApiError::unprocessable(
                ApiErrorCode::ApprovalRequired,
                format!("directory deletion denied: {denial:?}"),
                json!({ "denial": denial }),
            )),
            DeleteDirPlan::AllowedByBoss { .. } => unreachable!("agent actor is never BOSS"),
        }
    }

    pub(crate) fn tool_promote_leaf_to_manager(
        &self,
        principal: &AgentPrincipal,
        payload: Value,
    ) -> Result<Value, ApiError> {
        let input: PromoteLeafInput = parse_tool_input("promote_leaf_to_manager", payload)?;
        let target_node = NodeId::parse(&input.target_node)
            .map_err(|err| ApiError::invalid_request(format!("invalid target_node: {err}")))?;
        let actor = SenderIdentity::manager(principal.node_id.clone());
        let resp = self.promote_node(
            &principal.workspace_id,
            &target_node,
            &actor,
            &PromoteNodeRequest {
                own_writable_globs: input.own_writable_globs,
                child_specs: input.child_specs,
            },
        )?;
        let created_children: Vec<NodeId> = resp.children.into_iter().map(|c| c.id).collect();
        Ok(json!({
            "promoted_node_id": resp.parent.id,
            "created_children": created_children,
            "topology_reloaded": true,
        }))
    }

    pub(crate) fn tool_open_work_order(
        &self,
        principal: &AgentPrincipal,
        payload: Value,
    ) -> Result<Value, ApiError> {
        let input: OpenWorkOrderInput = parse_tool_input("open_work_order", payload)?;
        let (resp, cc_nodes) = self.create_order(
            &principal.workspace_id,
            CreateOrderRequest {
                from_node: principal.node_id.as_str().to_owned(),
                to_node: input.to_node,
                group_id: input.group_id,
                title: input.title,
                intent: input.intent,
                acceptance_criteria: input.acceptance_criteria,
            },
        )?;
        Ok(json!({
            "order_id": resp.order.id,
            "group_id": resp.order.group_id,
            "cc_nodes": cc_nodes,
        }))
    }

    pub(crate) fn tool_respond_work_order(
        &self,
        principal: &AgentPrincipal,
        payload: Value,
    ) -> Result<Value, ApiError> {
        let input: RespondWorkOrderInput = parse_tool_input("respond_work_order", payload)?;
        let rejection = if input.action.trim() == "reject" {
            let Some(violated_rule) = input.violated_rule else {
                return Err(ApiError::unprocessable(
                    ApiErrorCode::RejectionIncomplete,
                    "reject requires non-empty violated_rule, alternative, and tradeoff",
                    json!({}),
                ));
            };
            let Some(alternative) = input.alternative else {
                return Err(ApiError::unprocessable(
                    ApiErrorCode::RejectionIncomplete,
                    "reject requires non-empty violated_rule, alternative, and tradeoff",
                    json!({}),
                ));
            };
            let Some(tradeoff) = input.tradeoff else {
                return Err(ApiError::unprocessable(
                    ApiErrorCode::RejectionIncomplete,
                    "reject requires non-empty violated_rule, alternative, and tradeoff",
                    json!({}),
                ));
            };
            Some(RejectionPayloadDto {
                violated_rule,
                alternative,
                tradeoff,
            })
        } else {
            None
        };

        let resp = self.respond_order(
            &principal.workspace_id,
            &input.order_id,
            Some(&principal.node_id),
            &RespondOrderRequest {
                action: input.action,
                reason: Some(input.reason),
                rejection,
            },
        )?;

        Ok(json!({
            "order_id": resp.order.id,
            "state": resp.order.state,
            "round": resp.order.round,
            "auto_escalated": resp.escalated_thought.is_some(),
        }))
    }

    pub(crate) fn tool_list_inbox(
        &self,
        principal: &AgentPrincipal,
        payload: Value,
    ) -> Result<Value, ApiError> {
        let input: ListInboxInput = if payload.is_null() {
            ListInboxInput::default()
        } else {
            parse_tool_input("list_inbox", payload)?
        };
        let filter = input.filter.as_deref().unwrap_or("all");

        let (branch, max_rounds, boss_events) =
            self.with_workspace(&principal.workspace_id, |ws| {
                let events = ws
                    .nodes_runtime
                    .get(&principal.node_id)
                    .map(|l| l.boss_inbox.clone())
                    .unwrap_or_default();
                Ok((
                    ws.branch.clone(),
                    ws.config.project.governance.max_order_rounds.get(),
                    events,
                ))
            })?;

        let (orders, rulings) = {
            let conn = self
                .store
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let orders = WorkOrderRepository::new(conn.conn())
                .list_for_branch(&principal.workspace_id, &branch)?
                .into_iter()
                .filter(|o| {
                    o.to_node() == &principal.node_id || o.from_node() == &principal.node_id
                })
                .map(|o| {
                    WorkOrderDto::from_domain(
                        &o,
                        &principal.workspace_id,
                        branch.as_str(),
                        max_rounds,
                    )
                })
                .collect::<Vec<_>>();
            let rulings = ThoughtRepository::new(conn.conn())
                .list_conflict_rulings(&principal.workspace_id, &branch)?
                .into_iter()
                .filter(|r| r.notified_nodes.contains(&principal.node_id))
                .map(|r| InboxConflictRuling {
                    thought_id: r.thought_id,
                    ruling: r.ruling.as_str().to_owned(),
                    work_order_id: r.work_order_id,
                    created_at: r.created_at,
                })
                .collect::<Vec<_>>();
            (orders, rulings)
        };

        let out_orders = if filter == "all" || filter == "orders" {
            orders
        } else {
            Vec::new()
        };
        let out_boss = if filter == "all" || filter == "boss_events" {
            boss_events
        } else {
            Vec::new()
        };
        let out_rulings = if filter == "all" || filter == "conflict_rulings" {
            rulings
        } else {
            Vec::new()
        };

        Ok(json!({
            "orders": out_orders,
            "boss_events": out_boss,
            "conflict_rulings": out_rulings,
        }))
    }

    pub(crate) async fn tool_complete_work_order(
        &self,
        principal: &AgentPrincipal,
        payload: Value,
    ) -> Result<Value, ApiError> {
        let input: CompleteWorkOrderInput = parse_tool_input("complete_work_order", payload)?;
        match self
            .complete_order(
                &principal.workspace_id,
                &input.order_id,
                Some(&principal.node_id),
                CompleteOrderRequest {
                    summary: input.summary,
                    verification_notes: input.verification_notes,
                    create_commit: false,
                    commit_message: None,
                },
            )
            .await
        {
            Ok(resp) => Ok(json!({
                "order_id": resp.order.id,
                "state": "completed",
                "scope_gate_passed": true,
                "violations": [],
                "sandbox_violations": [],
                "commit_hash": resp.commit_hash,
            })),
            Err(err) if err.code == ApiErrorCode::ScopeGateFailed => {
                let viols = err
                    .details
                    .get("violating_paths")
                    .cloned()
                    .unwrap_or_else(|| json!([]));
                let sandbox_viols = err
                    .details
                    .get("sandbox_violations")
                    .cloned()
                    .unwrap_or_else(|| json!([]));
                let concurrent_siblings = err
                    .details
                    .get("concurrent_sibling_paths")
                    .cloned()
                    .unwrap_or_else(|| json!([]));
                Ok(json!({
                    "order_id": input.order_id,
                    "state": "gate_blocked",
                    "scope_gate_passed": false,
                    "violations": viols,
                    "sandbox_violations": sandbox_viols,
                    "concurrent_sibling_paths": concurrent_siblings,
                    "commit_hash": null,
                }))
            }
            Err(other) => Err(other),
        }
    }

    pub(crate) fn tool_request_waiver(
        &self,
        principal: &AgentPrincipal,
        payload: Value,
    ) -> Result<Value, ApiError> {
        let input: RequestWaiverInput = parse_tool_input("request_waiver", payload)?;
        let rule = NonEmptyText::parse(&input.rule)
            .map_err(|_| ApiError::invalid_request("rule cannot be empty"))?;
        let reason = NonEmptyText::parse(&input.reason)
            .map_err(|_| ApiError::invalid_request("reason cannot be empty"))?;
        let expires_at = TimestampMs::parse_rfc3339(&input.expires_at)
            .map_err(|err| ApiError::invalid_request(format!("invalid expires_at: {err}")))?;
        let scope_files: Vec<RelFilePath> = input
            .scope_files
            .iter()
            .map(|f| {
                RelFilePath::parse(f)
                    .map_err(|err| ApiError::invalid_request(format!("invalid scope_file '{f}': {err}")))
            })
            .collect::<Result<_, _>>()?;
        let now = now_timestamp_ms();
        let wid = WaiverId::parse(&generate_prefixed_id("wvr")).expect("valid wid");
        let req = WaiverRequest::new(WaiverRequestParams {
            id: wid.clone(),
            node_id: principal.node_id.clone(),
            rule: rule.clone(),
            reason,
            scope_files,
            expires_at,
            requested_at: now,
        })
        .map_err(|err| ApiError::unprocessable(ApiErrorCode::InvalidRequest, err.to_string(), json!({})))?;

        {
            let conn = self
                .store
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            ApprovalRepository::new(conn.conn())
                .insert_waiver_request(&principal.workspace_id, &req)?;
        }

        let branch = self.with_workspace_mut(&principal.workspace_id, |ws| {
            let display = ws
                .config
                .topology
                .get(&principal.node_id)
                .map_or_else(
                    || NonEmptyText::parse(principal.node_id.as_str()).expect("non-empty"),
                    |n| n.display_name().clone(),
                );
            let evt = VoiceEvent::BossApprovalRequired {
                node_id: principal.node_id.clone(),
                display_name: display,
                summary: rule.clone(),
            };
            let _ = self.trigger_voice_event(ws, &evt, now);
            Ok(ws.branch.clone())
        })?;
        let pending_count = self.count_pending_boss_decisions(&principal.workspace_id, &branch)?;
        let _ = self.events.publish(
            principal.workspace_id.clone(),
            ServerEvent::ApprovalRequested {
                kind: "waiver",
                approval_id: wid.as_str().to_owned(),
                node_id: principal.node_id.clone(),
                summary: format!("Waiver requested for rule: {}", rule.as_str()),
                pending_boss_decisions: pending_count,
            },
        );

        Ok(json!({
            "waiver_id": wid,
            "status": "pending_boss",
        }))
    }

    pub(crate) fn tool_get_tree_topology(
        &self,
        principal: &AgentPrincipal,
        payload: Value,
    ) -> Result<Value, ApiError> {
        let input: GetTreeTopologyInput = if payload.is_null() {
            GetTreeTopologyInput::default()
        } else {
            parse_tool_input("get_tree_topology", payload)?
        };
        let snap = self.get_tree_snapshot(&principal.workspace_id)?;
        let (branch, tree) = self.with_workspace(&principal.workspace_id, |ws| {
            Ok((ws.branch.clone(), ws.config.topology.clone()))
        })?;

        let nodes = match input.scope.as_str() {
            "self" => snap
                .nodes
                .into_iter()
                .filter(|n| n.id == principal.node_id)
                .collect::<Vec<_>>(),
            "subtree" => snap
                .nodes
                .into_iter()
                .filter(|n| {
                    n.id == principal.node_id
                        || tree.is_ancestor_of(&principal.node_id, &n.id)
                })
                .collect::<Vec<_>>(),
            "full" => snap.nodes,
            other => {
                return Err(ApiError::invalid_request(format!(
                    "invalid scope '{other}' (expected self|subtree|full)"
                )));
            }
        };

        let active_alerts: Vec<ActiveAlertSummary> = {
            let conn = self
                .store
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            ThoughtRepository::new(conn.conn())
                .list_active_for_pulse_recovery(&principal.workspace_id, &branch)?
                .into_iter()
                .map(|t| ActiveAlertSummary {
                    thought_id: t.id().clone(),
                    node_id: t.node_id().clone(),
                    level: t.level(),
                    summary: t.summary().as_str().to_owned(),
                })
                .collect()
        };

        Ok(json!({
            "root_node_id": snap.root_node_id,
            "branch": branch.as_str(),
            "nodes": nodes,
            "active_alerts": active_alerts,
        }))
    }

    pub(crate) async fn tool_run_build_test(
        self: &Arc<Self>,
        principal: &AgentPrincipal,
        payload: Value,
    ) -> Result<Value, ApiError> {
        let input: RunBuildTestInput = parse_tool_input("run_build_test", payload)?;
        let kind = BuildRunKind::parse(&input.kind).ok_or_else(|| {
            ApiError::invalid_request(format!(
                "invalid build kind '{}' (expected build|test|build_and_test)",
                input.kind
            ))
        })?;

        let spec = self.build_job_spec_for(&principal.workspace_id, &principal.node_id, kind, None)?;
        let sub = self.build_runner.submit(spec);

        if !input.wait {
            return Ok(json!({
                "run_id": sub.run_id,
                "coalesced": sub.coalesced,
                "status": "running",
                "exit_code": null,
                "self_errors": [],
                "cross_node_errors": [],
            }));
        }

        let finished = self
            .build_runner
            .wait_for_run(&principal.workspace_id, &sub.run_id)
            .await?;

        let self_errors: Vec<_> = finished
            .diagnostics
            .iter()
            .filter(|d| d.attribution == "self_error")
            .cloned()
            .collect();
        let cross_node_errors: Vec<_> = finished
            .diagnostics
            .iter()
            .filter(|d| d.attribution != "self_error")
            .cloned()
            .collect();

        Ok(json!({
            "run_id": finished.run_id,
            "coalesced": sub.coalesced,
            "status": finished.status.as_str(),
            "exit_code": finished.exit_code,
            "self_errors": self_errors,
            "cross_node_errors": cross_node_errors,
        }))
    }

    /// Builds a validated `BuildJobSpec` from workspace config + optional command override.
    pub fn build_job_spec_for(
        &self,
        workspace_id: &mellos_store::workspaces::WorkspaceId,
        requested_by_node: &NodeId,
        kind: BuildRunKind,
        command_override: Option<String>,
    ) -> Result<BuildJobSpec, ApiError> {
        self.with_workspace(workspace_id, |ws| {
            if ws.config.topology.get(requested_by_node).is_none() {
                return Err(ApiError::not_found(
                    ApiErrorCode::NodeNotFound,
                    format!("node '{requested_by_node}' not found"),
                ));
            }
            let cmd_str = if let Some(ov) = command_override.filter(|s| !s.trim().is_empty()) {
                ov
            } else {
                match kind {
                    BuildRunKind::Build => ws
                        .config
                        .project
                        .build
                        .build_cmd
                        .as_ref()
                        .map(|c| c.as_str().to_owned())
                        .ok_or_else(|| {
                            ApiError::unprocessable(
                                ApiErrorCode::InvalidRequest,
                                "build.build_cmd is not configured in .mellos/project.toml",
                                json!({}),
                            )
                        })?,
                    BuildRunKind::Test => ws
                        .config
                        .project
                        .build
                        .test_cmd
                        .as_ref()
                        .map(|c| c.as_str().to_owned())
                        .ok_or_else(|| {
                            ApiError::unprocessable(
                                ApiErrorCode::InvalidRequest,
                                "build.test_cmd is not configured in .mellos/project.toml",
                                json!({}),
                            )
                        })?,
                    BuildRunKind::BuildAndTest => {
                        match (&ws.config.project.build.build_cmd, &ws.config.project.build.test_cmd) {
                            (Some(b), Some(t)) => format!("{} && {}", b.as_str(), t.as_str()),
                            (Some(b), None) => b.as_str().to_owned(),
                            (None, Some(t)) => t.as_str().to_owned(),
                            (None, None) => {
                                return Err(ApiError::unprocessable(
                                    ApiErrorCode::InvalidRequest,
                                    "neither build.build_cmd nor build.test_cmd is configured in .mellos/project.toml",
                                    json!({}),
                                ));
                            }
                        }
                    }
                }
            };
            let command = NonEmptyText::parse(&cmd_str)
                .map_err(|_| ApiError::invalid_request("build command cannot be empty"))?;
            Ok(BuildJobSpec {
                workspace_id: workspace_id.clone(),
                repo_root: ws.repo_root.clone(),
                branch: ws.branch.clone(),
                requested_by_node: requested_by_node.clone(),
                kind,
                command,
                singleflight: ws.config.project.build.singleflight,
                tree: ws.config.topology.clone(),
            })
        })
    }
}

fn parse_tool_input<T: for<'de> Deserialize<'de>>(tool: &str, payload: Value) -> Result<T, ApiError> {
    serde_json::from_value(payload)
        .map_err(|err| ApiError::invalid_request(format!("invalid payload for tool '{tool}': {err}")))
}

fn build_mode_from_tool_input(
    mode: &str,
    allowed_deps: &[String],
    own_writable_globs: &[String],
    expires_at: Option<&str>,
) -> Result<DirectoryMode, ApiError> {
    match mode.trim() {
        "manager" => {
            let globs = own_writable_globs
                .iter()
                .map(|g| {
                    RelGlob::parse(g)
                        .map_err(|err| ApiError::invalid_request(format!("invalid glob '{g}': {err}")))
                })
                .collect::<Result<Vec<_>, _>>()?;
            Ok(DirectoryMode::Manager {
                own_writable_globs: globs,
            })
        }
        "leaf" => {
            let deps = allowed_deps
                .iter()
                .map(|d| {
                    NodeId::parse(d)
                        .map_err(|err| ApiError::invalid_request(format!("invalid dep '{d}': {err}")))
                })
                .collect::<Result<Vec<_>, _>>()?;
            Ok(DirectoryMode::Leaf {
                allowed_deps: deps,
                public_api_globs: Vec::new(),
            })
        }
        "contract" => Ok(DirectoryMode::Contract {
            allowed_readers: Vec::new(),
            approver: ContractApprover::Parent,
            public_api_globs: Vec::new(),
        }),
        "frozen" => Ok(DirectoryMode::Frozen),
        "sandbox" => {
            let exp = match expires_at {
                Some(raw) if !raw.trim().is_empty() => Some(
                    TimestampMs::parse_rfc3339(raw)
                        .map_err(|err| ApiError::invalid_request(format!("invalid expires_at: {err}")))?,
                ),
                _ => None,
            };
            Ok(DirectoryMode::Sandbox { expires_at: exp })
        }
        other => Err(ApiError::invalid_request(format!(
            "invalid directory mode '{other}'"
        ))),
    }
}
