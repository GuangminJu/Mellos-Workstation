use std::collections::BTreeMap;
use std::fmt::Write as _;

use mellos_core::data::identity::{BossTrigger, Envelope, SenderIdentity, SystemEventKind};
use mellos_core::data::node::NodeId;
use mellos_core::data::paths::RelFilePath;
use mellos_core::data::text::NonEmptyText;
use mellos_core::data::thought::{
    NodeGateState, Thought, ThoughtId, ThoughtLevel, ThoughtStatus,
};
use mellos_core::data::timestamp::TimestampMs;
use mellos_core::data::waiver::{
    BossApprovalProof, Waiver, WaiverId, WaiverRequest, WaiverRequestParams,
};
use mellos_core::data::work_order::{WorkOrder, WorkOrderId};
use mellos_core::rules::pulse_routing::{
    SoftPauseDecision, compute_tree_pulses, evaluate_soft_pause, sync_recipients_on_boss_ruling,
};
use mellos_core::rules::voice_policy::VoiceEvent;
use mellos_core::rules::work_order_transition::{WorkOrderEvent, transition_work_order};
use mellos_store::approvals::{ApprovalRepository, WaiverRecordState};
use mellos_store::thoughts::{
    ConflictRulingAction, ConflictRulingRecord, ThoughtReplyRecord, ThoughtRepository,
};
use mellos_store::timeline::{
    DecisionTimelineEntry, TimelineEntryId, TimelineEventKind, TimelineRepository,
};
use mellos_store::work_orders::WorkOrderRepository;
use mellos_store::workspaces::WorkspaceId;
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::api_error::{ApiError, ApiErrorCode};
use crate::boss_actions::resolve_attachment_paths;
use crate::dto::{ThoughtDto, TimelineEntryDto, WaiverDto, WorkOrderDto};
use crate::events::ServerEvent;
use crate::id_gen::{generate_non_empty_id, generate_prefixed_id, now_timestamp_ms};
use crate::orchestrator::{BossInboxEvent, Orchestrator};
use crate::session_lifecycle::load_branch_thoughts_and_orders;
use crate::workspace_loader::{append_decision_md, write_waivers_toml};

