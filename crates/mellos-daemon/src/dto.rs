use std::collections::BTreeMap;

use mellos_core::data::identity::{BossTrigger, SenderIdentity, SystemEventKind};
use mellos_core::data::node::{
    AgentKind, BoundaryLevel, ContractApprover, DirectoryMode, GitMode, ManagedNode, NodeId,
};
use mellos_core::data::paths::{RelDirPath, RelGlob};
use mellos_core::data::project::{
    AsrHttpConfig, AsrProvider, ProjectConfig, TtsHttpConfig, TtsProvider, VoiceAnnouncePolicy,
    VoiceConfig, WakePolicy,
};
use mellos_core::data::text::NonEmptyText;
use mellos_core::data::thought::{
    NodeGateState, NodeRuntimeState, ParticipationMode, PulseColor, Thought, ThoughtCategory,
    ThoughtId, ThoughtLevel, ThoughtStatus,
};
use mellos_core::data::timestamp::TimestampMs;
use mellos_core::data::tree::TreeTopology;
use mellos_core::data::work_order::{OrderGroupId, OrderKind, OrderState, WorkOrder, WorkOrderId};
use mellos_core::rules::build_attribution::{
    AttributedDiagnostic, DiagnosticAttribution, DiagnosticSeverity,
};
use mellos_core::rules::pulse_routing::NodePulse;
use mellos_store::approvals::{
    ApprovalId, ApprovalStatus, DirectoryDeleteApproval, WaiverRecord, WaiverRecordState,
};
use mellos_store::metrics_repo::{AntiDemoCategory, AntiDemoFindingRecord, AntiDemoSeverity};
use mellos_store::timeline::{DecisionTimelineEntry, TimelineEventKind};
use mellos_store::workspaces::WorkspaceId;
use percent_encoding::percent_decode_str;
use serde::{Deserialize, Serialize};

use crate::api_error::ApiError;

/// Decodes a `:node` URL path segment (`encodeURIComponent(node_id)` + `"~root"` root alias).
pub fn decode_node_param(raw: &str, tree: &TreeTopology) -> Result<NodeId, ApiError> {
    let decoded = percent_decode_str(raw)
        .decode_utf8()
        .map_err(|_| ApiError::invalid_request(format!("invalid UTF-8 in node param '{raw}'")))?;
    let trimmed = decoded.trim();
    if trimmed == "~root" || trimmed == "." {
        return Ok(tree.root().id().clone());
    }
    NodeId::parse(trimmed)
        .map_err(|err| ApiError::invalid_request(format!("invalid node_id '{trimmed}': {err}")))
}

/// An expiry someone sets now: a time that has already passed would expire the moment it is set.
pub fn parse_future_expiry(raw: &str) -> Result<TimestampMs, ApiError> {
    let expires_at = TimestampMs::parse_rfc3339(raw)
        .map_err(|err| ApiError::invalid_request(format!("invalid expires_at: {err}")))?;
    let now = crate::id_gen::now_timestamp_ms();
    if !expires_at.is_after(now) {
        return Err(ApiError::invalid_request(format!(
            "expires_at ({}) must be later than now ({})",
            expires_at.to_rfc3339(),
            now.to_rfc3339()
        )));
    }
    Ok(expires_at)
}

