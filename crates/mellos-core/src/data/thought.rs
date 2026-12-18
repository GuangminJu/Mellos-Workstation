use serde::Serialize;
use thiserror::Error;

use crate::data::node::NodeId;
use crate::data::paths::RelFilePath;
use crate::data::text::{NonEmptyText, TextError};
use crate::data::timestamp::TimestampMs;
use crate::data::work_order::WorkOrderId;

pub const MAX_THOUGHT_SUMMARY_CHARS: usize = 140;

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
#[serde(transparent)]
pub struct ThoughtId(NonEmptyText);

impl ThoughtId {
    pub fn parse(raw: &str) -> Result<Self, TextError> {
        Ok(Self(NonEmptyText::parse(raw)?))
    }

    #[must_use]
    pub fn as_str(&self) -> &str {
        self.0.as_str()
    }
}

impl std::fmt::Display for ThoughtId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ThoughtLevel {
    Note,
    Yellow,
    Red,
}

impl ThoughtLevel {
    #[must_use]
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim() {
            "note" => Some(Self::Note),
            "yellow" => Some(Self::Yellow),
            "red" => Some(Self::Red),
            _ => None,
        }
    }

    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Note => "note",
            Self::Yellow => "yellow",
            Self::Red => "red",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ThoughtCategory {
    GeneralityErosion,
    HardcodeOrDemoRisk,
    BoundaryLeak,
    DesignTradeoff,
    AmbiguousRequirement,
    DependencyConflict,
    ProgressNote,
}