#[derive(Debug, Clone, Default, Deserialize)]
pub struct ThoughtsQuery {
    pub node_id: Option<String>,
    pub level: Option<String>,
    pub status: Option<String>,
    pub limit: Option<usize>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ThoughtsListResponse {
    pub thoughts: Vec<ThoughtDto>,
    pub next_cursor: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct ReplyThoughtRequest {
    pub message: String,
    #[serde(default = "default_true")]
    pub lift_soft_pause: bool,
    #[serde(default)]
    pub attachment_ids: Vec<String>,
    #[serde(default = "default_true")]
    pub cc_parent: bool,
}

const fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, Serialize)]
pub struct ReplyThoughtResponse {
    pub thought: ThoughtDto,
    pub cc_notified_nodes: Vec<NodeId>,
    pub timeline_entry_id: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct ResolveThoughtRequest {
    pub status: String,
    pub resolution: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct ResolveThoughtResponse {
    pub thought: ThoughtDto,
}

#[derive(Debug, Clone, Deserialize)]
pub struct ConflictWaiverSpec {
    pub rule: String,
    pub reason: Option<String>,
    pub expires_at: String,
    pub scope_files: Vec<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct RuleConflictRequest {
    pub ruling: String,
    pub action: String,
    pub work_order_id: Option<String>,
    #[serde(default)]
    pub attachment_ids: Vec<String>,
    pub waiver_spec: Option<ConflictWaiverSpec>,
}

#[derive(Debug, Clone, Serialize)]
pub struct RuleConflictResponse {
    pub thought: ThoughtDto,
    pub updated_order: Option<WorkOrderDto>,
    pub created_waiver: Option<WaiverDto>,
    pub notified_nodes: Vec<NodeId>,
    pub timeline_entry_id: String,
}

struct ThoughtReplyApplied {
    branch: NonEmptyText,
    tree: mellos_core::data::tree::TreeTopology,
    cc_nodes: Vec<NodeId>,
    image_paths: Vec<NonEmptyText>,
    runtime_evt: Option<ServerEvent>,
}

impl Orchestrator {
    /// Lists thoughts for a workspace branch (`GET /api/v1/workspaces/:id/thoughts`).
    pub fn list_thoughts(
        &self,
        workspace_id: &WorkspaceId,
        query: &ThoughtsQuery,
    ) -> Result<ThoughtsListResponse, ApiError> {
        let (branch, tree) = self.with_workspace(workspace_id, |ws| {
            Ok((ws.branch.clone(), ws.config.topology.clone()))
        })?;
        let (thoughts, orders) = load_branch_thoughts_and_orders(self, workspace_id, &branch)?;
        let orders_map: BTreeMap<WorkOrderId, WorkOrder> =
            orders.into_iter().map(|o| (o.id().clone(), o)).collect();

        let limit = query.limit.unwrap_or(50).min(200);
        let mut dtos = Vec::new();
        for t in &thoughts {
            if let Some(nid) = &query.node_id
                && t.node_id().as_str() != nid
            {
                continue;
            }
            if let Some(lvl) = &query.level
                && t.level().as_str() != lvl
            {
                continue;
            }
            let st_str = match t.status() {
                ThoughtStatus::Open => "open",
                ThoughtStatus::Watchlist => "watchlist",
                ThoughtStatus::Resolved { .. } => "resolved",
            };
            if let Some(st) = &query.status
                && st_str != st
            {
                continue;
            }
            let latest_reply = {
                let conn = self
                    .store
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                ThoughtRepository::new(conn.conn())
                    .list_replies(t.id())?
                    .last()
                    .map(|r| r.message.as_str().to_owned())
            };
            let rel_order = t.related_order_id().and_then(|oid| orders_map.get(oid));
            dtos.push(ThoughtDto::from_domain(
                t,
                workspace_id,
                branch.as_str(),
                &tree,
                rel_order,
                latest_reply,
            ));
            if dtos.len() >= limit {
                break;
            }
        }

        Ok(ThoughtsListResponse {
            thoughts: dtos,
            next_cursor: None,
        })
    }

    /// BOSS 1-line guidance reply to a thought (`POST /thoughts/:tid/reply`).
    pub fn reply_thought(
        &self,
        workspace_id: &WorkspaceId,
        raw_thought_id: &str,
        req: &ReplyThoughtRequest,
    ) -> Result<ReplyThoughtResponse, ApiError> {
        let tid = ThoughtId::parse(raw_thought_id)
            .map_err(|err| ApiError::invalid_request(format!("invalid thought_id: {err}")))?;
        let message = NonEmptyText::parse(&req.message)
            .map_err(|_| ApiError::invalid_request("reply message cannot be empty"))?;
        let now = now_timestamp_ms();

        let (thought, related_order) =
            self.store_thought_reply(workspace_id, &tid, &message, &req.attachment_ids, now)?;
        let applied = self.apply_thought_reply_to_workspace(
            workspace_id,
            &thought,
            &tid,
            &message,
            &req.attachment_ids,
            req.lift_soft_pause,
            req.cc_parent,
            now,
        )?;
        self.deliver_reply_envelopes(
            workspace_id,
            &thought,
            &tid,
            &message,
            &applied.image_paths,
            &applied.cc_nodes,
            now,
        );

        let tl_id = generate_prefixed_id("tl");
        let entry = DecisionTimelineEntry {
            id: TimelineEntryId::parse(&tl_id).expect("valid id"),
            workspace_id: workspace_id.clone(),
            branch: applied.branch.clone(),
            node_id: thought.node_id().clone(),
            kind: TimelineEventKind::BossRuling,
            summary: message.clone(),
            thought_id: Some(tid),
            work_order_id: thought.related_order_id().cloned(),
            group_id: related_order.as_ref().and_then(|o| o.group_id().cloned()),
            waiver_id: None,
            commit_hash: None,
            actor_label: NonEmptyText::parse("BOSS:brief_card").expect("literal"),
            created_at: now,
        };
        {
            let conn = self
                .store
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            TimelineRepository::new(conn.conn()).append(&entry)?;
        }

        let dto = ThoughtDto::from_domain(
            &thought,
            workspace_id,
            applied.branch.as_str(),
            &applied.tree,
            related_order.as_ref(),
            Some(message.as_str().to_owned()),
        );
        let _ = self.events.publish(
            workspace_id.clone(),
            ServerEvent::ThoughtUpdated {
                thought: Box::new(dto.clone()),
            },
        );
        if let Some(evt) = applied.runtime_evt {
            let _ = self.events.publish(workspace_id.clone(), evt);
        }
        let _ = self.events.publish(
            workspace_id.clone(),
            ServerEvent::TimelineAppended {
                entry: Box::new(TimelineEntryDto::from(&entry)),
            },
        );

        Ok(ReplyThoughtResponse {
            thought: dto,
            cc_notified_nodes: applied.cc_nodes,
            timeline_entry_id: tl_id,
        })
    }

    fn store_thought_reply(
        &self,
        workspace_id: &WorkspaceId,
        tid: &ThoughtId,
        message: &NonEmptyText,
        attachment_ids: &[String],
        now: TimestampMs,
    ) -> Result<(Thought, Option<WorkOrder>), ApiError> {
        let conn = self
            .store
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let thought = ThoughtRepository::new(conn.conn())
            .get_in_workspace(workspace_id, tid)?
            .ok_or_else(|| {
                ApiError::not_found(
                    ApiErrorCode::ThoughtNotFound,
                    format!("thought '{tid}' not found"),
                )
            })?;
        let order = match thought.related_order_id() {
            Some(oid) => WorkOrderRepository::new(conn.conn()).get_in_workspace(workspace_id, oid)?,
            None => None,
        };
        let att_ids = attachment_ids
            .iter()
            .filter_map(|s| NonEmptyText::parse(s).ok())
            .collect();
        ThoughtRepository::new(conn.conn()).add_reply(&ThoughtReplyRecord {
            id: generate_non_empty_id("rpl"),
            workspace_id: workspace_id.clone(),
            thought_id: tid.clone(),
            sender_role: NonEmptyText::parse("boss").expect("literal"),
            message: message.clone(),
            attachment_ids: att_ids,
            created_at: now,
        })?;
        Ok((thought, order))
    }

    #[allow(clippy::too_many_arguments)]
    fn apply_thought_reply_to_workspace(
        &self,
        workspace_id: &WorkspaceId,
        thought: &Thought,
        tid: &ThoughtId,
        message: &NonEmptyText,
        attachment_ids: &[String],
        lift_soft_pause: bool,
        cc_parent: bool,
        now: TimestampMs,
    ) -> Result<ThoughtReplyApplied, ApiError> {
        self.with_workspace_mut(workspace_id, |ws| {
            let image_paths = resolve_attachment_paths(ws, attachment_ids);
            let mut runtime_evt = None;
            if lift_soft_pause
                && let Some(live) = ws.nodes_runtime.get_mut(thought.node_id())
                && matches!(&live.gate_state, NodeGateState::SoftPaused { thought_id, .. } if thought_id == tid)
            {
                live.gate_state = NodeGateState::Open;
                runtime_evt = Some(ServerEvent::NodeRuntimeChanged {
                    node_id: thought.node_id().clone(),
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
                });
                self.sync_terminal_pause_state(ws, thought.node_id());
                self.persist_node_session(ws, thought.node_id(), now)?;
            }

            if let Some(live) = ws.nodes_runtime.get_mut(thought.node_id()) {
                live.boss_inbox.push(BossInboxEvent {
                    id: generate_prefixed_id("bev"),
                    message: message.as_str().to_owned(),
                    trigger: BossTrigger::BriefCard,
                    created_at: now,
                });
            }

            let mut cc_nodes = Vec::new();
            if cc_parent
                && let Some(parent) = ws.config.topology.parent_of(thought.node_id()).cloned()
            {
                cc_nodes.push(parent.clone());
                if let Some(plive) = ws.nodes_runtime.get_mut(&parent) {
                    plive.boss_inbox.push(BossInboxEvent {
                        id: generate_prefixed_id("bev"),
                        message: format!(
                            "[CC BOSS reply to {}]: {}",
                            thought.node_id(),
                            message.as_str()
                        ),
                        trigger: BossTrigger::BriefCard,
                        created_at: now,
                    });
                }
            }
            Ok(ThoughtReplyApplied {
                branch: ws.branch.clone(),
                tree: ws.config.topology.clone(),
                cc_nodes,
                image_paths,
                runtime_evt,
            })
        })
    }

    #[allow(clippy::too_many_arguments)]
    fn deliver_reply_envelopes(
        &self,
        workspace_id: &WorkspaceId,
        thought: &Thought,
        tid: &ThoughtId,
        message: &NonEmptyText,
        image_paths: &[NonEmptyText],
        cc_nodes: &[NodeId],
        now: TimestampMs,
    ) {
        let boss_env = Envelope {
            sender: SenderIdentity::boss(BossTrigger::BriefCard, None),
            recipient: thought.node_id().clone(),
            body: message.clone(),
            active_order_id: thought.related_order_id().cloned(),
            image_attachments: image_paths.to_vec(),
            created_at: now,
        };
        let _ = self.deliver_envelope_to_live_pty(workspace_id, thought.node_id(), &boss_env);

        for cc_id in cc_nodes {
            let cc_env = Envelope {
                sender: SenderIdentity::system(SystemEventKind::BossOverrideCc),
                recipient: cc_id.clone(),
                body: NonEmptyText::parse(&format!(
                    "BOSS replied to {} thought {tid}: {}",
                    thought.node_id(),
                    message.as_str()
                ))
                .expect("non-empty"),
                active_order_id: thought.related_order_id().cloned(),
                image_attachments: Vec::new(),
                created_at: now,
            };
            let _ = self.deliver_envelope_to_live_pty(workspace_id, cc_id, &cc_env);
        }
    }

    /// Marks a thought as `resolved` or `watchlist` (`POST /thoughts/:tid/resolve`).
    pub fn resolve_thought_boss(
        &self,
        workspace_id: &WorkspaceId,
        raw_thought_id: &str,
        req: &ResolveThoughtRequest,
    ) -> Result<ResolveThoughtResponse, ApiError> {
        let tid = ThoughtId::parse(raw_thought_id)
            .map_err(|err| ApiError::invalid_request(format!("invalid thought_id: {err}")))?;
        let now = now_timestamp_ms();
        let next_status = match req.status.trim() {
            "resolved" => {
                let res = NonEmptyText::parse(&req.resolution)
                    .map_err(|_| ApiError::invalid_request("resolution cannot be empty"))?;
                ThoughtStatus::Resolved {
                    resolution: res,
                    resolved_at: now,
                }
            }
            "watchlist" => ThoughtStatus::Watchlist,
            other => {
                return Err(ApiError::invalid_request(format!(
                    "invalid thought status '{other}' (expected 'resolved' or 'watchlist')"
                )));
            }
        };

        let (updated_thought, related_order) = {
            let conn = self
                .store
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let repo = ThoughtRepository::new(conn.conn());
            let _ = repo.get_in_workspace(workspace_id, &tid)?.ok_or_else(|| {
                ApiError::not_found(
                    ApiErrorCode::ThoughtNotFound,
                    format!("thought '{tid}' not found"),
                )
            })?;
            repo.update_status(&tid, &next_status, now)?;
            let updated = repo
                .get_in_workspace(workspace_id, &tid)?
                .expect("updated thought exists");
            let order = match updated.related_order_id() {
                Some(oid) => WorkOrderRepository::new(conn.conn()).get_in_workspace(workspace_id, oid)?,
                None => None,
            };
            (updated, order)
        };

        let (branch, tree, runtime_evt) = self.with_workspace_mut(workspace_id, |ws| {
            let mut runtime_evt = None;
            if matches!(next_status, ThoughtStatus::Resolved { .. })
                && let Some(live) = ws.nodes_runtime.get_mut(updated_thought.node_id())
                && matches!(&live.gate_state, NodeGateState::SoftPaused { thought_id, .. } if thought_id == &tid)
            {
                live.gate_state = NodeGateState::Open;
                runtime_evt = Some(ServerEvent::NodeRuntimeChanged {
                    node_id: updated_thought.node_id().clone(),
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
                });
                self.sync_terminal_pause_state(ws, updated_thought.node_id());
                self.persist_node_session(ws, updated_thought.node_id(), now)?;
            }

            let active_thoughts = {
                let conn = self
                    .store
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                ThoughtRepository::new(conn.conn())
                    .list_active_for_pulse_recovery(&ws.id, &ws.branch)?
            };
            let pulses = compute_tree_pulses(&ws.config.topology, &active_thoughts);
            self.emit_pulse_changed(ws, updated_thought.node_id(), &pulses);

            Ok((ws.branch.clone(), ws.config.topology.clone(), runtime_evt))
        })?;

        let dto = ThoughtDto::from_domain(
            &updated_thought,
            workspace_id,
            branch.as_str(),
            &tree,
            related_order.as_ref(),
            None,
        );
        let _ = self.events.publish(
            workspace_id.clone(),
            ServerEvent::ThoughtUpdated {
                thought: Box::new(dto.clone()),
            },
        );
        if let Some(evt) = runtime_evt {
            let _ = self.events.publish(workspace_id.clone(), evt);
        }

        Ok(ResolveThoughtResponse { thought: dto })
    }

    /// Executes the Conflict Comparison Card BOSS ruling (`POST /thoughts/:tid/rule-conflict`).
    pub fn rule_conflict(
        &self,
        workspace_id: &WorkspaceId,
        raw_thought_id: &str,
        req: RuleConflictRequest,
    ) -> Result<RuleConflictResponse, ApiError> {
        let (tid, ruling_text, action) = parse_conflict_ruling_request(raw_thought_id, &req)?;
        let now = now_timestamp_ms();
        let (branch, repo_root, tree, max_rounds, image_paths) =
            self.with_workspace(workspace_id, |ws| {
                let imgs = resolve_attachment_paths(ws, &req.attachment_ids);
                Ok((
                    ws.branch.clone(),
                    ws.repo_root.clone(),
                    ws.config.topology.clone(),
                    ws.config.project.governance.max_order_rounds,
                    imgs,
                ))
            })?;
        let (thought, existing_order) =
            self.load_thought_and_order(workspace_id, &tid, req.work_order_id.as_deref())?;
        let boss_sender = SenderIdentity::boss(BossTrigger::ConflictRuling, None);

        let updated_order = self.maybe_supersede_conflict_order(
            existing_order.as_ref(),
            action,
            &boss_sender,
            &ruling_text,
            max_rounds,
            now,
        )?;
        let (created_waiver_id, created_waiver_dto) = self.maybe_grant_conflict_waiver(
            workspace_id,
            &repo_root,
            thought.node_id(),
            &boss_sender,
            &ruling_text,
            req.waiver_spec,
            now,
        )?;

        let sync_plan =
            sync_recipients_on_boss_ruling(&tree, thought.node_id(), updated_order.as_ref());
        let notified_nodes = collect_notified_nodes(&sync_plan);

        let (updated_thought, timeline_entry) = self.persist_conflict_ruling_records(
            workspace_id,
            &branch,
            &thought,
            updated_order.as_ref(),
            created_waiver_id,
            action,
            &ruling_text,
            &notified_nodes,
            now,
        )?;
        let decision_line = append_conflict_decisions_to_disk(
            &repo_root, &tree, thought.node_id(), &notified_nodes, action, &ruling_text, now,
        );
        let runtime_evt = self.apply_conflict_ruling_in_memory(
            workspace_id, thought.node_id(), &notified_nodes, &ruling_text, &decision_line, now,
        )?;
        self.deliver_conflict_ruling_envelopes(
            workspace_id, &boss_sender, thought.node_id(), &sync_plan.primary_target,
            &sync_plan.cc_recipients, action, &ruling_text, &image_paths, updated_order.as_ref(), now,
        );

        let thought_dto = ThoughtDto::from_domain(
            &updated_thought, workspace_id, branch.as_str(), &tree, updated_order.as_ref(),
            Some(ruling_text.as_str().to_owned()),
        );
        let order_dto = updated_order
            .as_ref()
            .map(|o| WorkOrderDto::from_domain(o, workspace_id, branch.as_str(), max_rounds.get()));
        self.broadcast_conflict_ruling_events(
            workspace_id, &thought_dto, order_dto.as_ref(), runtime_evt, &timeline_entry,
        );

        Ok(RuleConflictResponse {
            thought: thought_dto,
            updated_order: order_dto,
            created_waiver: created_waiver_dto,
            notified_nodes,
            timeline_entry_id: timeline_entry.id.as_str().to_owned(),
        })
    }

    fn load_thought_and_order(
        &self,
        workspace_id: &WorkspaceId,
        tid: &ThoughtId,
        work_order_override: Option<&str>,
    ) -> Result<(Thought, Option<WorkOrder>), ApiError> {
        let conn = self
            .store
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let thought = ThoughtRepository::new(conn.conn())
            .get_in_workspace(workspace_id, tid)?
            .ok_or_else(|| {
                ApiError::not_found(
                    ApiErrorCode::ThoughtNotFound,
                    format!("thought '{tid}' not found"),
                )
            })?;
        let order_id = match work_order_override {
            Some(raw) => Some(
                WorkOrderId::parse(raw).map_err(|err| {
                    ApiError::invalid_request(format!("invalid work_order_id: {err}"))
                })?,
            ),
            None => thought.related_order_id().cloned(),
        };
        let order = match order_id {
            Some(oid) => WorkOrderRepository::new(conn.conn()).get_in_workspace(workspace_id, &oid)?,
            None => None,
        };
        Ok((thought, order))
    }

    fn maybe_supersede_conflict_order(
        &self,
        existing: Option<&WorkOrder>,
        action: ConflictRulingAction,
        boss_sender: &SenderIdentity,
        ruling_text: &NonEmptyText,
        max_rounds: std::num::NonZeroU8,
        now: TimestampMs,
    ) -> Result<Option<WorkOrder>, ApiError> {
        let Some(order) = existing else {
            return Ok(None);
        };
        if matches!(
            action,
            ConflictRulingAction::OverrideParent | ConflictRulingAction::ReScope
        ) && !order.state().is_terminal()
        {
            let outcome = transition_work_order(
                order,
                WorkOrderEvent::SupersededByBoss {
                    sender: boss_sender.clone(),
                    ruling_summary: ruling_text.clone(),
                    at: now,
                },
                max_rounds,
            )
            .map_err(|err| ApiError::invalid_request(err.to_string()))?;
            let conn = self
                .store
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            WorkOrderRepository::new(conn.conn()).update(&outcome.updated)?;
            return Ok(Some(outcome.updated));
        }
        Ok(Some(order.clone()))
    }

    #[allow(clippy::too_many_arguments)]
    fn maybe_grant_conflict_waiver(
        &self,
        workspace_id: &WorkspaceId,
        repo_root: &mellos_core::data::paths::RepoRoot,
        node_id: &NodeId,
        boss_sender: &SenderIdentity,
        ruling_text: &NonEmptyText,
        waiver_spec: Option<ConflictWaiverSpec>,
        now: TimestampMs,
    ) -> Result<(Option<WaiverId>, Option<WaiverDto>), ApiError> {
        let Some(spec) = waiver_spec else {
            return Ok((None, None));
        };
        let waiver = build_boss_conflict_waiver(node_id, boss_sender, ruling_text, spec, now)?;
        let all_approved = {
            let conn = self
                .store
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let repo = ApprovalRepository::new(conn.conn());
            repo.insert_approved_waiver(workspace_id, &waiver, now)?;
            repo.list_active_waivers(workspace_id, now)?
        };
        write_waivers_toml(repo_root, &all_approved)
            .map_err(|err| ApiError::internal(err.to_string()))?;
        let wid = waiver.id().clone();
        let dto = WaiverDto::from_record(
            &mellos_store::approvals::WaiverRecord {
                workspace_id: workspace_id.clone(),
                state: WaiverRecordState::Approved { waiver },
            },
            now,
        );
        Ok((Some(wid), Some(dto)))
    }

    #[allow(clippy::too_many_arguments)]
    fn persist_conflict_ruling_records(
        &self,
        workspace_id: &WorkspaceId,
        branch: &NonEmptyText,
        thought: &Thought,
        updated_order: Option<&WorkOrder>,
        created_waiver_id: Option<WaiverId>,
        action: ConflictRulingAction,
        ruling_text: &NonEmptyText,
        notified_nodes: &[NodeId],
        now: TimestampMs,
    ) -> Result<(Thought, DecisionTimelineEntry), ApiError> {
        let resolved_status = ThoughtStatus::Resolved {
            resolution: ruling_text.clone(),
            resolved_at: now,
        };
        let tl_id = generate_prefixed_id("tl");
        let timeline_entry = DecisionTimelineEntry {
            id: TimelineEntryId::parse(&tl_id).expect("valid id"),
            workspace_id: workspace_id.clone(),
            branch: branch.clone(),
            node_id: thought.node_id().clone(),
            kind: TimelineEventKind::ConflictRuled,
            summary: ruling_text.clone(),
            thought_id: Some(thought.id().clone()),
            work_order_id: updated_order.map(|o| o.id().clone()),
            group_id: updated_order.and_then(|o| o.group_id().cloned()),
            waiver_id: created_waiver_id,
            commit_hash: None,
            actor_label: NonEmptyText::parse("BOSS:conflict_ruling").expect("literal"),
            created_at: now,
        };

        let conn = self
            .store
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let t_repo = ThoughtRepository::new(conn.conn());
        t_repo.update_status(thought.id(), &resolved_status, now)?;
        t_repo.record_conflict_ruling(&ConflictRulingRecord {
            id: generate_non_empty_id("rul"),
            workspace_id: workspace_id.clone(),
            branch: branch.clone(),
            thought_id: thought.id().clone(),
            work_order_id: updated_order.map(|o| o.id().clone()),
            action,
            ruling: ruling_text.clone(),
            notified_nodes: notified_nodes.to_vec(),
            created_at: now,
        })?;
        TimelineRepository::new(conn.conn()).append(&timeline_entry)?;
        let updated = t_repo
            .get_in_workspace(workspace_id, thought.id())?
            .expect("resolved thought exists");
        Ok((updated, timeline_entry))
    }

    fn apply_conflict_ruling_in_memory(
        &self,
        workspace_id: &WorkspaceId,
        ruled_node: &NodeId,
        notified_nodes: &[NodeId],
        ruling_text: &NonEmptyText,
        decision_line: &str,
        now: TimestampMs,
    ) -> Result<Option<ServerEvent>, ApiError> {
        self.with_workspace_mut(workspace_id, |ws| {
            let mut rt_evt = None;
            if let Some(live) = ws.nodes_runtime.get_mut(ruled_node)
                && matches!(live.gate_state, NodeGateState::SoftPaused { .. })
            {
                live.gate_state = NodeGateState::Open;
                rt_evt = Some(ServerEvent::NodeRuntimeChanged {
                    node_id: ruled_node.clone(),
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
                });
                self.sync_terminal_pause_state(ws, ruled_node);
                self.persist_node_session(ws, ruled_node, now)?;
            }

            for nid in notified_nodes {
                if let Some(live) = ws.nodes_runtime.get_mut(nid) {
                    live.boss_inbox.push(BossInboxEvent {
                        id: generate_prefixed_id("bev"),
                        message: ruling_text.as_str().to_owned(),
                        trigger: BossTrigger::ConflictRuling,
                        created_at: now,
                    });
                }
                if let Some(docs) = ws.config.node_docs.get_mut(nid) {
                    let _ = write!(docs.decisions_md, "\n- {decision_line}\n");
                }
            }

            let active_thoughts = {
                let conn = self
                    .store
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                ThoughtRepository::new(conn.conn())
                    .list_active_for_pulse_recovery(&ws.id, &ws.branch)?
            };
            let pulses = compute_tree_pulses(&ws.config.topology, &active_thoughts);
            self.emit_pulse_changed(ws, ruled_node, &pulses);
            Ok(rt_evt)
        })
    }

    #[allow(clippy::too_many_arguments)]
    fn deliver_conflict_ruling_envelopes(
        &self,
        workspace_id: &WorkspaceId,
        boss_sender: &SenderIdentity,
        ruled_node: &NodeId,
        primary_target: &NodeId,
        cc_recipients: &[NodeId],
        action: ConflictRulingAction,
        ruling_text: &NonEmptyText,
        image_paths: &[NonEmptyText],
        updated_order: Option<&WorkOrder>,
        now: TimestampMs,
    ) {
        let primary_env = Envelope {
            sender: boss_sender.clone(),
            recipient: primary_target.clone(),
            body: ruling_text.clone(),
            active_order_id: updated_order.map(|o| o.id().clone()),
            image_attachments: image_paths.to_vec(),
            created_at: now,
        };
        let _ = self.deliver_envelope_to_live_pty(workspace_id, primary_target, &primary_env);
        for cc_node in cc_recipients {
            let cc_env = Envelope {
                sender: SenderIdentity::system(SystemEventKind::BossOverrideCc),
                recipient: cc_node.clone(),
                body: NonEmptyText::parse(&format!(
                    "BOSS conflict ruling ({}) on '{ruled_node}': {}",
                    action.as_str(),
                    ruling_text.as_str()
                ))
                .expect("non-empty"),
                active_order_id: updated_order.map(|o| o.id().clone()),
                image_attachments: Vec::new(),
                created_at: now,
            };
            let _ = self.deliver_envelope_to_live_pty(workspace_id, cc_node, &cc_env);
        }
    }

    fn broadcast_conflict_ruling_events(
        &self,
        workspace_id: &WorkspaceId,
        thought_dto: &ThoughtDto,
        order_dto: Option<&WorkOrderDto>,
        runtime_evt: Option<ServerEvent>,
        timeline_entry: &DecisionTimelineEntry,
    ) {
        let _ = self.events.publish(
            workspace_id.clone(),
            ServerEvent::ThoughtUpdated {
                thought: Box::new(thought_dto.clone()),
            },
        );
        if let Some(odto) = order_dto {
            let _ = self.events.publish(
                workspace_id.clone(),
                ServerEvent::WorkOrderChanged {
                    order: Box::new(odto.clone()),
                },
            );
        }
        if let Some(evt) = runtime_evt {
            let _ = self.events.publish(workspace_id.clone(), evt);
        }
        let _ = self.events.publish(
            workspace_id.clone(),
            ServerEvent::TimelineAppended {
                entry: Box::new(TimelineEntryDto::from(timeline_entry)),
            },
        );
    }

    /// Persists a newly created `Thought`, evaluates Soft-Pause + Voice + Pulse bubbling,
    /// records causal timeline for Yellow/Red alerts, and broadcasts WS events.
    pub(crate) fn persist_and_broadcast_thought(
        &self,
        workspace_id: &WorkspaceId,
        thought: &Thought,
        related_order: Option<&WorkOrder>,
    ) -> Result<(ThoughtDto, bool, bool), ApiError> {
        let now = thought.created_at();
        let (branch, tree, soft_paused, voice_queued, runtime_evt) =
            self.apply_new_thought_to_workspace(workspace_id, thought, now)?;

        if thought.level() != ThoughtLevel::Note {
            self.append_thought_timeline_entry(workspace_id, &branch, thought, related_order, now)?;
        }

        let dto = ThoughtDto::from_domain(
            thought,
            workspace_id,
            branch.as_str(),
            &tree,
            related_order,
            None,
        );
        let _ = self.events.publish(
            workspace_id.clone(),
            ServerEvent::ThoughtAdded {
                thought: Box::new(dto.clone()),
            },
        );
        if let Some(evt) = runtime_evt {
            let _ = self.events.publish(workspace_id.clone(), evt);
        }

        Ok((dto, soft_paused, voice_queued))
    }

    fn apply_new_thought_to_workspace(
        &self,
        workspace_id: &WorkspaceId,
        thought: &Thought,
        now: TimestampMs,
    ) -> Result<(NonEmptyText, mellos_core::data::tree::TreeTopology, bool, bool, Option<ServerEvent>), ApiError> {
        self.with_workspace_mut(workspace_id, |ws| {
            let branch = ws.branch.clone();
            {
                let conn = self
                    .store
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                ThoughtRepository::new(conn.conn()).insert(&ws.id, &branch, thought)?;
            }

            let mut soft_paused = false;
            let mut runtime_evt = None;
            let decision = evaluate_soft_pause(
                thought,
                ws.participation_mode,
                ws.config.project.governance.soft_pause_on_red,
            );
            if let SoftPauseDecision::TriggerSoftPause { thought_id, reason } = decision {
                soft_paused = true;
                if let Some(live) = ws.nodes_runtime.get_mut(thought.node_id()) {
                    live.gate_state = NodeGateState::SoftPaused { thought_id, reason };
                    runtime_evt = Some(ServerEvent::NodeRuntimeChanged {
                        node_id: thought.node_id().clone(),
                        branch: branch.as_str().to_owned(),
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
                    });
                    self.sync_terminal_pause_state(ws, thought.node_id());
                    self.persist_node_session(ws, thought.node_id(), now)?;
                }
            }

            let active_thoughts = {
                let conn = self
                    .store
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                ThoughtRepository::new(conn.conn())
                    .list_active_for_pulse_recovery(&ws.id, &branch)?
            };
            let pulses = compute_tree_pulses(&ws.config.topology, &active_thoughts);
            self.emit_pulse_changed(ws, thought.node_id(), &pulses);

            let (display_name, node_watched) = ws
                .config
                .topology
                .get(thought.node_id())
                .map_or_else(
                    || (NonEmptyText::parse(thought.node_id().as_str()).expect("non-empty"), false),
                    |n| (n.display_name().clone(), n.watch_voice()),
                );
            let voice_evt = VoiceEvent::ThoughtPosted {
                node_id: thought.node_id().clone(),
                display_name,
                level: thought.level(),
                summary: thought.summary().clone(),
                node_watched,
            };
            let voice_queued = self.trigger_voice_event(ws, &voice_evt, now);

            Ok((
                branch,
                ws.config.topology.clone(),
                soft_paused,
                voice_queued,
                runtime_evt,
            ))
        })
    }

    fn append_thought_timeline_entry(
        &self,
        workspace_id: &WorkspaceId,
        branch: &NonEmptyText,
        thought: &Thought,
        related_order: Option<&WorkOrder>,
        now: TimestampMs,
    ) -> Result<(), ApiError> {
        let entry = DecisionTimelineEntry {
            id: TimelineEntryId::parse(&generate_prefixed_id("tl")).expect("valid id"),
            workspace_id: workspace_id.clone(),
            branch: branch.clone(),
            node_id: thought.node_id().clone(),
            kind: TimelineEventKind::ThoughtRaised,
            summary: thought.summary().clone(),
            thought_id: Some(thought.id().clone()),
            work_order_id: thought.related_order_id().cloned(),
            group_id: related_order.and_then(|o| o.group_id().cloned()),
            waiver_id: None,
            commit_hash: None,
            actor_label: NonEmptyText::parse(&format!("PEER:{}", thought.node_id()))
                .expect("non-empty"),
            created_at: now,
        };
        {
            let conn = self
                .store
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            TimelineRepository::new(conn.conn()).append(&entry)?;
        }
        let _ = self.events.publish(
            workspace_id.clone(),
            ServerEvent::TimelineAppended {
                entry: Box::new(TimelineEntryDto::from(&entry)),
            },
        );
        Ok(())
    }
}

fn collect_notified_nodes(
    sync_plan: &mellos_core::rules::pulse_routing::BossRulingSyncPlan,
) -> Vec<NodeId> {
    let mut nodes = sync_plan.cc_recipients.clone();
    if !nodes.contains(&sync_plan.primary_target) {
        nodes.push(sync_plan.primary_target.clone());
    }
    nodes
}

fn append_conflict_decisions_to_disk(
    repo_root: &mellos_core::data::paths::RepoRoot,
    tree: &mellos_core::data::tree::TreeTopology,
    ruled_node: &NodeId,
    notified_nodes: &[NodeId],
    action: ConflictRulingAction,
    ruling_text: &NonEmptyText,
    now: TimestampMs,
) -> String {
    let decision_line = format!(
        "[{}] BOSS ruling ({}) on `{ruled_node}`: {}",
        now.to_rfc3339(),
        action.as_str(),
        ruling_text.as_str()
    );
    for nid in notified_nodes {
        if let Some(node) = tree.get(nid) {
            let _ = append_decision_md(repo_root, node.dir(), &decision_line);
        }
    }
    decision_line
}

fn parse_conflict_ruling_request(
    raw_thought_id: &str,
    req: &RuleConflictRequest,
) -> Result<(ThoughtId, NonEmptyText, ConflictRulingAction), ApiError> {
    let tid = ThoughtId::parse(raw_thought_id)
        .map_err(|err| ApiError::invalid_request(format!("invalid thought_id: {err}")))?;
    let ruling_text = NonEmptyText::parse(&req.ruling)
        .map_err(|_| ApiError::invalid_request("ruling cannot be empty"))?;
    let action = ConflictRulingAction::parse(&req.action).ok_or_else(|| {
        ApiError::invalid_request(format!("invalid conflict ruling action '{}'", req.action))
    })?;
    if action == ConflictRulingAction::GrantWaiver && req.waiver_spec.is_none() {
        return Err(ApiError::invalid_request(
            "waiver_spec is required when action is 'grant_waiver'",
        ));
    }
    if action != ConflictRulingAction::GrantWaiver && req.waiver_spec.is_some() {
        return Err(ApiError::invalid_request(
            "waiver_spec must be null unless action is 'grant_waiver'",
        ));
    }
    Ok((tid, ruling_text, action))
}

fn build_boss_conflict_waiver(
    node_id: &NodeId,
    boss_sender: &SenderIdentity,
    ruling_text: &NonEmptyText,
    spec: ConflictWaiverSpec,
    now: TimestampMs,
) -> Result<Waiver, ApiError> {
    let rule = NonEmptyText::parse(&spec.rule)
        .map_err(|_| ApiError::invalid_request("waiver_spec.rule cannot be empty"))?;
    let reason = match spec.reason {
        Some(raw) if !raw.trim().is_empty() => NonEmptyText::parse(&raw)
            .map_err(|_| ApiError::invalid_request("waiver_spec.reason cannot be blank"))?,
        _ => ruling_text.clone(),
    };
    let expires_at = TimestampMs::parse_rfc3339(&spec.expires_at)
        .map_err(|err| ApiError::invalid_request(format!("invalid waiver_spec.expires_at: {err}")))?;
    let scope_files: Vec<RelFilePath> = spec
        .scope_files
        .iter()
        .map(|f| {
            RelFilePath::parse(f)
                .map_err(|err| ApiError::invalid_request(format!("invalid scope_file '{f}': {err}")))
        })
        .collect::<Result<_, _>>()?;
    if scope_files.is_empty() {
        return Err(ApiError::invalid_request(
            "waiver_spec.scope_files must contain at least 1 file",
        ));
    }

    let request = WaiverRequest::new(WaiverRequestParams {
        id: WaiverId::parse(&generate_prefixed_id("wvr")).expect("valid wvr id"),
        node_id: node_id.clone(),
        rule,
        reason,
        scope_files,
        expires_at,
        requested_at: now,
    })
    .map_err(|err| ApiError::unprocessable(ApiErrorCode::InvalidRequest, err.to_string(), json!({})))?;

    let proof = BossApprovalProof::issue_by_boss(boss_sender, ruling_text.clone(), now)
        .map_err(|err| ApiError::internal(err.to_string()))?;
    Waiver::approve(request, proof)
        .map_err(|err| ApiError::unprocessable(ApiErrorCode::InvalidRequest, err.to_string(), json!({})))
}
