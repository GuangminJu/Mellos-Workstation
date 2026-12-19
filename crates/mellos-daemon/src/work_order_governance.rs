use std::collections::BTreeMap;
use std::path::PathBuf;

use mellos_core::data::identity::{Envelope, SenderIdentity};
use mellos_core::data::node::NodeId;
use mellos_core::data::paths::{RelDirPath, RelFilePath, RepoRoot};
use mellos_core::data::text::NonEmptyText;
use mellos_core::data::thought::{
    NodeGateState, Thought, ThoughtCategory, ThoughtId, ThoughtLevel, ThoughtParams, ThoughtStatus,
};
use mellos_core::data::timestamp::TimestampMs;
use mellos_core::data::waiver::Waiver;
use mellos_core::data::work_order::{
    NewWorkOrderParams, OrderGroupId, OrderKind, RejectionPayload, WorkOrder, WorkOrderId,
};
use mellos_core::rules::scope_gate::{ScopeGateOutcome, ScopeViolation, evaluate_full_scope_gate};
use mellos_core::rules::work_order_transition::{WorkOrderEvent, transition_work_order};
use mellos_metrics::cpp_plugin::audit_cpp_includes;
use mellos_store::timeline::{
    DecisionTimelineEntry, TimelineEntryId, TimelineEventKind, TimelineRepository,
};
use mellos_store::work_orders::{NewHistoryEntry, WorkOrderRepository};
use mellos_store::workspaces::WorkspaceId;
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::api_error::{ApiError, ApiErrorCode};
use crate::dto::{
    RejectionPayloadDto, ThoughtDto, TimelineEntryDto, WorkOrderDto, effective_git_mode,
};
use crate::events::ServerEvent;
use crate::git_ops::{
    commit_verified_files, list_working_tree_changed_files, resolve_node_git_root,
};
use crate::id_gen::{generate_prefixed_id, now_timestamp_ms};
use crate::metrics_collector::is_cpp_source_file;
use crate::orchestrator::Orchestrator;

