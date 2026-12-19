use std::path::PathBuf;
use std::sync::Arc;

use mellos_adapters::adapter::resolve_adapter;
use mellos_adapters::capabilities::ImageDeliveryMode;
use mellos_core::data::identity::{BossTrigger, Envelope, SenderIdentity, SystemEventKind};
use mellos_core::data::node::{
    AgentKind, DirectoryMode, GitMode, ManagedNode, ManagedNodeParams, NodeId,
};
use mellos_core::data::paths::{DirSegment, RelDirPath, RelGlob};
use mellos_core::data::text::NonEmptyText;
use mellos_core::data::thought::{NodeGateState, ParticipationMode, ThoughtLevel};
use mellos_core::data::tree::TreeTopology;
use mellos_core::rules::directory_lifecycle::{
    CreateDirPlan, CreateDirSpec, PromoteChildSpec, PromoteLeafPlan, plan_create_dir,
    plan_promote_leaf,
};
use mellos_core::rules::scope_gate::{ScopeGateOutcome, ScopeViolation, evaluate_full_scope_gate};
use mellos_metrics::cpp_plugin::audit_cpp_includes;
use mellos_store::thoughts::ThoughtRepository;
use mellos_store::timeline::{
    DecisionTimelineEntry, TimelineEntryId, TimelineEventKind, TimelineRepository,
};
use mellos_store::workspaces::{WorkspaceId, WorkspaceRepository};
use mellos_voice::ptt_router::{VoiceRoutingContext, route_voice_transcript};
use mellos_voice::remote_provider::SystemEnvLookup;
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::api_error::{ApiError, ApiErrorCode};
use crate::dto::{
    AntiDemoFindingDto, DirectoryModeDto, TimelineEntryDto, TreeNodeDto, VoiceConfigDto,
    effective_git_mode,
};
use crate::events::ServerEvent;
use crate::git_ops::{list_working_tree_changed_files, resolve_node_git_root};
use crate::id_gen::{generate_non_empty_id, generate_prefixed_id, now_timestamp_ms};
use crate::orchestrator::{
    BossInboxEvent, Orchestrator, StoredScreenshot, WorkspaceContext, sync_node_runtime_map,
    tree_updated_event,
};
use crate::session_lifecycle::WakeNodeRequest;
use crate::workspace_loader::{
    load_workspace_from_disk, node_abs_dir, write_charter_md, write_node_toml, write_project_toml,
};