impl ThoughtCategory {
    #[must_use]
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim() {
            "generality_erosion" => Some(Self::GeneralityErosion),
            "hardcode_or_demo_risk" => Some(Self::HardcodeOrDemoRisk),
            "boundary_leak" => Some(Self::BoundaryLeak),
            "design_tradeoff" => Some(Self::DesignTradeoff),
            "ambiguous_requirement" => Some(Self::AmbiguousRequirement),
            "dependency_conflict" => Some(Self::DependencyConflict),
            "progress_note" => Some(Self::ProgressNote),
            _ => None,
        }
    }

    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::GeneralityErosion => "generality_erosion",
            Self::HardcodeOrDemoRisk => "hardcode_or_demo_risk",
            Self::BoundaryLeak => "boundary_leak",
            Self::DesignTradeoff => "design_tradeoff",
            Self::AmbiguousRequirement => "ambiguous_requirement",
            Self::DependencyConflict => "dependency_conflict",
            Self::ProgressNote => "progress_note",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ThoughtOption {
    pub id: NonEmptyText,
    pub label: NonEmptyText,
    pub tradeoff: NonEmptyText,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum ThoughtStatus {
    Open,
    Watchlist,
    Resolved {
        resolution: NonEmptyText,
        resolved_at: TimestampMs,
    },
}

impl ThoughtStatus {
    #[must_use]
    pub const fn kind_name(&self) -> &'static str {
        match self {
            Self::Open => "open",
            Self::Watchlist => "watchlist",
            Self::Resolved { .. } => "resolved",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum ThoughtError {
    #[error("thought summary invalid: {0}")]
    InvalidSummary(#[from] TextError),
    #[error("thought must include at least one evidence file path")]
    EmptyEvidence,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Thought {
    id: ThoughtId,
    node_id: NodeId,
    level: ThoughtLevel,
    category: ThoughtCategory,
    summary: NonEmptyText,
    evidence: Vec<RelFilePath>,
    options: Vec<ThoughtOption>,
    related_order_id: Option<WorkOrderId>,
    status: ThoughtStatus,
    created_at: TimestampMs,
}

#[derive(Debug, Clone)]
pub struct ThoughtParams {
    pub id: ThoughtId,
    pub node_id: NodeId,
    pub level: ThoughtLevel,
    pub category: ThoughtCategory,
    pub summary: String,
    pub evidence: Vec<RelFilePath>,
    pub options: Vec<ThoughtOption>,
    pub related_order_id: Option<WorkOrderId>,
    pub status: ThoughtStatus,
    pub created_at: TimestampMs,
}

impl Thought {
    pub fn new(params: ThoughtParams) -> Result<Self, ThoughtError> {
        let summary = NonEmptyText::parse_bounded(&params.summary, MAX_THOUGHT_SUMMARY_CHARS)?;
        if params.evidence.is_empty() {
            return Err(ThoughtError::EmptyEvidence);
        }
        Ok(Self {
            id: params.id,
            node_id: params.node_id,
            level: params.level,
            category: params.category,
            summary,
            evidence: params.evidence,
            options: params.options,
            related_order_id: params.related_order_id,
            status: params.status,
            created_at: params.created_at,
        })
    }

    #[must_use]
    pub fn id(&self) -> &ThoughtId {
        &self.id
    }

    #[must_use]
    pub fn node_id(&self) -> &NodeId {
        &self.node_id
    }

    #[must_use]
    pub const fn level(&self) -> ThoughtLevel {
        self.level
    }

    #[must_use]
    pub const fn category(&self) -> ThoughtCategory {
        self.category
    }

    #[must_use]
    pub fn summary(&self) -> &NonEmptyText {
        &self.summary
    }

    #[must_use]
    pub fn evidence(&self) -> &[RelFilePath] {
        &self.evidence
    }

    #[must_use]
    pub fn options(&self) -> &[ThoughtOption] {
        &self.options
    }

    #[must_use]
    pub fn related_order_id(&self) -> Option<&WorkOrderId> {
        self.related_order_id.as_ref()
    }

    #[must_use]
    pub fn status(&self) -> &ThoughtStatus {
        &self.status
    }

    #[must_use]
    pub const fn created_at(&self) -> TimestampMs {
        self.created_at
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum PulseColor {
    Green,
    Yellow,
    Red,
}

impl PulseColor {
    #[must_use]
    pub const fn escalate(self, other: Self) -> Self {
        match (self, other) {
            (Self::Red, _) | (_, Self::Red) => Self::Red,
            (Self::Yellow, _) | (_, Self::Yellow) => Self::Yellow,
            (Self::Green, Self::Green) => Self::Green,
        }
    }

    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Green => "green",
            Self::Yellow => "yellow",
            Self::Red => "red",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ParticipationMode {
    CoCreate,
    Lead,
    Focus,
}

impl ParticipationMode {
    #[must_use]
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim() {
            "co_create" => Some(Self::CoCreate),
            "lead" => Some(Self::Lead),
            "focus" => Some(Self::Focus),
            _ => None,
        }
    }

    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::CoCreate => "co_create",
            Self::Lead => "lead",
            Self::Focus => "focus",
        }
    }
}

/// Orthogonal execution lifecycle state of a node's Agent process.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
pub enum NodeRuntimeState {
    Dormant,
    Working,
    NeedsApproval,
    PausedForBoss,
    Crashed,
}

impl NodeRuntimeState {
    #[must_use]
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim() {
            "Dormant" | "dormant" => Some(Self::Dormant),
            "Working" | "working" => Some(Self::Working),
            "NeedsApproval" | "needs_approval" => Some(Self::NeedsApproval),
            "PausedForBoss" | "paused_for_boss" => Some(Self::PausedForBoss),
            "Crashed" | "crashed" => Some(Self::Crashed),
            _ => None,
        }
    }

    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Dormant => "Dormant",
            Self::Working => "Working",
            Self::NeedsApproval => "NeedsApproval",
            Self::PausedForBoss => "PausedForBoss",
            Self::Crashed => "Crashed",
        }
    }
}

/// Orthogonal write-gate state of a node (independent of runtime state and pulse color).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum NodeGateState {
    Open,
    SoftPaused {
        thought_id: ThoughtId,
        reason: NonEmptyText,
    },
    EmergencyBrake {
        reason: Option<NonEmptyText>,
    },
}

impl NodeGateState {
    #[must_use]
    pub const fn allows_code_write(&self) -> bool {
        matches!(self, Self::Open)
    }

    #[must_use]
    pub const fn kind_name(&self) -> &'static str {
        match self {
            Self::Open => "open",
            Self::SoftPaused { .. } => "soft_paused",
            Self::EmergencyBrake { .. } => "emergency_brake",
        }
    }
}