/// The mode a caller declares for a new unit, by name. `allowed_deps` applies to `unit` and
/// `expires_at` to `sandbox`.
pub fn declared_mode_from_input(
    mode: &str,
    allowed_deps: &[String],
    expires_at: Option<&str>,
) -> Result<DirectoryMode, ApiError> {
    match mode.trim() {
        "unit" => Ok(DirectoryMode::Unit {
            allowed_deps: parse_node_ids(allowed_deps, "allowed_deps")?,
            public_api_globs: Vec::new(),
        }),
        "contract" => Ok(DirectoryMode::Contract {
            allowed_readers: Vec::new(),
            approver: ContractApprover::Parent,
            public_api_globs: Vec::new(),
        }),
        "frozen" => Ok(DirectoryMode::Frozen),
        "sandbox" => {
            let exp = match expires_at {
                Some(raw) if !raw.trim().is_empty() => Some(parse_future_expiry(raw)?),
                _ => None,
            };
            Ok(DirectoryMode::Sandbox { expires_at: exp })
        }
        "manager" | "leaf" => Err(ApiError::invalid_request(format!(
            "'{}' is not a mode to declare: every ordinary unit has mode 'unit', and is a \
             manager while it has child units and a leaf while it has none",
            mode.trim()
        ))),
        other => Err(ApiError::invalid_request(format!(
            "invalid directory mode '{other}': expected unit, contract, frozen or sandbox"
        ))),
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "mode", rename_all = "snake_case")]
pub enum DirectoryModeDto {
    Unit {
        #[serde(default)]
        allowed_deps: Vec<String>,
        #[serde(default)]
        public_api_globs: Vec<String>,
    },
    Contract {
        #[serde(default)]
        allowed_readers: Vec<String>,
        #[serde(default = "default_contract_approver")]
        approver: String,
        #[serde(default)]
        public_api_globs: Vec<String>,
    },
    Frozen,
    Sandbox {
        expires_at: Option<String>,
    },
}

fn default_contract_approver() -> String {
    "parent".to_owned()
}

impl DirectoryModeDto {
    #[must_use]
    pub fn from_domain(mode: &DirectoryMode) -> Self {
        match mode {
            DirectoryMode::Unit {
                allowed_deps,
                public_api_globs,
            } => Self::Unit {
                allowed_deps: allowed_deps
                    .iter()
                    .map(|id| id.as_str().to_owned())
                    .collect(),
                public_api_globs: public_api_globs
                    .iter()
                    .map(|g| g.as_str().to_owned())
                    .collect(),
            },
            DirectoryMode::Contract {
                allowed_readers,
                approver,
                public_api_globs,
            } => Self::Contract {
                allowed_readers: allowed_readers
                    .iter()
                    .map(|id| id.as_str().to_owned())
                    .collect(),
                approver: approver.as_str().to_owned(),
                public_api_globs: public_api_globs
                    .iter()
                    .map(|g| g.as_str().to_owned())
                    .collect(),
            },
            DirectoryMode::Frozen => Self::Frozen,
            DirectoryMode::Sandbox { expires_at } => Self::Sandbox {
                expires_at: expires_at.map(TimestampMs::to_rfc3339),
            },
        }
    }

    pub fn into_domain(self) -> Result<DirectoryMode, ApiError> {
        match self {
            Self::Unit {
                allowed_deps,
                public_api_globs,
            } => {
                let deps = parse_node_ids(&allowed_deps, "allowed_deps")?;
                let globs = parse_globs(&public_api_globs, "public_api_globs")?;
                Ok(DirectoryMode::Unit {
                    allowed_deps: deps,
                    public_api_globs: globs,
                })
            }
            Self::Contract {
                allowed_readers,
                approver,
                public_api_globs,
            } => {
                let readers = parse_node_ids(&allowed_readers, "allowed_readers")?;
                let parsed_approver = ContractApprover::parse(&approver).ok_or_else(|| {
                    ApiError::invalid_request(format!(
                        "invalid contract approver '{approver}' (expected 'parent' or 'boss')"
                    ))
                })?;
                let globs = parse_globs(&public_api_globs, "public_api_globs")?;
                Ok(DirectoryMode::Contract {
                    allowed_readers: readers,
                    approver: parsed_approver,
                    public_api_globs: globs,
                })
            }
            Self::Frozen => Ok(DirectoryMode::Frozen),
            Self::Sandbox { expires_at } => {
                let parsed_expiry = expires_at.as_deref().map(parse_future_expiry).transpose()?;
                Ok(DirectoryMode::Sandbox {
                    expires_at: parsed_expiry,
                })
            }
        }
    }
}

fn parse_globs(raw: &[String], field: &str) -> Result<Vec<RelGlob>, ApiError> {
    raw.iter()
        .map(|s| {
            RelGlob::parse(s)
                .map_err(|err| ApiError::invalid_request(format!("invalid {field} '{s}': {err}")))
        })
        .collect()
}