#[derive(Debug, Clone, Default, Deserialize)]
pub struct OrdersQuery {
    pub node_id: Option<String>,
    pub group_id: Option<String>,
    pub state: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct OrderGroupSummaryDto {
    pub group_id: OrderGroupId,
    pub total: usize,
    pub completed: usize,
    pub blocked: usize,
    pub order_ids: Vec<WorkOrderId>,
}

#[derive(Debug, Clone, Serialize)]
pub struct OrdersListResponse {
    pub orders: Vec<WorkOrderDto>,
    pub groups: Vec<OrderGroupSummaryDto>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct CreateOrderRequest {
    pub from_node: String,
    pub to_node: String,
    pub group_id: Option<String>,
    pub title: String,
    pub intent: String,
    pub acceptance_criteria: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct CreateOrderResponse {
    pub order: WorkOrderDto,
}

#[derive(Debug, Clone, Deserialize)]
pub struct RespondOrderRequest {
    pub action: String,
    pub reason: Option<String>,
    pub rejection: Option<RejectionPayloadDto>,
}

#[derive(Debug, Clone, Serialize)]
pub struct RespondOrderResponse {
    pub order: WorkOrderDto,
    pub escalated_thought: Option<ThoughtDto>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct CompleteOrderRequest {
    pub summary: String,
    pub verification_notes: String,
    #[serde(default)]
    pub create_commit: bool,
    pub commit_message: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct CompleteOrderResponse {
    pub order: WorkOrderDto,
    pub scope_gate_passed: bool,
    pub commit_hash: Option<String>,
    pub timeline_entry_id: String,
}

struct ParsedOrderInput {
    from_node: NodeId,
    to_node: NodeId,
    group_id: Option<OrderGroupId>,
    title: NonEmptyText,
    intent: NonEmptyText,
    criteria: Vec<NonEmptyText>,
}

struct OrderCompletionContext {
    branch: NonEmptyText,
    git_root: RepoRoot,
    tree: mellos_core::data::tree::TreeTopology,
    max_rounds: std::num::NonZeroU8,
    gate_state: NodeGateState,
    waivers: Vec<Waiver>,
    node_dir: RelDirPath,
}

impl Orchestrator {
    /// Lists work orders and linked group progress summaries (`GET /orders`).
    pub fn list_orders(
        &self,
        workspace_id: &WorkspaceId,
        query: &OrdersQuery,
    ) -> Result<OrdersListResponse, ApiError> {
        let (branch, max_rounds) = self.with_workspace(workspace_id, |ws| {
            Ok((ws.branch.clone(), ws.config.project.governance.max_order_rounds.get()))
        })?;
        let orders = {
            let conn = self
                .store
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            WorkOrderRepository::new(conn.conn()).list_for_branch(workspace_id, &branch)?
        };

        let mut group_map: BTreeMap<OrderGroupId, OrderGroupSummaryDto> = BTreeMap::new();
        let mut dtos = Vec::new();
        for o in &orders {
            if let Some(gid) = o.group_id() {
                let entry = group_map.entry(gid.clone()).or_insert_with(|| OrderGroupSummaryDto {
                    group_id: gid.clone(),
                    total: 0,
                    completed: 0,
                    blocked: 0,
                    order_ids: Vec::new(),
                });
                entry.total += 1;
                if o.state().kind_name() == "completed" {
                    entry.completed += 1;
                } else if matches!(o.state().kind_name(), "rejected" | "escalated") {
                    entry.blocked += 1;
                }
                entry.order_ids.push(o.id().clone());
            }

            if let Some(nid) = &query.node_id
                && o.from_node().as_str() != nid
                && o.to_node().as_str() != nid
            {
                continue;
            }
            if let Some(gid) = &query.group_id
                && o.group_id().map(OrderGroupId::as_str) != Some(gid.as_str())
            {
                continue;
            }
            if let Some(st) = &query.state
                && o.state().kind_name() != st
            {
                continue;
            }
            dtos.push(WorkOrderDto::from_domain(o, workspace_id, branch.as_str(), max_rounds));
        }

        Ok(OrdersListResponse {
            orders: dtos,
            groups: group_map.into_values().collect(),
        })
    }

    /// Creates a new work order (`POST /orders` or agent `open_work_order`).
    pub fn create_order(
        &self,
        workspace_id: &WorkspaceId,
        req: CreateOrderRequest,
    ) -> Result<(CreateOrderResponse, Vec<NodeId>), ApiError> {
        let parsed = parse_create_order_input(req)?;
        let now = now_timestamp_ms();
        let (branch, max_rounds, order_kind, cc_nodes) = self.with_workspace(workspace_id, |ws| {
            if ws.config.topology.get(&parsed.from_node).is_none() {
                return Err(ApiError::not_found(
                    ApiErrorCode::NodeNotFound,
                    format!("from_node '{}' not found", parsed.from_node),
                ));
            }
            if ws.config.topology.get(&parsed.to_node).is_none() {
                return Err(ApiError::not_found(
                    ApiErrorCode::NodeNotFound,
                    format!("to_node '{}' not found", parsed.to_node),
                ));
            }
            let kind = if ws.config.topology.is_ancestor_of(&parsed.from_node, &parsed.to_node) {
                OrderKind::Delegation
            } else {
                OrderKind::PeerRequest
            };
            let mut cc = Vec::new();
            if kind == OrderKind::PeerRequest
                && let Some(anc) = ws
                    .config
                    .topology
                    .common_ancestor(&parsed.from_node, &parsed.to_node)
                && anc != parsed.from_node
                && anc != parsed.to_node
            {
                cc.push(anc);
            }
            Ok((
                ws.branch.clone(),
                ws.config.project.governance.max_order_rounds.get(),
                kind,
                cc,
            ))
        })?;

        let order = WorkOrder::open(NewWorkOrderParams {
            id: WorkOrderId::parse(&generate_prefixed_id("ord")).expect("valid ord id"),
            group_id: parsed.group_id,
            kind: order_kind,
            from_node: parsed.from_node.clone(),
            to_node: parsed.to_node.clone(),
            title: parsed.title.clone(),
            intent: parsed.intent.clone(),
            acceptance_criteria: parsed.criteria,
            created_at: now,
        })
        .map_err(|err| ApiError::invalid_request(err.to_string()))?;

        {
            let conn = self
                .store
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let repo = WorkOrderRepository::new(conn.conn());
            repo.insert(workspace_id, &branch, &order)?;
            let _ = repo.append_history(&NewHistoryEntry {
                workspace_id: workspace_id.clone(),
                order_id: order.id().clone(),
                event_kind: NonEmptyText::parse("created").expect("literal"),
                actor_label: NonEmptyText::parse(parsed.from_node.as_str()).expect("non-empty"),
                detail: parsed.title,
                round_count: 0,
                created_at: now,
            });
        }

        let dto = WorkOrderDto::from_domain(&order, workspace_id, branch.as_str(), max_rounds);
        let _ = self.events.publish(
            workspace_id.clone(),
            ServerEvent::WorkOrderChanged {
                order: Box::new(dto.clone()),
            },
        );
        let sender = match order_kind {
            OrderKind::Delegation => SenderIdentity::manager(parsed.from_node),
            OrderKind::PeerRequest => SenderIdentity::peer(parsed.from_node),
        };
        let env = Envelope {
            sender,
            recipient: parsed.to_node.clone(),
            body: parsed.intent,
            active_order_id: Some(order.id().clone()),
            image_attachments: Vec::new(),
            created_at: now,
        };
        let _ = self.deliver_envelope_to_live_pty(workspace_id, &parsed.to_node, &env);

        Ok((CreateOrderResponse { order: dto }, cc_nodes))
    }

    /// Responds (`accept` / `counter` / `reject`) to a work order.
    pub fn respond_order(
        &self,
        workspace_id: &WorkspaceId,
        raw_order_id: &str,
        actor_node_override: Option<&NodeId>,
        req: &RespondOrderRequest,
    ) -> Result<RespondOrderResponse, ApiError> {
        let oid = WorkOrderId::parse(raw_order_id)
            .map_err(|err| ApiError::invalid_request(format!("invalid order_id: {err}")))?;
        let now = now_timestamp_ms();
        let (branch, max_rounds, tree) = self.with_workspace(workspace_id, |ws| {
            Ok((
                ws.branch.clone(),
                ws.config.project.governance.max_order_rounds,
                ws.config.topology.clone(),
            ))
        })?;

        let existing = {
            let conn = self
                .store
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            WorkOrderRepository::new(conn.conn())
                .get_in_workspace(workspace_id, &oid)?
                .ok_or_else(|| {
                    ApiError::not_found(
                        ApiErrorCode::OrderNotFound,
                        format!("work order '{oid}' not found"),
                    )
                })?
        };
        let actor_id = actor_node_override
            .cloned()
            .unwrap_or_else(|| existing.to_node().clone());
        let event = build_respond_order_event(&actor_id, req, now)?;

        let outcome = transition_work_order(&existing, event, max_rounds).map_err(|err| {
            ApiError::unprocessable(ApiErrorCode::InvalidRequest, err.to_string(), json!({}))
        })?;

        {
            let conn = self
                .store
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let repo = WorkOrderRepository::new(conn.conn());
            repo.update(&outcome.updated)?;
            let _ = repo.append_history(&NewHistoryEntry {
                workspace_id: workspace_id.clone(),
                order_id: oid,
                event_kind: NonEmptyText::parse(req.action.trim()).expect("non-empty"),
                actor_label: NonEmptyText::parse(actor_id.as_str()).expect("non-empty"),
                detail: NonEmptyText::parse(req.reason.as_deref().unwrap_or(req.action.trim()))
                    .expect("non-empty"),
                round_count: outcome.updated.round_count(),
                created_at: now,
            });
        }

        let escalated_thought = if outcome.auto_escalated {
            let thought = build_auto_escalation_thought(&tree, &outcome.updated, max_rounds.get(), now)?;
            let (dto, _, _) =
                self.persist_and_broadcast_thought(workspace_id, &thought, Some(&outcome.updated))?;
            Some(dto)
        } else {
            None
        };

        let order_dto =
            WorkOrderDto::from_domain(&outcome.updated, workspace_id, branch.as_str(), max_rounds.get());
        let _ = self.events.publish(
            workspace_id.clone(),
            ServerEvent::WorkOrderChanged {
                order: Box::new(order_dto.clone()),
            },
        );

        Ok(RespondOrderResponse {
            order: order_dto,
            escalated_thought,
        })
    }

    /// Completes a work order after running the non-bypassable Scope Gate + Sandbox isolation check.
    pub async fn complete_order(
        &self,
        workspace_id: &WorkspaceId,
        raw_order_id: &str,
        actor_node_override: Option<&NodeId>,
        req: CompleteOrderRequest,
    ) -> Result<CompleteOrderResponse, ApiError> {
        let oid = WorkOrderId::parse(raw_order_id)
            .map_err(|err| ApiError::invalid_request(format!("invalid order_id: {err}")))?;
        let summary = NonEmptyText::parse(&req.summary)
            .map_err(|_| ApiError::invalid_request("summary cannot be empty"))?;
        let verification_notes = NonEmptyText::parse(&req.verification_notes)
            .map_err(|_| ApiError::invalid_request("verification_notes cannot be empty"))?;
        let now = now_timestamp_ms();

        let existing = {
            let conn = self
                .store
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            WorkOrderRepository::new(conn.conn())
                .get_in_workspace(workspace_id, &oid)?
                .ok_or_else(|| {
                    ApiError::not_found(
                        ApiErrorCode::OrderNotFound,
                        format!("work order '{oid}' not found"),
                    )
                })?
        };
        let executor = actor_node_override
            .cloned()
            .unwrap_or_else(|| existing.to_node().clone());
        let ctx = self.snapshot_order_completion_context(workspace_id, &executor, now)?;

        let lock = self.subtree_lock_for(workspace_id);
        let _guard = lock.acquire(ctx.node_dir).await;

        let changed = list_working_tree_changed_files(&ctx.git_root);
        enforce_scope_gate_for_order(
            &ctx.git_root,
            &ctx.tree,
            &executor,
            &changed,
            &ctx.gate_state,
            &ctx.waivers,
            now,
        )?;

        let outcome = transition_work_order(
            &existing,
            WorkOrderEvent::Complete {
                by: executor.clone(),
                summary: summary.clone(),
                verification_notes,
                at: now,
            },
            ctx.max_rounds,
        )
        .map_err(|err| {
            ApiError::unprocessable(ApiErrorCode::InvalidRequest, err.to_string(), json!({}))
        })?;

        let commit_hash = if req.create_commit && !changed.is_empty() {
            let msg_text = req
                .commit_message
                .as_deref()
                .and_then(|m| NonEmptyText::parse(m).ok())
                .unwrap_or_else(|| summary.clone());
            commit_verified_files(&ctx.git_root, &changed, &msg_text)
                .map_err(|err| ApiError::internal(format!("git commit failed: {err}")))?
        } else {
            None
        };

        let tl_id = self.persist_completed_order_and_timeline(
            workspace_id,
            &ctx.branch,
            &executor,
            &outcome.updated,
            summary,
            commit_hash.as_ref(),
            now,
        )?;
        let dto = WorkOrderDto::from_domain(
            &outcome.updated,
            workspace_id,
            ctx.branch.as_str(),
            ctx.max_rounds.get(),
        );
        let _ = self.events.publish(
            workspace_id.clone(),
            ServerEvent::WorkOrderChanged {
                order: Box::new(dto.clone()),
            },
        );

        Ok(CompleteOrderResponse {
            order: dto,
            scope_gate_passed: true,
            commit_hash: commit_hash.map(|h| h.as_str().to_owned()),
            timeline_entry_id: tl_id,
        })
    }

    fn snapshot_order_completion_context(
        &self,
        workspace_id: &WorkspaceId,
        executor: &NodeId,
        now: TimestampMs,
    ) -> Result<OrderCompletionContext, ApiError> {
        self.with_workspace(workspace_id, |ws| {
            let node = ws.config.topology.get(executor).ok_or_else(|| {
                ApiError::not_found(
                    ApiErrorCode::NodeNotFound,
                    format!("node '{executor}' not found"),
                )
            })?;
            let eff_git = effective_git_mode(node, &ws.config.project);
            let git_root = resolve_node_git_root(
                &ws.repo_root,
                &self.paths.worktrees_dir,
                workspace_id,
                &ws.branch,
                executor,
                eff_git,
            );
            let gate_state = ws
                .nodes_runtime
                .get(executor)
                .map_or(NodeGateState::Open, |l| l.gate_state.clone());
            let waivers = self.collect_active_waivers(ws, now)?;
            Ok(OrderCompletionContext {
                branch: ws.branch.clone(),
                git_root,
                tree: ws.config.topology.clone(),
                max_rounds: ws.config.project.governance.max_order_rounds,
                gate_state,
                waivers,
                node_dir: node.dir().clone(),
            })
        })
    }

    #[allow(clippy::too_many_arguments)]
    fn persist_completed_order_and_timeline(
        &self,
        workspace_id: &WorkspaceId,
        branch: &NonEmptyText,
        executor: &NodeId,
        updated: &WorkOrder,
        summary: NonEmptyText,
        commit_hash: Option<&NonEmptyText>,
        now: TimestampMs,
    ) -> Result<String, ApiError> {
        let tl_id = generate_prefixed_id("tl");
        let entry = DecisionTimelineEntry {
            id: TimelineEntryId::parse(&tl_id).expect("valid tl id"),
            workspace_id: workspace_id.clone(),
            branch: branch.clone(),
            node_id: executor.clone(),
            kind: if commit_hash.is_some() {
                TimelineEventKind::CommitLanded
            } else {
                TimelineEventKind::OrderCompleted
            },
            summary,
            thought_id: None,
            work_order_id: Some(updated.id().clone()),
            group_id: updated.group_id().cloned(),
            waiver_id: None,
            commit_hash: commit_hash.cloned(),
            actor_label: NonEmptyText::parse(&format!("PEER:{executor}")).expect("non-empty"),
            created_at: now,
        };
        {
            let conn = self
                .store
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            WorkOrderRepository::new(conn.conn()).update(updated)?;
            TimelineRepository::new(conn.conn()).append(&entry)?;
        }
        let _ = self.events.publish(
            workspace_id.clone(),
            ServerEvent::TimelineAppended {
                entry: Box::new(TimelineEntryDto::from(&entry)),
            },
        );
        Ok(tl_id)
    }
}

fn parse_create_order_input(req: CreateOrderRequest) -> Result<ParsedOrderInput, ApiError> {
    let from_node = NodeId::parse(&req.from_node)
        .map_err(|err| ApiError::invalid_request(format!("invalid from_node: {err}")))?;
    let to_node = NodeId::parse(&req.to_node)
        .map_err(|err| ApiError::invalid_request(format!("invalid to_node: {err}")))?;
    let group_id = match req.group_id {
        Some(g) if !g.trim().is_empty() => Some(
            OrderGroupId::parse(&g)
                .map_err(|err| ApiError::invalid_request(format!("invalid group_id: {err}")))?,
        ),
        _ => None,
    };
    let title = NonEmptyText::parse(&req.title)
        .map_err(|_| ApiError::invalid_request("title cannot be empty"))?;
    let intent = NonEmptyText::parse(&req.intent)
        .map_err(|_| ApiError::invalid_request("intent cannot be empty"))?;
    let criteria: Vec<NonEmptyText> = req
        .acceptance_criteria
        .iter()
        .map(|c| {
            NonEmptyText::parse(c)
                .map_err(|_| ApiError::invalid_request("acceptance_criteria cannot contain blank items"))
        })
        .collect::<Result<_, _>>()?;
    if criteria.is_empty() {
        return Err(ApiError::invalid_request(
            "acceptance_criteria must contain at least 1 item",
        ));
    }
    Ok(ParsedOrderInput {
        from_node,
        to_node,
        group_id,
        title,
        intent,
        criteria,
    })
}

fn build_respond_order_event(
    actor_id: &NodeId,
    req: &RespondOrderRequest,
    now: TimestampMs,
) -> Result<WorkOrderEvent, ApiError> {
    match req.action.trim() {
        "accept" => {
            if req.rejection.is_some() {
                return Err(ApiError::invalid_request(
                    "rejection payload must be null when action is 'accept'",
                ));
            }
            Ok(WorkOrderEvent::Accept {
                by: actor_id.clone(),
                at: now,
            })
        }
        "counter" => {
            if req.rejection.is_some() {
                return Err(ApiError::invalid_request(
                    "rejection payload must be null when action is 'counter'",
                ));
            }
            let proposal = NonEmptyText::parse(req.reason.as_deref().unwrap_or(""))
                .map_err(|_| ApiError::invalid_request("counter requires a non-empty reason"))?;
            Ok(WorkOrderEvent::Counter {
                by: actor_id.clone(),
                proposal,
                at: now,
            })
        }
        "reject" => {
            let Some(rej) = &req.rejection else {
                return Err(ApiError::unprocessable(
                    ApiErrorCode::RejectionIncomplete,
                    "rejecting a work order requires non-empty violated_rule, alternative, and tradeoff",
                    json!({}),
                ));
            };
            let payload =
                RejectionPayload::parse(&rej.violated_rule, &rej.alternative, &rej.tradeoff)
                    .map_err(|err| {
                        ApiError::unprocessable(
                            ApiErrorCode::RejectionIncomplete,
                            err.to_string(),
                            json!({}),
                        )
                    })?;
            Ok(WorkOrderEvent::Reject {
                by: actor_id.clone(),
                payload,
                at: now,
            })
        }
        other => Err(ApiError::invalid_request(format!(
            "invalid respond action '{other}' (expected 'accept', 'counter', or 'reject')"
        ))),
    }
}

fn build_auto_escalation_thought(
    tree: &mellos_core::data::tree::TreeTopology,
    order: &WorkOrder,
    max_rounds: u8,
    now: TimestampMs,
) -> Result<Thought, ApiError> {
    let evidence_path = tree
        .get(order.to_node())
        .map(|n| {
            if n.dir().is_root() {
                "README.md".to_owned()
            } else {
                format!("{}/CHARTER.md", n.dir().as_str())
            }
        })
        .and_then(|s| RelFilePath::parse(&s).ok())
        .unwrap_or_else(|| RelFilePath::parse("README.md").expect("valid rel path"));

    let summary = format!(
        "Order {} exceeded {max_rounds} negotiation rounds; BOSS ruling needed.",
        order.id()
    );
    Thought::new(ThoughtParams {
        id: ThoughtId::parse(&generate_prefixed_id("tht")).expect("valid tid"),
        node_id: order.to_node().clone(),
        level: ThoughtLevel::Red,
        category: ThoughtCategory::DesignTradeoff,
        summary,
        evidence: vec![evidence_path],
        options: Vec::new(),
        related_order_id: Some(order.id().clone()),
        status: ThoughtStatus::Open,
        created_at: now,
    })
    .map_err(|err| ApiError::internal(err.to_string()))
}

fn enforce_scope_gate_for_order(
    git_root: &RepoRoot,
    tree: &mellos_core::data::tree::TreeTopology,
    executor: &NodeId,
    changed: &[RelFilePath],
    gate_state: &NodeGateState,
    waivers: &[Waiver],
    now: TimestampMs,
) -> Result<(), ApiError> {
    let cpp_files: Vec<RelFilePath> = changed
        .iter()
        .filter(|f| is_cpp_source_file(f))
        .cloned()
        .collect();
    let cpp_audit =
        audit_cpp_includes(&PathBuf::from(git_root.as_str()), tree, &cpp_files, &[])
            .unwrap_or_default();
    let refs: Vec<mellos_core::rules::scope_gate::FileReference> = cpp_audit
        .sandbox_violations
        .iter()
        .map(|sv| mellos_core::rules::scope_gate::FileReference {
            source_file: sv.source_file.clone(),
            referenced_path: sv.referenced_path.clone(),
        })
        .collect();

    if let ScopeGateOutcome::Blocked { violations } =
        evaluate_full_scope_gate(tree, executor, changed, &refs, gate_state, waivers, now)
    {
        let mut violating_paths = Vec::new();
        let mut sandbox_violations = Vec::new();
        for violation in violations {
            match violation {
                ScopeViolation::WriteDenied { file, .. } => {
                    violating_paths.push(file.as_str().to_owned());
                }
                ScopeViolation::SandboxReferenceForbidden {
                    source_file,
                    referenced_path,
                    ..
                } => {
                    sandbox_violations.push(format!(
                        "{} -> {}",
                        source_file.as_str(),
                        referenced_path.as_str()
                    ));
                }
            }
        }
        return Err(ApiError::unprocessable(
            ApiErrorCode::ScopeGateFailed,
            format!("Node '{executor}' failed Scope Gate before order completion."),
            json!({
                "violating_paths": violating_paths,
                "sandbox_violations": sandbox_violations,
            }),
        ));
    }
    Ok(())
}