#[derive(Debug, Clone, Deserialize)]
pub struct SetNodeModeRequest {
    pub rel_dir: String,
    pub display_name: String,
    pub mode_config: DirectoryModeDto,
    pub agent: Option<String>,
    #[serde(default)]
    pub fallback_agents: Vec<String>,
    pub mission: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct SetNodeModeResponse {
    pub node: TreeNodeDto,
    pub reloaded: bool,
}

#[derive(Debug, Clone, Deserialize)]
pub struct CreateNodeRequest {
    pub parent_node_id: String,
    pub name: String,
    pub mode_config: DirectoryModeDto,
    pub agent: Option<String>,
    pub mission: Option<String>,
    pub non_goals: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct CreateNodeResponse {
    pub node: TreeNodeDto,
}

#[derive(Debug, Clone, Deserialize)]
pub struct PromoteChildInput {
    pub rel_subdir: String,
    pub display_name: String,
    pub agent: String,
    pub mission: Option<String>,
    #[serde(default)]
    pub allowed_deps: Vec<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct PromoteNodeRequest {
    #[serde(default)]
    pub own_writable_globs: Vec<String>,
    pub child_specs: Vec<PromoteChildInput>,
}

#[derive(Debug, Clone, Serialize)]
pub struct PromoteNodeResponse {
    pub parent: TreeNodeDto,
    pub children: Vec<TreeNodeDto>,
}

#[derive(Debug, Clone, Serialize)]
pub struct WatchVoiceResponse {
    pub node_id: NodeId,
    pub watch_voice: bool,
}

#[derive(Debug, Clone, Deserialize)]
pub struct BossMessageRequest {
    pub message: String,
    #[serde(default = "default_brief_trigger")]
    pub trigger: String,
    pub clicked_path: Option<String>,
    #[serde(default)]
    pub attachment_ids: Vec<String>,
    #[serde(default = "default_true")]
    pub cc_parent: bool,
}

fn default_brief_trigger() -> String {
    "brief_card".to_owned()
}

const fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, Serialize)]
pub struct BossMessageResponse {
    pub delivered: bool,
    pub pty_id: Option<String>,
    pub cc_notified_nodes: Vec<NodeId>,
    pub timeline_entry_id: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct ScreenshotResponse {
    pub attachment_id: String,
    pub file_path: String,
    pub mime_type: String,
    pub size_bytes: usize,
    pub multimodal_delivery: &'static str,
}

#[derive(Debug, Clone, Serialize)]
pub struct CharterChainEntry {
    pub node_id: NodeId,
    pub charter_md: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct NodeCharterResponse {
    pub node_id: NodeId,
    pub standards_md: String,
    pub charter_chain: Vec<CharterChainEntry>,
    pub decisions_md: String,
    pub handoff_md: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct NodeDiffGateResponse {
    pub node_id: NodeId,
    pub changed_files: Vec<String>,
    pub scope_gate_passed: bool,
    pub violations: Vec<String>,
    pub sandbox_violations: Vec<String>,
    pub anti_demo_findings: Vec<AntiDemoFindingDto>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct EmergencyBrakeRequest {
    pub active: bool,
    pub reason: Option<String>,
    #[serde(default = "default_workspace_scope")]
    pub scope: String,
}

fn default_workspace_scope() -> String {
    "workspace".to_owned()
}

#[derive(Debug, Clone, Serialize)]
pub struct EmergencyBrakeResponse {
    pub active: bool,
    pub reason: Option<String>,
    pub affected_workspaces: Vec<WorkspaceId>,
    pub paused_node_count: usize,
}

#[derive(Debug, Clone, Deserialize)]
pub struct PttTranscriptRequest {
    pub transcript: String,
    pub focused_node_id: Option<String>,
    pub last_announced_node_id: Option<String>,
    #[serde(default = "default_true")]
    pub confirm_immediately: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct PttTranscriptResponse {
    pub routed_node_ids: Vec<NodeId>,
    pub delivered: bool,
    pub envelope_preview: String,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct TimelineQuery {
    pub node_id: Option<String>,
    pub group_id: Option<String>,
    pub limit: Option<usize>,
}

#[derive(Debug, Clone, Serialize)]
pub struct TimelineListResponse {
    pub entries: Vec<TimelineEntryDto>,
    pub next_cursor: Option<String>,
}

impl Orchestrator {
    /// BOSS right-click folder mode designation (`POST /api/v1/workspaces/:id/nodes/mode`).
    pub fn set_node_mode(
        &self,
        workspace_id: &WorkspaceId,
        req: SetNodeModeRequest,
    ) -> Result<SetNodeModeResponse, ApiError> {
        let rel_dir = if req.rel_dir.trim().is_empty() || req.rel_dir.trim() == "." {
            RelDirPath::root()
        } else {
            RelDirPath::parse(&req.rel_dir)
                .map_err(|err| ApiError::invalid_request(format!("invalid rel_dir: {err}")))?
        };
        let display_name = NonEmptyText::parse(&req.display_name)
            .map_err(|_| ApiError::invalid_request("display_name cannot be empty"))?;
        let mode = req.mode_config.into_domain()?;
        let agent = parse_optional_agent(req.agent.as_deref())?;
        let fallback_agents = parse_agent_list(&req.fallback_agents)?;

        let (repo_root, candidate_node) = self.with_workspace(workspace_id, |ws| {
            let existing = ws.config.topology.get_by_dir(&rel_dir);
            let node_id = existing.map_or_else(
                || derive_node_id_from_dir(&rel_dir),
                |n| n.id().clone(),
            );
            let git_mode = existing.map_or(GitMode::Inherit, ManagedNode::git_mode);
            let watch_voice = existing.is_some_and(ManagedNode::watch_voice);

            let candidate = ManagedNode::new(ManagedNodeParams {
                id: node_id.clone(),
                display_name: display_name.clone(),
                dir: rel_dir.clone(),
                mode: mode.clone(),
                agent: agent.clone(),
                fallback_agents: fallback_agents.clone(),
                git_mode,
                watch_voice,
            })
            .map_err(|err| {
                ApiError::unprocessable(
                    ApiErrorCode::InvalidNodeMode,
                    err.to_string(),
                    json!({ "rel_dir": rel_dir.as_str() }),
                )
            })?;

            // Verify candidate topology atomically BEFORE writing to disk.
            let mut next_nodes: Vec<ManagedNode> = ws
                .config
                .topology
                .nodes()
                .filter(|n| n.dir() != &rel_dir && n.id() != &node_id)
                .cloned()
                .collect();
            next_nodes.push(candidate.clone());
            TreeTopology::build(next_nodes).map_err(|err| {
                let code = if err.to_string().to_ascii_lowercase().contains("sandbox") {
                    ApiErrorCode::SandboxIsolationViolation
                } else {
                    ApiErrorCode::TopologyValidationFailed
                };
                ApiError::unprocessable(code, err.to_string(), json!({ "rel_dir": rel_dir.as_str() }))
            })?;

            Ok((ws.repo_root.clone(), candidate))
        })?;

        let abs_dir = node_abs_dir(&repo_root, candidate_node.dir());
        std::fs::create_dir_all(&abs_dir)
            .map_err(|err| ApiError::internal(format!("failed creating dir: {err}")))?;
        write_node_toml(&repo_root, &candidate_node)
            .map_err(|err| ApiError::internal(err.to_string()))?;
        if req.mission.is_some()
            || !abs_dir.join(".mellos").join("CHARTER.md").exists()
        {
            write_charter_md(
                &repo_root,
                candidate_node.dir(),
                candidate_node.display_name().as_str(),
                req.mission.as_deref(),
                None,
            )
            .map_err(|err| ApiError::internal(err.to_string()))?;
        }

        let _ = self.reload_workspace(workspace_id)?;
        let tree_snap = self.get_tree_snapshot(workspace_id)?;
        let node_dto = tree_snap
            .nodes
            .into_iter()
            .find(|n| n.id == *candidate_node.id())
            .ok_or_else(|| ApiError::internal("designated node missing after reload"))?;

        Ok(SetNodeModeResponse {
            node: node_dto,
            reloaded: true,
        })
    }

    /// BOSS creates a new managed child subdirectory (`POST /api/v1/workspaces/:id/nodes/create`).
    pub fn create_node(
        &self,
        workspace_id: &WorkspaceId,
        req: CreateNodeRequest,
    ) -> Result<CreateNodeResponse, ApiError> {
        let parent_id = NodeId::parse(&req.parent_node_id)
            .map_err(|err| ApiError::invalid_request(format!("invalid parent_node_id: {err}")))?;
        let dir_seg = DirSegment::parse(&req.name)
            .map_err(|err| ApiError::invalid_request(format!("invalid directory name: {err}")))?;
        let display_name = NonEmptyText::parse(&req.name)
            .map_err(|_| ApiError::invalid_request("name cannot be empty"))?;
        let mode = req.mode_config.into_domain()?;
        let agent = parse_optional_agent(req.agent.as_deref())?;

        let (repo_root, new_node) = self.with_workspace(workspace_id, |ws| {
            let parent = ws.config.topology.get(&parent_id).ok_or_else(|| {
                ApiError::not_found(
                    ApiErrorCode::NodeNotFound,
                    format!("parent node '{parent_id}' not found"),
                )
            })?;
            let child_dir = parent.dir().join_segment(&dir_seg);
            let child_node_id = derive_node_id_from_dir(&child_dir);
            let boss = SenderIdentity::boss(BossTrigger::TriageApproval, None);
            let plan = plan_create_dir(
                &ws.config.topology,
                &boss,
                CreateDirSpec {
                    parent_id: parent_id.clone(),
                    dir_name: dir_seg.clone(),
                    node_id: child_node_id,
                    display_name: display_name.clone(),
                    mode: mode.clone(),
                    agent: agent.clone(),
                    fallback_agents: Vec::new(),
                    git_mode: GitMode::Inherit,
                    watch_voice: false,
                },
            );

            match plan {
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

        let abs_dir = node_abs_dir(&repo_root, new_node.dir());
        std::fs::create_dir_all(&abs_dir)
            .map_err(|err| ApiError::internal(format!("failed creating child dir: {err}")))?;
        write_node_toml(&repo_root, &new_node).map_err(|err| ApiError::internal(err.to_string()))?;
        write_charter_md(
            &repo_root,
            new_node.dir(),
            new_node.display_name().as_str(),
            req.mission.as_deref(),
            req.non_goals.as_deref(),
        )
        .map_err(|err| ApiError::internal(err.to_string()))?;

        let _ = self.reload_workspace(workspace_id)?;
        let snap = self.get_tree_snapshot(workspace_id)?;
        let node = snap
            .nodes
            .into_iter()
            .find(|n| n.id == *new_node.id())
            .ok_or_else(|| ApiError::internal("created node missing after reload"))?;
        Ok(CreateNodeResponse { node })
    }

    /// Atomically promotes a `Leaf` node to `Manager` with selected child `Leaf` specs.
    pub fn promote_node(
        &self,
        workspace_id: &WorkspaceId,
        target_node: &NodeId,
        actor: &SenderIdentity,
        req: &PromoteNodeRequest,
    ) -> Result<PromoteNodeResponse, ApiError> {
        let own_globs: Vec<RelGlob> = req
            .own_writable_globs
            .iter()
            .map(|g| {
                RelGlob::parse(g)
                    .map_err(|err| ApiError::invalid_request(format!("invalid glob '{g}': {err}")))
            })
            .collect::<Result<_, _>>()?;

        let (repo_root, next_topology, child_ids, missions) =
            self.with_workspace(workspace_id, |ws| {
                let target = ws.config.topology.get(target_node).ok_or_else(|| {
                    ApiError::not_found(
                        ApiErrorCode::NodeNotFound,
                        format!("node '{target_node}' not found"),
                    )
                })?;
                let prepared = build_promote_child_specs(target.dir(), &req.child_specs)?;

                match plan_promote_leaf(
                    &ws.config.topology,
                    actor,
                    target_node,
                    own_globs.clone(),
                    prepared.specs,
                ) {
                    PromoteLeafPlan::Allowed { next_topology } => Ok((
                        ws.repo_root.clone(),
                        next_topology,
                        prepared.child_ids,
                        prepared.missions,
                    )),
                    PromoteLeafPlan::Denied(denial) => Err(ApiError::unprocessable(
                        ApiErrorCode::TopologyValidationFailed,
                        format!("cannot promote node '{target_node}': {denial:?}"),
                        json!({ "denial": denial }),
                    )),
                }
            })?;

        persist_promoted_nodes(&repo_root, target_node, &next_topology, &missions)?;
        let _ = self.reload_workspace(workspace_id)?;
        let snap = self.get_tree_snapshot(workspace_id)?;
        let parent = snap
            .nodes
            .iter()
            .find(|n| n.id == *target_node)
            .cloned()
            .ok_or_else(|| ApiError::internal("promoted parent missing"))?;
        let children = snap
            .nodes
            .into_iter()
            .filter(|n| child_ids.contains(&n.id))
            .collect();

        Ok(PromoteNodeResponse { parent, children })
    }

    /// Toggles `watch_voice` on a node (`PATCH /api/v1/workspaces/:id/nodes/:node/watch-voice`).
    pub fn set_watch_voice(
        &self,
        workspace_id: &WorkspaceId,
        node_id: &NodeId,
        watch_voice: bool,
    ) -> Result<WatchVoiceResponse, ApiError> {
        let (repo_root, updated_node) = self.with_workspace(workspace_id, |ws| {
            let node = ws.config.topology.get(node_id).ok_or_else(|| {
                ApiError::not_found(
                    ApiErrorCode::NodeNotFound,
                    format!("node '{node_id}' not found"),
                )
            })?;
            let updated = ManagedNode::new(ManagedNodeParams {
                id: node.id().clone(),
                display_name: node.display_name().clone(),
                dir: node.dir().clone(),
                mode: node.mode().clone(),
                agent: node.agent().cloned(),
                fallback_agents: node.fallback_agents().to_vec(),
                git_mode: node.git_mode(),
                watch_voice,
            })
            .map_err(|err| ApiError::internal(err.to_string()))?;
            Ok((ws.repo_root.clone(), updated))
        })?;

        write_node_toml(&repo_root, &updated_node)
            .map_err(|err| ApiError::internal(err.to_string()))?;
        let _ = self.reload_workspace(workspace_id)?;
        Ok(WatchVoiceResponse {
            node_id: node_id.clone(),
            watch_voice,
        })
    }

    /// Sends a structured `[WHO: BOSS]` message to a node, optionally waking it and CC'ing its parent.
    pub fn send_boss_message(
        self: &Arc<Self>,
        workspace_id: &WorkspaceId,
        node_id: &NodeId,
        req: &BossMessageRequest,
    ) -> Result<BossMessageResponse, ApiError> {
        let body = NonEmptyText::parse(&req.message)
            .map_err(|_| ApiError::invalid_request("message cannot be empty"))?;
        let trigger = parse_boss_trigger(&req.trigger);
        let now = now_timestamp_ms();

        let target = self.snapshot_boss_message_target(workspace_id, node_id, &req.attachment_ids)?;

        if target.has_agent && !target.is_live {
            self.wake_node(
                workspace_id,
                node_id,
                &WakeNodeRequest {
                    clicked_rel_path: req.clicked_path.clone(),
                    initial_prompt: None,
                    attachment_ids: req.attachment_ids.clone(),
                    force_fresh_session: false,
                },
            )?;
        }

        let clicked_rel = req
            .clicked_path
            .as_deref()
            .and_then(|p| RelDirPath::parse(p).ok());
        let envelope = Envelope {
            sender: SenderIdentity::boss(trigger, clicked_rel),
            recipient: node_id.clone(),
            body: body.clone(),
            active_order_id: None,
            image_attachments: target.image_paths,
            created_at: now,
        };
        let pty_id = self.deliver_envelope_to_live_pty(workspace_id, node_id, &envelope);
        let delivered = pty_id.is_some();
        let cc_notified = self.record_boss_message_inboxes(
            workspace_id,
            node_id,
            target.parent_id.as_ref(),
            req.cc_parent,
            &body,
            trigger,
            now,
        );

        for pid in &cc_notified {
            let cc_env = Envelope {
                sender: SenderIdentity::system(SystemEventKind::BossOverrideCc),
                recipient: pid.clone(),
                body: NonEmptyText::parse(&format!(
                    "BOSS sent direct instruction to child '{node_id}': {}",
                    body.as_str()
                ))
                .expect("formatted CC body is non-empty"),
                active_order_id: None,
                image_attachments: Vec::new(),
                created_at: now,
            };
            let _ = self.deliver_envelope_to_live_pty(workspace_id, pid, &cc_env);
        }

        let tl_id =
            self.append_boss_message_timeline(workspace_id, target.branch, node_id, body, trigger, now)?;
        Ok(BossMessageResponse {
            delivered,
            pty_id,
            cc_notified_nodes: cc_notified,
            timeline_entry_id: tl_id,
        })
    }

    fn snapshot_boss_message_target(
        &self,
        workspace_id: &WorkspaceId,
        node_id: &NodeId,
        attachment_ids: &[String],
    ) -> Result<BossMessageTarget, ApiError> {
        self.with_workspace(workspace_id, |ws| {
            let node = ws.config.topology.get(node_id).ok_or_else(|| {
                ApiError::not_found(
                    ApiErrorCode::NodeNotFound,
                    format!("node '{node_id}' not found"),
                )
            })?;
            let live = ws.nodes_runtime.get(node_id);
            let is_live = live.is_some_and(|l| l.active_pty_id.is_some());
            let image_paths = resolve_attachment_paths(ws, attachment_ids);
            Ok(BossMessageTarget {
                branch: ws.branch.clone(),
                parent_id: ws.config.topology.parent_of(node_id).cloned(),
                has_agent: node.agent().is_some(),
                is_live,
                image_paths,
            })
        })
    }

    #[allow(clippy::too_many_arguments)]
    fn record_boss_message_inboxes(
        &self,
        workspace_id: &WorkspaceId,
        node_id: &NodeId,
        parent_id: Option<&NodeId>,
        cc_parent: bool,
        body: &NonEmptyText,
        trigger: BossTrigger,
        now: mellos_core::data::timestamp::TimestampMs,
    ) -> Vec<NodeId> {
        let mut cc_notified = Vec::new();
        let _ = self.with_workspace_mut(workspace_id, |ws| {
            if let Some(live) = ws.nodes_runtime.get_mut(node_id) {
                live.boss_inbox.push(BossInboxEvent {
                    id: generate_prefixed_id("bev"),
                    message: body.as_str().to_owned(),
                    trigger,
                    created_at: now,
                });
            }
            if cc_parent
                && let Some(pid) = parent_id
            {
                cc_notified.push(pid.clone());
                if let Some(parent_live) = ws.nodes_runtime.get_mut(pid) {
                    parent_live.boss_inbox.push(BossInboxEvent {
                        id: generate_prefixed_id("bev"),
                        message: format!("[CC from BOSS -> {node_id}] {}", body.as_str()),
                        trigger,
                        created_at: now,
                    });
                }
            }
            Ok(())
        });
        cc_notified
    }

    fn append_boss_message_timeline(
        &self,
        workspace_id: &WorkspaceId,
        branch: NonEmptyText,
        node_id: &NodeId,
        body: NonEmptyText,
        trigger: BossTrigger,
        now: mellos_core::data::timestamp::TimestampMs,
    ) -> Result<String, ApiError> {
        let tl_id = generate_prefixed_id("tl");
        let entry = DecisionTimelineEntry {
            id: TimelineEntryId::parse(&tl_id).expect("valid tl id"),
            workspace_id: workspace_id.clone(),
            branch,
            node_id: node_id.clone(),
            kind: TimelineEventKind::BossRuling,
            summary: body,
            thought_id: None,
            work_order_id: None,
            group_id: None,
            waiver_id: None,
            commit_hash: None,
            actor_label: NonEmptyText::parse(&format!("BOSS:{}", trigger_name(trigger)))
                .expect("non-empty actor label"),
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
        Ok(tl_id)
    }

    /// Saves a `Ctrl+V` pasted screenshot into runtime temp storage and records delivery strategy.
    pub fn save_screenshot(
        &self,
        workspace_id: &WorkspaceId,
        node_id: &NodeId,
        mime_type: &str,
        bytes: &[u8],
    ) -> Result<ScreenshotResponse, ApiError> {
        let delivery = self.with_workspace(workspace_id, |ws| {
            let node = ws.config.topology.get(node_id).ok_or_else(|| {
                ApiError::not_found(
                    ApiErrorCode::NodeNotFound,
                    format!("node '{node_id}' not found"),
                )
            })?;
            let agent = ws
                .nodes_runtime
                .get(node_id)
                .and_then(|l| l.active_agent.as_ref())
                .or_else(|| node.agent());
            let mode = agent
                .and_then(|a| resolve_adapter(a, &self.custom_agents).ok())
                .map_or(ImageDeliveryMode::EnvelopePathReference, |ad| {
                    ad.capabilities().image_delivery_mode()
                });
            Ok(match mode {
                ImageDeliveryMode::CliImageFlag => "cli_image_flag",
                ImageDeliveryMode::EnvelopePathReference => "envelope_path_reference",
            })
        })?;

        let attachment_id = generate_prefixed_id("att");
        let saved_path = self
            .paths
            .save_screenshot_bytes(workspace_id, &attachment_id, mime_type, bytes)
            .map_err(|err| ApiError::invalid_request(err.to_string()))?;

        let size_bytes = bytes.len();
        self.with_workspace_mut(workspace_id, |ws| {
            ws.attachments.insert(
                attachment_id.clone(),
                StoredScreenshot {
                    attachment_id: attachment_id.clone(),
                    node_id: node_id.clone(),
                    file_path: saved_path.clone(),
                    mime_type: mime_type.to_owned(),
                    size_bytes,
                },
            );
            Ok(())
        })?;

        Ok(ScreenshotResponse {
            attachment_id,
            file_path: saved_path.to_string_lossy().replace('\\', "/"),
            mime_type: mime_type.to_owned(),
            size_bytes,
            multimodal_delivery: delivery,
        })
    }

    /// Returns effective standards, inherited charter chain, `DECISIONS.md`, and `HANDOFF.md`.
    pub fn get_node_charter(
        &self,
        workspace_id: &WorkspaceId,
        node_id: &NodeId,
    ) -> Result<NodeCharterResponse, ApiError> {
        self.with_workspace(workspace_id, |ws| {
            if ws.config.topology.get(node_id).is_none() {
                return Err(ApiError::not_found(
                    ApiErrorCode::NodeNotFound,
                    format!("node '{node_id}' not found"),
                ));
            }
            let mut chain_ids = ws.config.topology.ancestors_of(node_id);
            chain_ids.reverse();
            chain_ids.push(node_id.clone());

            let charter_chain = chain_ids
                .into_iter()
                .map(|id| CharterChainEntry {
                    charter_md: ws
                        .config
                        .node_docs
                        .get(&id)
                        .map(|d| d.charter_md.clone())
                        .unwrap_or_default(),
                    node_id: id,
                })
                .collect();

            let docs = ws.config.node_docs.get(node_id);
            let handoff_md = docs
                .and_then(|d| d.handoff_md.clone())
                .or_else(|| {
                    ws.nodes_runtime
                        .get(node_id)
                        .and_then(|l| l.handoff_summary.as_ref().map(|s| s.as_str().to_owned()))
                });

            Ok(NodeCharterResponse {
                node_id: node_id.clone(),
                standards_md: ws.config.standards_md.clone(),
                charter_chain,
                decisions_md: docs.map(|d| d.decisions_md.clone()).unwrap_or_default(),
                handoff_md,
            })
        })
    }

    /// Live working-tree Scope Gate & Sandbox violation preview (`GET /nodes/:node/diff-gate`).
    pub fn get_node_diff_gate(
        &self,
        workspace_id: &WorkspaceId,
        node_id: &NodeId,
    ) -> Result<NodeDiffGateResponse, ApiError> {
        let now = now_timestamp_ms();
        let (git_root, tree, gate_state, waivers, findings) =
            self.with_workspace(workspace_id, |ws| {
                let node = ws.config.topology.get(node_id).ok_or_else(|| {
                    ApiError::not_found(
                        ApiErrorCode::NodeNotFound,
                        format!("node '{node_id}' not found"),
                    )
                })?;
                let eff_git = effective_git_mode(node, &ws.config.project);
                let git_root = resolve_node_git_root(
                    &ws.repo_root,
                    &self.paths.worktrees_dir,
                    workspace_id,
                    &ws.branch,
                    node_id,
                    eff_git,
                );
                let gate = ws
                    .nodes_runtime
                    .get(node_id)
                    .map_or(NodeGateState::Open, |l| l.gate_state.clone());
                let waivers = self.collect_active_waivers(ws, now)?;
                let findings = ws
                    .last_anti_demo_findings
                    .get(node_id)
                    .cloned()
                    .unwrap_or_default();
                Ok((
                    git_root,
                    ws.config.topology.clone(),
                    gate,
                    waivers,
                    findings,
                ))
            })?;

        let changed = list_working_tree_changed_files(&git_root);
        let root_path = PathBuf::from(git_root.as_str());
        let cpp_files: Vec<mellos_core::data::paths::RelFilePath> = changed
            .iter()
            .filter(|f| crate::metrics_collector::is_cpp_source_file(f))
            .cloned()
            .collect();
        let cpp_audit =
            audit_cpp_includes(&root_path, &tree, &cpp_files, &[]).unwrap_or_default();

        let refs: Vec<mellos_core::rules::scope_gate::FileReference> = cpp_audit
            .sandbox_violations
            .iter()
            .map(|sv| mellos_core::rules::scope_gate::FileReference {
                source_file: sv.source_file.clone(),
                referenced_path: sv.referenced_path.clone(),
            })
            .collect();

        let outcome = evaluate_full_scope_gate(&tree, node_id, &changed, &refs, &gate_state, &waivers, now);
        let (scope_gate_passed, violations, sandbox_violations) = match outcome {
            ScopeGateOutcome::Passed { .. } => (true, Vec::new(), Vec::new()),
            ScopeGateOutcome::Blocked { violations: items } => {
                let mut write_viols = Vec::new();
                let mut sb_viols = Vec::new();
                for item in items {
                    match item {
                        ScopeViolation::WriteDenied { file, .. } => {
                            write_viols.push(file.as_str().to_owned());
                        }
                        ScopeViolation::SandboxReferenceForbidden {
                            source_file,
                            referenced_path,
                            ..
                        } => {
                            sb_viols.push(format!(
                                "{} -> {}",
                                source_file.as_str(),
                                referenced_path.as_str()
                            ));
                        }
                    }
                }
                (false, write_viols, sb_viols)
            }
        };

        Ok(NodeDiffGateResponse {
            node_id: node_id.clone(),
            changed_files: changed.iter().map(|p| p.as_str().to_owned()).collect(),
            scope_gate_passed,
            violations,
            sandbox_violations,
            anti_demo_findings: findings.iter().map(AntiDemoFindingDto::from).collect(),
        })
    }

    /// Updates participation mode (`co_create | lead | focus`) and persists to SQLite WAL.
    pub fn set_participation_mode(
        &self,
        workspace_id: &WorkspaceId,
        raw_mode: &str,
    ) -> Result<ParticipationMode, ApiError> {
        let mode = ParticipationMode::parse(raw_mode).ok_or_else(|| {
            ApiError::invalid_request(format!(
                "invalid participation mode '{raw_mode}' (expected co_create, lead, or focus)"
            ))
        })?;
        let now = now_timestamp_ms();
        self.with_workspace_mut(workspace_id, |ws| {
            ws.participation_mode = mode;
            let conn = self
                .store
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            WorkspaceRepository::new(conn.conn()).update_controls(
                &ws.id,
                mode,
                ws.emergency_brake_active,
                ws.emergency_brake_reason.as_ref(),
                now,
            )?;
            Ok(())
        })?;
        Ok(mode)
    }

    /// Engages or disengages the Emergency Brake (`Pause All`), persisting across restarts.
    pub fn set_emergency_brake(
        &self,
        workspace_id: &WorkspaceId,
        req: &EmergencyBrakeRequest,
    ) -> Result<EmergencyBrakeResponse, ApiError> {
        let scope_global = match req.scope.as_str() {
            "workspace" => false,
            "global" => true,
            other => {
                return Err(ApiError::invalid_request(format!(
                    "invalid emergency brake scope '{other}' (expected 'workspace' or 'global')"
                )));
            }
        };
        let reason = req
            .reason
            .as_deref()
            .and_then(|r| NonEmptyText::parse(r).ok());
        let now = now_timestamp_ms();

        let target_ids: Vec<WorkspaceId> = {
            let guard = self
                .workspaces
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if scope_global {
                guard.keys().cloned().collect()
            } else if guard.contains_key(workspace_id) {
                vec![workspace_id.clone()]
            } else {
                return Err(ApiError::not_found(
                    ApiErrorCode::WorkspaceNotFound,
                    format!("workspace '{}' not found", workspace_id.as_str()),
                ));
            }
        };

        let mut paused_node_count = 0usize;
        let scope_label = if scope_global { "global" } else { "workspace" };

        for ws_id in &target_ids {
            let runtime_events = self.with_workspace_mut(ws_id, |ws| {
                ws.emergency_brake_active = req.active;
                ws.emergency_brake_reason = if req.active { reason.clone() } else { None };
                {
                    let conn = self
                        .store
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner);
                    WorkspaceRepository::new(conn.conn()).update_controls(
                        &ws.id,
                        ws.participation_mode,
                        ws.emergency_brake_active,
                        ws.emergency_brake_reason.as_ref(),
                        now,
                    )?;
                }

                let mut events = Vec::new();
                let node_ids: Vec<NodeId> = ws.nodes_runtime.keys().cloned().collect();
                for nid in node_ids {
                    if let Some(live) = ws.nodes_runtime.get_mut(&nid) {
                        if req.active {
                            live.gate_state = NodeGateState::EmergencyBrake {
                                reason: reason.clone(),
                            };
                            paused_node_count += 1;
                        } else if matches!(live.gate_state, NodeGateState::EmergencyBrake { .. }) {
                            live.gate_state = NodeGateState::Open;
                        }
                        events.push(ServerEvent::NodeRuntimeChanged {
                            node_id: nid.clone(),
                            branch: ws.branch.as_str().to_owned(),
                            runtime_state: live.runtime_state,
                            gate_state: live.gate_state.clone(),
                            agent: live.active_agent.clone(),
                            active_pty_id: live
                                .active_pty_id
                                .as_ref()
                                .map(|p| p.as_str().to_owned()),
                            session_id: live.session_id.as_ref().map(|s| s.as_str().to_owned()),
                            failover_recommended: false,
                            error_reason: None,
                        });
                    }
                    self.persist_node_session(ws, &nid, now)?;
                }
                Ok(events)
            })?;

            let _ = self.events.publish(
                ws_id.clone(),
                ServerEvent::EmergencyBrakeChanged {
                    active: req.active,
                    reason: reason.as_ref().map(|r| r.as_str().to_owned()),
                    scope: scope_label,
                },
            );
            for evt in runtime_events {
                let _ = self.events.publish(ws_id.clone(), evt);
            }
        }

        Ok(EmergencyBrakeResponse {
            active: req.active,
            reason: reason.map(|r| r.as_str().to_owned()),
            affected_workspaces: target_ids,
            paused_node_count,
        })
    }

    /// Transactionally validates and hot-swaps voice configuration (`Verify -> Prepare -> Commit`).
    pub fn update_voice_config(
        &self,
        workspace_id: &WorkspaceId,
        dto: VoiceConfigDto,
    ) -> Result<VoiceConfigDto, ApiError> {
        let next_voice = dto.into_domain()?;
        let (repo_root, updated_project) = self.with_workspace_mut(workspace_id, |ws| {
            ws.voice_slot
                .reload(next_voice.clone(), &SystemEnvLookup, None)
                .map_err(|err| {
                    ApiError::unprocessable(
                        ApiErrorCode::InvalidRequest,
                        format!("voice configuration verification failed: {err}"),
                        json!({}),
                    )
                })?;
            ws.config.project.voice = next_voice.clone();
            Ok((ws.repo_root.clone(), ws.config.project.clone()))
        })?;

        write_project_toml(&repo_root, &updated_project)
            .map_err(|err| ApiError::internal(err.to_string()))?;
        Ok(VoiceConfigDto::from_domain(&updated_project.voice))
    }

    /// Routes a spoken BOSS transcript via `mellos-voice::ptt_router` and delivers it if confirmed.
    pub fn deliver_ptt_transcript(
        self: &Arc<Self>,
        workspace_id: &WorkspaceId,
        req: &PttTranscriptRequest,
    ) -> Result<PttTranscriptResponse, ApiError> {
        let now = now_timestamp_ms();
        let focused = req
            .focused_node_id
            .as_deref()
            .and_then(|s| NodeId::parse(s).ok());
        let last_announced = req
            .last_announced_node_id
            .as_deref()
            .and_then(|s| NodeId::parse(s).ok());

        let (branch, plan) = self.with_workspace(workspace_id, |ws| {
            let latest_red = {
                let conn = self
                    .store
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                ThoughtRepository::new(conn.conn())
                    .list_active_for_pulse_recovery(&ws.id, &ws.branch)?
                    .into_iter()
                    .filter(|t| t.level() == ThoughtLevel::Red)
                    .max_by_key(mellos_core::data::thought::Thought::created_at)
                    .map(|t| t.node_id().clone())
            };
            let ctx = VoiceRoutingContext {
                focused_node: focused,
                last_announced_node: last_announced,
                latest_red_node: latest_red,
            };
            let plan = route_voice_transcript(&ws.config.topology, &req.transcript, &ctx, now)
                .map_err(|err| {
                    ApiError::unprocessable(ApiErrorCode::InvalidRequest, err.to_string(), json!({}))
                })?;
            Ok((ws.branch.clone(), plan))
        })?;

        let envelope_preview = plan
            .envelopes
            .first()
            .map(Envelope::format_rendered)
            .unwrap_or_default();

        if req.confirm_immediately {
            for envelope in &plan.envelopes {
                let _ = self.with_workspace_mut(workspace_id, |ws| {
                    if let Some(live) = ws.nodes_runtime.get_mut(&envelope.recipient) {
                        live.boss_inbox.push(BossInboxEvent {
                            id: generate_prefixed_id("bev"),
                            message: envelope.body.as_str().to_owned(),
                            trigger: BossTrigger::VoiceCommand,
                            created_at: now,
                        });
                    }
                    Ok(())
                });
                let _ = self.deliver_envelope_to_live_pty(workspace_id, &envelope.recipient, envelope);
                let _ = self.append_boss_message_timeline(
                    workspace_id,
                    branch.clone(),
                    &envelope.recipient,
                    envelope.body.clone(),
                    BossTrigger::VoiceCommand,
                    now,
                );
            }
        }

        Ok(PttTranscriptResponse {
            routed_node_ids: plan.targets,
            delivered: req.confirm_immediately,
            envelope_preview,
        })
    }

    /// Lists causal decision timeline entries (`GET /api/v1/workspaces/:id/timeline`).
    pub fn list_timeline(
        &self,
        workspace_id: &WorkspaceId,
        query: &TimelineQuery,
    ) -> Result<TimelineListResponse, ApiError> {
        // Verify workspace exists.
        self.with_workspace(workspace_id, |_| Ok(()))?;
        let entries = {
            let conn = self
                .store
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            TimelineRepository::new(conn.conn()).list_for_workspace(workspace_id)?
        };
        let limit = query.limit.unwrap_or(50).min(200);
        let filtered: Vec<TimelineEntryDto> = entries
            .iter()
            .filter(|e| {
                query
                    .node_id
                    .as_deref()
                    .is_none_or(|n| e.node_id.as_str() == n)
            })
            .filter(|e| {
                query
                    .group_id
                    .as_deref()
                    .is_none_or(|g| e.group_id.as_ref().is_some_and(|eg| eg.as_str() == g))
            })
            .take(limit)
            .map(TimelineEntryDto::from)
            .collect();

        Ok(TimelineListResponse {
            entries: filtered,
            next_cursor: None,
        })
    }

    pub(crate) fn commit_disk_reload_after_mutation(
        &self,
        workspace_id: &WorkspaceId,
    ) -> Result<(), ApiError> {
        let now = now_timestamp_ms();
        let repo_root = self.with_workspace(workspace_id, |ws| Ok(ws.repo_root.clone()))?;
        let next = load_workspace_from_disk(&repo_root).map_err(|err| {
            ApiError::unprocessable(
                ApiErrorCode::TopologyValidationFailed,
                err.to_string(),
                json!({}),
            )
        })?;
        let evt = self.with_workspace_mut(workspace_id, |ws| {
            ws.config = next;
            ws.topology_error = None;
            sync_node_runtime_map(ws, now);
            let snap = self.build_tree_snapshot_locked(ws)?;
            Ok(tree_updated_event(&snap))
        })?;
        let _ = self.events.publish(workspace_id.clone(), evt);
        Ok(())
    }
}

struct BossMessageTarget {
    branch: NonEmptyText,
    parent_id: Option<NodeId>,
    has_agent: bool,
    is_live: bool,
    image_paths: Vec<NonEmptyText>,
}

struct PreparedPromoteChildren {
    specs: Vec<PromoteChildSpec>,
    child_ids: Vec<NodeId>,
    missions: Vec<(NodeId, Option<String>)>,
}

fn build_promote_child_specs(
    target_dir: &RelDirPath,
    inputs: &[PromoteChildInput],
) -> Result<PreparedPromoteChildren, ApiError> {
    let mut specs = Vec::with_capacity(inputs.len());
    let mut child_ids = Vec::with_capacity(inputs.len());
    let mut missions = Vec::with_capacity(inputs.len());

    for child in inputs {
        let seg = DirSegment::parse(&child.rel_subdir).map_err(|err| {
            ApiError::invalid_request(format!("invalid rel_subdir '{}': {err}", child.rel_subdir))
        })?;
        let child_dir = target_dir.join_segment(&seg);
        let cid = derive_node_id_from_dir(&child_dir);
        let display = NonEmptyText::parse(&child.display_name)
            .map_err(|_| ApiError::invalid_request("child display_name cannot be empty"))?;
        let agent = AgentKind::parse(&child.agent)
            .map_err(|err| ApiError::invalid_request(format!("invalid child agent: {err}")))?;
        let deps = child
            .allowed_deps
            .iter()
            .map(|d| {
                NodeId::parse(d)
                    .map_err(|err| ApiError::invalid_request(format!("invalid dep '{d}': {err}")))
            })
            .collect::<Result<Vec<_>, _>>()?;

        child_ids.push(cid.clone());
        missions.push((cid.clone(), child.mission.clone()));
        specs.push(PromoteChildSpec {
            dir_name: seg,
            node_id: cid,
            display_name: display,
            mode: DirectoryMode::Leaf {
                allowed_deps: deps,
                public_api_globs: Vec::new(),
            },
            agent: Some(agent),
            fallback_agents: Vec::new(),
            git_mode: GitMode::Inherit,
            watch_voice: false,
        });
    }
    Ok(PreparedPromoteChildren {
        specs,
        child_ids,
        missions,
    })
}

fn persist_promoted_nodes(
    repo_root: &mellos_core::data::paths::RepoRoot,
    target_node: &NodeId,
    next_topology: &TreeTopology,
    missions: &[(NodeId, Option<String>)],
) -> Result<(), ApiError> {
    if let Some(promoted_parent) = next_topology.get(target_node) {
        write_node_toml(repo_root, promoted_parent)
            .map_err(|err| ApiError::internal(err.to_string()))?;
    }
    for (cid, mission) in missions {
        if let Some(child_node) = next_topology.get(cid) {
            let abs = node_abs_dir(repo_root, child_node.dir());
            std::fs::create_dir_all(&abs).map_err(|err| ApiError::internal(err.to_string()))?;
            write_node_toml(repo_root, child_node)
                .map_err(|err| ApiError::internal(err.to_string()))?;
            write_charter_md(
                repo_root,
                child_node.dir(),
                child_node.display_name().as_str(),
                mission.as_deref(),
                None,
            )
            .map_err(|err| ApiError::internal(err.to_string()))?;
        }
    }
    Ok(())
}

/// Derives a canonical lowercase `NodeId` from a `RelDirPath` (e.g. `Source/GameCore` -> `source/game-core`).
#[must_use]
pub fn derive_node_id_from_dir(dir: &RelDirPath) -> NodeId {
    if dir.is_root() {
        return NodeId::parse("root").expect("literal 'root' is valid");
    }
    let segments: Vec<String> = dir
        .as_str()
        .split('/')
        .map(slugify_segment)
        .filter(|s| !s.is_empty())
        .collect();
    let candidate = segments.join("/");
    NodeId::parse(&candidate).unwrap_or_else(|_| {
        let fallback = format!("node-{}", generate_non_empty_id("n").as_str().to_ascii_lowercase());
        NodeId::parse(&fallback.replace('_', "-")).expect("fallback node id is valid")
    })
}

fn slugify_segment(seg: &str) -> String {
    let mut out = String::new();
    let mut prev_lower = false;
    for ch in seg.chars() {
        if ch.is_ascii_uppercase() {
            if prev_lower && !out.ends_with('-') {
                out.push('-');
            }
            out.push(ch.to_ascii_lowercase());
            prev_lower = false;
        } else if ch.is_ascii_alphanumeric() {
            out.push(ch);
            prev_lower = ch.is_ascii_lowercase();
        } else if !out.is_empty() && !out.ends_with('-') {
            out.push('-');
            prev_lower = false;
        }
    }
    out.trim_matches('-').to_owned()
}

fn parse_optional_agent(raw: Option<&str>) -> Result<Option<AgentKind>, ApiError> {
    match raw {
        Some(v) if !v.trim().is_empty() => AgentKind::parse(v)
            .map(Some)
            .map_err(|err| ApiError::invalid_request(format!("invalid agent '{v}': {err}"))),
        _ => Ok(None),
    }
}

fn parse_agent_list(raw: &[String]) -> Result<Vec<AgentKind>, ApiError> {
    raw.iter()
        .map(|v| {
            AgentKind::parse(v).map_err(|err| {
                ApiError::invalid_request(format!("invalid fallback agent '{v}': {err}"))
            })
        })
        .collect()
}

fn parse_boss_trigger(raw: &str) -> BossTrigger {
    match raw.trim() {
        "direct_terminal" => BossTrigger::DirectTerminal,
        "conflict_ruling" => BossTrigger::ConflictRuling,
        "voice_command" => BossTrigger::VoiceCommand,
        "triage_approval" => BossTrigger::TriageApproval,
        "right_click_open" => BossTrigger::RightClickOpen,
        _ => BossTrigger::BriefCard,
    }
}

const fn trigger_name(trigger: BossTrigger) -> &'static str {
    match trigger {
        BossTrigger::DirectTerminal => "direct_terminal",
        BossTrigger::BriefCard => "brief_card",
        BossTrigger::ConflictRuling => "conflict_ruling",
        BossTrigger::VoiceCommand => "voice_command",
        BossTrigger::TriageApproval => "triage_approval",
        BossTrigger::RightClickOpen => "right_click_open",
    }
}

pub(crate) fn resolve_attachment_paths(
    ws: &WorkspaceContext,
    attachment_ids: &[String],
) -> Vec<NonEmptyText> {
    let mut image_paths = Vec::new();
    for att_id in attachment_ids {
        if let Some(att) = ws.attachments.get(att_id)
            && let Ok(text) = NonEmptyText::parse(&att.file_path.display().to_string())
        {
            image_paths.push(text);
        }
    }
    image_paths
}