fn parse_node_ids(raw: &[String], field: &str) -> Result<Vec<NodeId>, ApiError> {
    raw.iter()
        .map(|s| {
            NodeId::parse(s)
                .map_err(|err| ApiError::invalid_request(format!("invalid {field} '{s}': {err}")))
        })
        .collect()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TtsHttpDto {
    pub endpoint_url: String,
    pub voice_id: Option<String>,
    pub api_key_env: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AsrHttpDto {
    pub endpoint_url: String,
    pub model: Option<String>,
    pub api_key_env: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VoiceConfigDto {
    pub enabled: bool,
    pub announce_policy: String,
    pub tts_provider: String,
    pub tts_http: Option<TtsHttpDto>,
    pub asr_provider: String,
    pub asr_http: Option<AsrHttpDto>,
    pub ptt_hotkey: String,
}

impl VoiceConfigDto {
    #[must_use]
    pub fn from_domain(cfg: &VoiceConfig) -> Self {
        Self {
            enabled: cfg.enabled,
            announce_policy: cfg.announce_policy.as_str().to_owned(),
            tts_provider: cfg.tts_provider.as_str().to_owned(),
            tts_http: cfg.tts_http.as_ref().map(|h| TtsHttpDto {
                endpoint_url: h.endpoint_url.as_str().to_owned(),
                voice_id: h.voice_id.as_ref().map(|v| v.as_str().to_owned()),
                api_key_env: h.api_key_env.as_ref().map(|v| v.as_str().to_owned()),
            }),
            asr_provider: cfg.asr_provider.as_str().to_owned(),
            asr_http: cfg.asr_http.as_ref().map(|h| AsrHttpDto {
                endpoint_url: h.endpoint_url.as_str().to_owned(),
                model: h.model.as_ref().map(|v| v.as_str().to_owned()),
                api_key_env: h.api_key_env.as_ref().map(|v| v.as_str().to_owned()),
            }),
            ptt_hotkey: cfg.ptt_hotkey.as_str().to_owned(),
        }
    }

    pub fn into_domain(self) -> Result<VoiceConfig, ApiError> {
        let announce_policy =
            VoiceAnnouncePolicy::parse(&self.announce_policy).ok_or_else(|| {
                ApiError::invalid_request(format!(
                    "invalid announce_policy '{}'",
                    self.announce_policy
                ))
            })?;
        let tts_provider = TtsProvider::parse(&self.tts_provider).ok_or_else(|| {
            ApiError::invalid_request(format!("invalid tts_provider '{}'", self.tts_provider))
        })?;
        let tts_http = match self.tts_http {
            Some(h) => Some(TtsHttpConfig {
                endpoint_url: NonEmptyText::parse(&h.endpoint_url).map_err(|_| {
                    ApiError::invalid_request("tts_http.endpoint_url cannot be empty")
                })?,
                voice_id: parse_opt_non_empty(h.voice_id, "tts_http.voice_id")?,
                api_key_env: parse_opt_non_empty(h.api_key_env, "tts_http.api_key_env")?,
            }),
            None => None,
        };
        if tts_provider == TtsProvider::Http && tts_http.is_none() {
            return Err(ApiError::invalid_request(
                "tts_provider 'http' requires tts_http configuration",
            ));
        }
        let asr_provider = AsrProvider::parse(&self.asr_provider).ok_or_else(|| {
            ApiError::invalid_request(format!("invalid asr_provider '{}'", self.asr_provider))
        })?;
        let asr_http = match self.asr_http {
            Some(h) => Some(AsrHttpConfig {
                endpoint_url: NonEmptyText::parse(&h.endpoint_url).map_err(|_| {
                    ApiError::invalid_request("asr_http.endpoint_url cannot be empty")
                })?,
                model: parse_opt_non_empty(h.model, "asr_http.model")?,
                api_key_env: parse_opt_non_empty(h.api_key_env, "asr_http.api_key_env")?,
            }),
            None => None,
        };
        if asr_provider == AsrProvider::Http && asr_http.is_none() {
            return Err(ApiError::invalid_request(
                "asr_provider 'http' requires asr_http configuration",
            ));
        }
        let ptt_hotkey = NonEmptyText::parse(&self.ptt_hotkey)
            .map_err(|_| ApiError::invalid_request("ptt_hotkey cannot be empty"))?;

        Ok(VoiceConfig {
            enabled: self.enabled,
            announce_policy,
            tts_provider,
            tts_http,
            asr_provider,
            asr_http,
            ptt_hotkey,
        })
    }
}

fn parse_opt_non_empty(raw: Option<String>, field: &str) -> Result<Option<NonEmptyText>, ApiError> {
    match raw {
        Some(v) => NonEmptyText::parse(&v)
            .map(Some)
            .map_err(|_| ApiError::invalid_request(format!("{field} cannot be blank"))),
        None => Ok(None),
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct WorkspaceSummaryDto {
    pub id: WorkspaceId,
    pub name: String,
    pub repo_root: String,
    pub branch: String,
    pub participation_mode: ParticipationMode,
    pub boss_familiarity: Option<mellos_core::data::boss_profile::BossFamiliarity>,
    pub emergency_brake_active: bool,
    pub emergency_brake_reason: Option<String>,
    pub max_active_agents: u16,
    pub wake_policy: WakePolicy,
    pub active_agent_count: usize,
    pub pending_boss_decisions: usize,
    pub voice_config: VoiceConfigDto,
}

#[derive(Debug, Clone, Serialize)]
pub struct TreeNodeDto {
    pub id: NodeId,
    pub parent_id: Option<NodeId>,
    pub rel_dir: String,
    pub display_name: String,
    pub mode_config: DirectoryModeDto,
    pub agent: Option<AgentKind>,
    pub fallback_agents: Vec<AgentKind>,
    pub git_mode: GitMode,
    pub effective_git_mode: &'static str,
    pub boundary_level: BoundaryLevel,
    pub watch_voice: bool,
    pub runtime_state: NodeRuntimeState,
    pub gate_state: NodeGateState,
    pub own_pulse: PulseColor,
    pub effective_pulse: PulseColor,
    pub bubbled_red_count: usize,
    pub bubbled_yellow_count: usize,
    pub unread_thoughts: usize,
    pub active_pty_id: Option<String>,
    pub awaiting_boss_key: bool,
    pub queued_terminal_messages: usize,
    pub session_id: Option<String>,
    pub last_seen_commit: Option<String>,
    pub has_handoff: bool,
    pub children: Vec<NodeId>,
}

#[derive(Debug)]
pub struct TreeNodeViewInput<'a> {
    pub node: &'a ManagedNode,
    pub active_agent: Option<AgentKind>,
    pub parent_id: Option<NodeId>,
    pub children: Vec<NodeId>,
    pub effective_git_mode: GitMode,
    pub boundary_level: BoundaryLevel,
    pub runtime_state: NodeRuntimeState,
    pub gate_state: NodeGateState,
    pub pulse: &'a NodePulse,
    pub unread_thoughts: usize,
    pub active_pty_id: Option<String>,
    pub awaiting_boss_key: bool,
    pub queued_terminal_messages: usize,
    pub session_id: Option<String>,
    pub last_seen_commit: Option<String>,
    pub has_handoff: bool,
}

impl TreeNodeDto {
    #[must_use]
    pub fn build(input: TreeNodeViewInput<'_>) -> Self {
        let effective_git_mode = match input.effective_git_mode {
            GitMode::PerNodeWorktree => "per_node_worktree",
            GitMode::SingleWorktree | GitMode::Inherit => "single_worktree",
        };
        let rel_dir = if input.node.dir().is_root() {
            String::new()
        } else {
            input.node.dir().as_str().to_owned()
        };
        Self {
            id: input.node.id().clone(),
            parent_id: input.parent_id,
            rel_dir,
            display_name: input.node.display_name().as_str().to_owned(),
            mode_config: DirectoryModeDto::from_domain(input.node.mode()),
            agent: input.active_agent.or_else(|| input.node.agent().cloned()),
            fallback_agents: input.node.fallback_agents().to_vec(),
            git_mode: input.node.git_mode(),
            effective_git_mode,
            boundary_level: input.boundary_level,
            watch_voice: input.node.watch_voice(),
            runtime_state: input.runtime_state,
            gate_state: input.gate_state,
            own_pulse: input.pulse.own_color,
            effective_pulse: input.pulse.effective_color,
            bubbled_red_count: input.pulse.subtree_open_red,
            bubbled_yellow_count: input.pulse.subtree_open_yellow,
            unread_thoughts: input.unread_thoughts,
            active_pty_id: input.active_pty_id,
            awaiting_boss_key: input.awaiting_boss_key,
            queued_terminal_messages: input.queued_terminal_messages,
            session_id: input.session_id,
            last_seen_commit: input.last_seen_commit,
            has_handoff: input.has_handoff,
            children: input.children,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct UnmanagedDirDto {
    pub rel_dir: String,
    pub owner_node_id: NodeId,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct DependencyEdgeDto {
    pub from_node: NodeId,
    pub to_node: NodeId,
    pub declared: bool,
    pub illegal: bool,
    pub reason: Option<String>,
    pub active_order_count: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct AntiDemoFindingDto {
    pub severity: AntiDemoSeverity,
    pub category: AntiDemoCategory,
    pub rel_path: String,
    pub line: Option<u32>,
    pub summary: String,
    pub reviewer_agent: AgentKind,
}

impl From<&AntiDemoFindingRecord> for AntiDemoFindingDto {
    fn from(rec: &AntiDemoFindingRecord) -> Self {
        Self {
            severity: rec.severity,
            category: rec.category,
            rel_path: rec.rel_path.as_str().to_owned(),
            line: rec.line,
            summary: rec.summary.as_str().to_owned(),
            reviewer_agent: rec.reviewer_agent.clone(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ThoughtOptionDto {
    pub id: String,
    pub label: String,
    pub tradeoff: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ConflictContextDto {
    pub parent_node_id: NodeId,
    pub parent_display_name: String,
    pub work_order_id: WorkOrderId,
    pub work_order_title: String,
    pub parent_intent: String,
    pub parent_acceptance_criteria: Vec<String>,
    pub child_reason: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct ThoughtDto {
    pub id: ThoughtId,
    pub workspace_id: WorkspaceId,
    pub branch: String,
    pub node_id: NodeId,
    pub node_display_name: String,
    pub level: ThoughtLevel,
    pub category: ThoughtCategory,
    pub status: &'static str,
    pub summary: String,
    pub evidence: Vec<String>,
    pub options: Vec<ThoughtOptionDto>,
    pub conflict_context: Option<ConflictContextDto>,
    pub boss_reply: Option<String>,
    pub resolution: Option<String>,
    pub created_at: TimestampMs,
    pub updated_at: TimestampMs,
}

impl ThoughtDto {
    #[must_use]
    pub fn from_domain(
        thought: &Thought,
        workspace_id: &WorkspaceId,
        branch: &str,
        tree: &TreeTopology,
        related_order: Option<&WorkOrder>,
        latest_boss_reply: Option<String>,
    ) -> Self {
        let node_display_name = tree.get(thought.node_id()).map_or_else(
            || thought.node_id().as_str().to_owned(),
            |n| n.display_name().as_str().to_owned(),
        );

        let (status, resolution, updated_at) = match thought.status() {
            ThoughtStatus::Open => ("open", None, thought.created_at()),
            ThoughtStatus::Watchlist => ("watchlist", None, thought.created_at()),
            ThoughtStatus::Resolved {
                resolution,
                resolved_at,
            } => (
                "resolved",
                Some(resolution.as_str().to_owned()),
                *resolved_at,
            ),
        };

        let conflict_context = related_order.map(|order| {
            let parent_display_name = tree.get(order.from_node()).map_or_else(
                || order.from_node().as_str().to_owned(),
                |n| n.display_name().as_str().to_owned(),
            );
            ConflictContextDto {
                parent_node_id: order.from_node().clone(),
                parent_display_name,
                work_order_id: order.id().clone(),
                work_order_title: order.title().as_str().to_owned(),
                parent_intent: order.intent().as_str().to_owned(),
                parent_acceptance_criteria: order
                    .acceptance_criteria()
                    .iter()
                    .map(|c| c.as_str().to_owned())
                    .collect(),
                child_reason: thought.summary().as_str().to_owned(),
            }
        });

        Self {
            id: thought.id().clone(),
            workspace_id: workspace_id.clone(),
            branch: branch.to_owned(),
            node_id: thought.node_id().clone(),
            node_display_name,
            level: thought.level(),
            category: thought.category(),
            status,
            summary: thought.summary().as_str().to_owned(),
            evidence: thought
                .evidence()
                .iter()
                .map(|p| p.as_str().to_owned())
                .collect(),
            options: thought
                .options()
                .iter()
                .map(|o| ThoughtOptionDto {
                    id: o.id.as_str().to_owned(),
                    label: o.label.as_str().to_owned(),
                    tradeoff: o.tradeoff.as_str().to_owned(),
                })
                .collect(),
            conflict_context,
            boss_reply: latest_boss_reply,
            resolution,
            created_at: thought.created_at(),
            updated_at,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RejectionPayloadDto {
    pub violated_rule: String,
    pub alternative: String,
    pub tradeoff: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct WorkOrderDto {
    pub id: WorkOrderId,
    pub workspace_id: WorkspaceId,
    pub branch: String,
    pub group_id: Option<OrderGroupId>,
    pub from_node: NodeId,
    pub to_node: NodeId,
    pub sender_identity: SenderIdentity,
    pub title: String,
    pub intent: String,
    pub acceptance_criteria: Vec<String>,
    pub state: &'static str,
    pub round: u8,
    pub max_rounds: u8,
    pub rejection: Option<RejectionPayloadDto>,
    pub completion_summary: Option<String>,
    pub verification_notes: Option<String>,
    pub created_at: TimestampMs,
    pub updated_at: TimestampMs,
}

impl WorkOrderDto {
    #[must_use]
    pub fn from_domain(
        order: &WorkOrder,
        workspace_id: &WorkspaceId,
        branch: &str,
        max_rounds: u8,
    ) -> Self {
        let sender_identity = match order.kind() {
            OrderKind::Delegation => SenderIdentity::manager(order.from_node().clone()),
            OrderKind::PeerRequest => SenderIdentity::peer(order.from_node().clone()),
        };

        let (rejection, completion_summary, verification_notes) = match order.state() {
            OrderState::Rejected { payload, .. } => (
                Some(RejectionPayloadDto {
                    violated_rule: payload.violated_rule().as_str().to_owned(),
                    alternative: payload.alternative().as_str().to_owned(),
                    tradeoff: payload.tradeoff().as_str().to_owned(),
                }),
                None,
                None,
            ),
            OrderState::Completed {
                summary,
                verification_notes,
                ..
            } => (
                None,
                Some(summary.as_str().to_owned()),
                Some(verification_notes.as_str().to_owned()),
            ),
            _ => (None, None, None),
        };

        Self {
            id: order.id().clone(),
            workspace_id: workspace_id.clone(),
            branch: branch.to_owned(),
            group_id: order.group_id().cloned(),
            from_node: order.from_node().clone(),
            to_node: order.to_node().clone(),
            sender_identity,
            title: order.title().as_str().to_owned(),
            intent: order.intent().as_str().to_owned(),
            acceptance_criteria: order
                .acceptance_criteria()
                .iter()
                .map(|c| c.as_str().to_owned())
                .collect(),
            state: order.state().kind_name(),
            round: order.round_count(),
            max_rounds,
            rejection,
            completion_summary,
            verification_notes,
            created_at: order.created_at(),
            updated_at: order.updated_at(),
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct WaiverDto {
    pub id: String,
    pub workspace_id: WorkspaceId,
    pub node_id: NodeId,
    pub rule: String,
    pub reason: String,
    pub scope_files: Vec<String>,
    pub status: &'static str,
    pub expires_at: TimestampMs,
    pub approved_by_boss_at: Option<TimestampMs>,
    pub created_at: TimestampMs,
}

impl WaiverDto {
    #[must_use]
    pub fn from_record(rec: &WaiverRecord, now: TimestampMs) -> Self {
        match &rec.state {
            WaiverRecordState::PendingBoss { request } => Self {
                id: request.id().as_str().to_owned(),
                workspace_id: rec.workspace_id.clone(),
                node_id: request.node_id().clone(),
                rule: request.rule().as_str().to_owned(),
                reason: request.reason().as_str().to_owned(),
                scope_files: request
                    .scope_files()
                    .iter()
                    .map(|p| p.as_str().to_owned())
                    .collect(),
                status: "pending_boss",
                expires_at: request.expires_at(),
                approved_by_boss_at: None,
                created_at: request.requested_at(),
            },
            WaiverRecordState::Approved { waiver } => {
                let status = if waiver.expires_at().is_expired_at(now) {
                    "expired"
                } else {
                    "approved"
                };
                Self {
                    id: waiver.id().as_str().to_owned(),
                    workspace_id: rec.workspace_id.clone(),
                    node_id: waiver.node_id().clone(),
                    rule: waiver.rule().as_str().to_owned(),
                    reason: waiver.reason().as_str().to_owned(),
                    scope_files: waiver
                        .scope_files()
                        .iter()
                        .map(|p| p.as_str().to_owned())
                        .collect(),
                    status,
                    expires_at: waiver.expires_at(),
                    approved_by_boss_at: Some(waiver.approved_at()),
                    created_at: waiver.approved_at(),
                }
            }
            WaiverRecordState::Rejected { request, .. } => Self {
                id: request.id().as_str().to_owned(),
                workspace_id: rec.workspace_id.clone(),
                node_id: request.node_id().clone(),
                rule: request.rule().as_str().to_owned(),
                reason: request.reason().as_str().to_owned(),
                scope_files: request
                    .scope_files()
                    .iter()
                    .map(|p| p.as_str().to_owned())
                    .collect(),
                status: "rejected",
                expires_at: request.expires_at(),
                approved_by_boss_at: None,
                created_at: request.requested_at(),
            },
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct DirectoryDeleteApprovalDto {
    pub id: ApprovalId,
    pub workspace_id: WorkspaceId,
    pub requested_by_node: NodeId,
    pub target_rel_path: String,
    pub target_node_id: Option<NodeId>,
    pub is_non_empty: bool,
    pub is_managed: bool,
    pub file_count: u64,
    pub reason: String,
    pub status: ApprovalStatus,
    pub decided_at: Option<TimestampMs>,
    pub created_at: TimestampMs,
}

impl From<&DirectoryDeleteApproval> for DirectoryDeleteApprovalDto {
    fn from(rec: &DirectoryDeleteApproval) -> Self {
        Self {
            id: rec.id.clone(),
            workspace_id: rec.workspace_id.clone(),
            requested_by_node: rec.requested_by_node.clone(),
            target_rel_path: rec.target_rel_path.as_str().to_owned(),
            target_node_id: rec.target_node_id.clone(),
            is_non_empty: rec.is_non_empty,
            is_managed: rec.is_managed,
            file_count: rec.file_count,
            reason: rec.reason.as_str().to_owned(),
            status: rec.status,
            decided_at: rec.decided_at,
            created_at: rec.created_at,
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct AttributedDiagnosticDto {
    pub file_path: String,
    pub line: Option<u32>,
    pub column: Option<u32>,
    pub severity: &'static str,
    pub message: String,
    pub owner_node_id: Option<NodeId>,
    pub attribution: &'static str,
}

impl From<&AttributedDiagnostic> for AttributedDiagnosticDto {
    fn from(item: &AttributedDiagnostic) -> Self {
        let severity = match item.diagnostic.severity {
            DiagnosticSeverity::Error => "error",
            DiagnosticSeverity::Warning => "warning",
        };
        let attribution = match &item.attribution {
            DiagnosticAttribution::SelfError => "self_error",
            DiagnosticAttribution::ContractBreakage { .. } => "contract_breakage",
            DiagnosticAttribution::CrossNodeBreakage { .. }
            | DiagnosticAttribution::SandboxLeak { .. } => "cross_node_breakage",
        };
        Self {
            file_path: item.diagnostic.file.as_str().to_owned(),
            line: item.diagnostic.line,
            column: item.diagnostic.column,
            severity,
            message: item.diagnostic.message.as_str().to_owned(),
            owner_node_id: Some(item.owner_node.clone()),
            attribution,
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct TimelineEntryDto {
    pub id: String,
    pub workspace_id: WorkspaceId,
    pub branch: String,
    pub node_id: NodeId,
    pub kind: TimelineEventKind,
    pub summary: String,
    pub thought_id: Option<ThoughtId>,
    pub work_order_id: Option<WorkOrderId>,
    pub group_id: Option<OrderGroupId>,
    pub waiver_id: Option<String>,
    pub commit_hash: Option<String>,
    pub actor: SenderIdentity,
    pub created_at: TimestampMs,
}

impl From<&DecisionTimelineEntry> for TimelineEntryDto {
    fn from(entry: &DecisionTimelineEntry) -> Self {
        Self {
            id: entry.id.as_str().to_owned(),
            workspace_id: entry.workspace_id.clone(),
            branch: entry.branch.as_str().to_owned(),
            node_id: entry.node_id.clone(),
            kind: entry.kind,
            summary: entry.summary.as_str().to_owned(),
            thought_id: entry.thought_id.clone(),
            work_order_id: entry.work_order_id.clone(),
            group_id: entry.group_id.clone(),
            waiver_id: entry.waiver_id.as_ref().map(|w| w.as_str().to_owned()),
            commit_hash: entry.commit_hash.as_ref().map(|c| c.as_str().to_owned()),
            actor: decode_actor_label(entry.actor_label.as_str()),
            created_at: entry.created_at,
        }
    }
}

#[must_use]
pub fn decode_actor_label(label: &str) -> SenderIdentity {
    if let Some(rest) = label.strip_prefix("BOSS:") {
        let trigger = match rest {
            "direct_terminal" => BossTrigger::DirectTerminal,
            "brief_card" => BossTrigger::BriefCard,
            "conflict_ruling" => BossTrigger::ConflictRuling,
            "voice_command" => BossTrigger::VoiceCommand,
            "right_click_open" => BossTrigger::RightClickOpen,
            _ => BossTrigger::TriageApproval,
        };
        return SenderIdentity::boss(trigger, None);
    }
    if label == "BOSS" {
        return SenderIdentity::boss(BossTrigger::TriageApproval, None);
    }
    if let Some(node_str) = label.strip_prefix("MANAGER:")
        && let Ok(nid) = NodeId::parse(node_str)
    {
        return SenderIdentity::manager(nid);
    }
    if let Some(node_str) = label.strip_prefix("PEER:")
        && let Ok(nid) = NodeId::parse(node_str)
    {
        return SenderIdentity::peer(nid);
    }
    SenderIdentity::system(SystemEventKind::BossOverrideCc)
}

/// Computes declared dependency edges plus active order counts for the Global Topology Map.
#[must_use]
pub fn compute_dependency_edges(
    tree: &TreeTopology,
    orders: &[WorkOrder],
) -> Vec<DependencyEdgeDto> {
    let mut order_counts: BTreeMap<(NodeId, NodeId), usize> = BTreeMap::new();
    for order in orders {
        if !order.state().is_terminal() {
            *order_counts
                .entry((order.from_node().clone(), order.to_node().clone()))
                .or_insert(0) += 1;
        }
    }

    let mut edges = Vec::new();
    for node in tree.nodes() {
        if let DirectoryMode::Unit { allowed_deps, .. } = node.mode() {
            for dep in allowed_deps {
                let active_order_count = order_counts
                    .get(&(node.id().clone(), dep.clone()))
                    .copied()
                    .unwrap_or(0)
                    + order_counts
                        .get(&(dep.clone(), node.id().clone()))
                        .copied()
                        .unwrap_or(0);
                edges.push(DependencyEdgeDto {
                    from_node: node.id().clone(),
                    to_node: dep.clone(),
                    declared: true,
                    illegal: false,
                    reason: None,
                    active_order_count,
                });
            }
        }
    }
    edges
}

/// Computes effective Git mode for a node against the project's default mode.
#[must_use]
pub const fn effective_git_mode(node: &ManagedNode, project: &ProjectConfig) -> GitMode {
    match node.git_mode() {
        GitMode::Inherit => project.git.default_mode(),
        other => other,
    }
}

/// Formats a normalized `RelDirPath` relative to `repo_root` into a display string.
#[must_use]
pub fn display_rel_dir(dir: &RelDirPath) -> String {
    if dir.is_root() {
        String::new()
    } else {
        dir.as_str().to_owned()
    }
}
