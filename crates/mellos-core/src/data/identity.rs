use std::fmt::Write;

use serde::Serialize;

use crate::data::node::NodeId;
use crate::data::paths::RelDirPath;
use crate::data::text::NonEmptyText;
use crate::data::timestamp::TimestampMs;
use crate::data::work_order::WorkOrderId;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum BossTrigger {
    DirectTerminal,
    BriefCard,
    ConflictRuling,
    VoiceCommand,
    TriageApproval,
    RightClickOpen,
}

impl BossTrigger {
    #[must_use]
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim() {
            "direct_terminal" => Some(Self::DirectTerminal),
            "brief_card" => Some(Self::BriefCard),
            "conflict_ruling" => Some(Self::ConflictRuling),
            "voice_command" => Some(Self::VoiceCommand),
            "triage_approval" => Some(Self::TriageApproval),
            "right_click_open" => Some(Self::RightClickOpen),
            _ => None,
        }
    }

    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::DirectTerminal => "direct_terminal",
            Self::BriefCard => "brief_card",
            Self::ConflictRuling => "conflict_ruling",
            Self::VoiceCommand => "voice_command",
            Self::TriageApproval => "triage_approval",
            Self::RightClickOpen => "right_click_open",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SystemEventKind {
    ColdStartGitDiff,
    BoundaryBlock,
    BuildFailure,
    ScopeGateResult,
    WaiverExpired,
    BossOverrideCc,
    BranchSwitched,
    EmergencyBrake,
    HandoffInitiated,
}

impl SystemEventKind {
    #[must_use]
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim() {
            "cold_start_git_diff" => Some(Self::ColdStartGitDiff),
            "boundary_block" => Some(Self::BoundaryBlock),
            "build_failure" => Some(Self::BuildFailure),
            "scope_gate_result" => Some(Self::ScopeGateResult),
            "waiver_expired" => Some(Self::WaiverExpired),
            "boss_override_cc" => Some(Self::BossOverrideCc),
            "branch_switched" => Some(Self::BranchSwitched),
            "emergency_brake" => Some(Self::EmergencyBrake),
            "handoff_initiated" => Some(Self::HandoffInitiated),
            _ => None,
        }
    }

    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::ColdStartGitDiff => "cold_start_git_diff",
            Self::BoundaryBlock => "boundary_block",
            Self::BuildFailure => "build_failure",
            Self::ScopeGateResult => "scope_gate_result",
            Self::WaiverExpired => "waiver_expired",
            Self::BossOverrideCc => "boss_override_cc",
            Self::BranchSwitched => "branch_switched",
            Self::EmergencyBrake => "emergency_brake",
            Self::HandoffInitiated => "handoff_initiated",
        }
    }
}

/// Four-level unforgeable sender identity stamped by the control plane.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "role", rename_all = "snake_case")]
pub enum SenderIdentity {
    Boss {
        trigger: BossTrigger,
        clicked_path: Option<RelDirPath>,
    },
    Manager {
        node_id: NodeId,
    },
    Peer {
        node_id: NodeId,
    },
    System {
        event_kind: SystemEventKind,
    },
}

impl SenderIdentity {
    #[must_use]
    pub const fn boss(trigger: BossTrigger, clicked_path: Option<RelDirPath>) -> Self {
        Self::Boss {
            trigger,
            clicked_path,
        }
    }

    #[must_use]
    pub const fn manager(node_id: NodeId) -> Self {
        Self::Manager { node_id }
    }

    #[must_use]
    pub const fn peer(node_id: NodeId) -> Self {
        Self::Peer { node_id }
    }

    #[must_use]
    pub const fn system(event_kind: SystemEventKind) -> Self {
        Self::System { event_kind }
    }

    #[must_use]
    pub const fn is_boss(&self) -> bool {
        matches!(self, Self::Boss { .. })
    }

    #[must_use]
    pub fn label(&self) -> String {
        match self {
            Self::Boss {
                trigger,
                clicked_path,
            } => match clicked_path {
                Some(path) => format!("BOSS ({}) | TRIGGER: {path}", trigger.as_str()),
                None => format!("BOSS ({})", trigger.as_str()),
            },
            Self::Manager { node_id } => format!("MANAGER:{node_id}"),
            Self::Peer { node_id } => format!("PEER:{node_id}"),
            Self::System { event_kind } => format!("SYSTEM:{}", event_kind.as_str()),
        }
    }
}

/// Structured message envelope delivered to a managed directory node.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Envelope {
    pub sender: SenderIdentity,
    pub recipient: NodeId,
    pub body: NonEmptyText,
    pub active_order_id: Option<WorkOrderId>,
    pub image_attachments: Vec<NonEmptyText>,
    pub created_at: TimestampMs,
}

impl Envelope {
    #[must_use]
    pub fn format_header(&self) -> String {
        let mut header = format!("[MELLOS EVENT | WHO: {}", self.sender.label());
        if let Some(order_id) = &self.active_order_id {
            header.push_str(" | ACTIVE_ORDER: ");
            header.push_str(order_id.as_str());
        }
        header.push(']');
        header
    }

    #[must_use]
    pub fn format_rendered(&self) -> String {
        let tag = match &self.sender {
            SenderIdentity::Boss { .. } => "BOSS",
            SenderIdentity::Manager { .. } => "MANAGER",
            SenderIdentity::Peer { .. } => "PEER",
            SenderIdentity::System { .. } => "SYSTEM",
        };
        let mut out = self.format_header();
        for path in &self.image_attachments {
            out.push_str("\n[IMAGE_ATTACHMENT: ");
            out.push_str(path.as_str());
            out.push(']');
        }
        let _ = write!(out, "\n[{tag}]: {}", self.body.as_str());
        out
    }
}
