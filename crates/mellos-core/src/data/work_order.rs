use serde::Serialize;
use thiserror::Error;

use crate::data::node::NodeId;
use crate::data::text::{NonEmptyText, TextError};
use crate::data::timestamp::TimestampMs;

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
#[serde(transparent)]
pub struct WorkOrderId(NonEmptyText);

impl WorkOrderId {
    pub fn parse(raw: &str) -> Result<Self, TextError> {
        Ok(Self(NonEmptyText::parse(raw)?))
    }

    #[must_use]
    pub fn as_str(&self) -> &str {
        self.0.as_str()
    }
}

impl std::fmt::Display for WorkOrderId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Lightweight grouping identifier for linked work orders across coordinated contract changes.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
#[serde(transparent)]
pub struct OrderGroupId(NonEmptyText);

impl OrderGroupId {
    pub fn parse(raw: &str) -> Result<Self, TextError> {
        Ok(Self(NonEmptyText::parse(raw)?))
    }

    #[must_use]
    pub fn as_str(&self) -> &str {
        self.0.as_str()
    }
}

impl std::fmt::Display for OrderGroupId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum OrderKind {
    Delegation,
    PeerRequest,
}

impl OrderKind {
    #[must_use]
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim() {
            "delegation" => Some(Self::Delegation),
            "peer_request" => Some(Self::PeerRequest),
            _ => None,
        }
    }

    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Delegation => "delegation",
            Self::PeerRequest => "peer_request",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum RejectionPayloadError {
    #[error("rejection must specify a non-empty violated_rule")]
    EmptyViolatedRule,
    #[error("rejection must propose a non-empty alternative")]
    EmptyAlternative,
    #[error("rejection must explain a non-empty tradeoff")]
    EmptyTradeoff,
}

/// Structured rejection payload, valid by construction: all three fields are non-empty.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RejectionPayload {
    violated_rule: NonEmptyText,
    alternative: NonEmptyText,
    tradeoff: NonEmptyText,
}

impl RejectionPayload {
    #[must_use]
    pub const fn new(
        violated_rule: NonEmptyText,
        alternative: NonEmptyText,
        tradeoff: NonEmptyText,
    ) -> Self {
        Self {
            violated_rule,
            alternative,
            tradeoff,
        }
    }

    pub fn parse(
        violated_rule: &str,
        alternative: &str,
        tradeoff: &str,
    ) -> Result<Self, RejectionPayloadError> {
        let violated_rule = NonEmptyText::parse(violated_rule)
            .map_err(|_| RejectionPayloadError::EmptyViolatedRule)?;
        let alternative = NonEmptyText::parse(alternative)
            .map_err(|_| RejectionPayloadError::EmptyAlternative)?;
        let tradeoff =
            NonEmptyText::parse(tradeoff).map_err(|_| RejectionPayloadError::EmptyTradeoff)?;
        Ok(Self::new(violated_rule, alternative, tradeoff))
    }

    #[must_use]
    pub fn violated_rule(&self) -> &NonEmptyText {
        &self.violated_rule
    }

    #[must_use]
    pub fn alternative(&self) -> &NonEmptyText {
        &self.alternative
    }

    #[must_use]
    pub fn tradeoff(&self) -> &NonEmptyText {
        &self.tradeoff
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum OrderState {
    Open,
    Accepted {
        accepted_at: TimestampMs,
    },
    Countered {
        round: u8,
        last_proposal: NonEmptyText,
        last_by: NodeId,
    },
    #[serde(rename = "escalated")]
    EscalatedToBoss {
        reason: NonEmptyText,
        escalated_at: TimestampMs,
    },
    Rejected {
        payload: RejectionPayload,
        rejected_at: TimestampMs,
    },
    SupersededByBoss {
        ruling_summary: NonEmptyText,
        ruled_at: TimestampMs,
    },
    Completed {
        summary: NonEmptyText,
        verification_notes: NonEmptyText,
        completed_at: TimestampMs,
    },
    Withdrawn {
        reason: NonEmptyText,
        withdrawn_at: TimestampMs,
    },
}

impl OrderState {
    #[must_use]
    pub const fn kind_name(&self) -> &'static str {
        match self {
            Self::Open => "open",
            Self::Accepted { .. } => "accepted",
            Self::Countered { .. } => "countered",
            Self::EscalatedToBoss { .. } => "escalated",
            Self::Rejected { .. } => "rejected",
            Self::SupersededByBoss { .. } => "superseded_by_boss",
            Self::Completed { .. } => "completed",
            Self::Withdrawn { .. } => "withdrawn",
        }
    }

    #[must_use]
    pub const fn is_terminal(&self) -> bool {
        matches!(
            self,
            Self::SupersededByBoss { .. } | Self::Completed { .. } | Self::Withdrawn { .. }
        )
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum WorkOrderError {
    #[error("work order '{order_id}' cannot be addressed to its own sender '{node_id}'")]
    SelfAddressed {
        order_id: WorkOrderId,
        node_id: NodeId,
    },
    #[error("work order '{order_id}' must declare at least one acceptance criterion")]
    EmptyAcceptanceCriteria { order_id: WorkOrderId },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct WorkOrder {
    id: WorkOrderId,
    group_id: Option<OrderGroupId>,
    kind: OrderKind,
    from_node: NodeId,
    to_node: NodeId,
    title: NonEmptyText,
    intent: NonEmptyText,
    acceptance_criteria: Vec<NonEmptyText>,
    state: OrderState,
    round_count: u8,
    created_at: TimestampMs,
    updated_at: TimestampMs,
}

#[derive(Debug, Clone)]
pub struct NewWorkOrderParams {
    pub id: WorkOrderId,
    pub group_id: Option<OrderGroupId>,
    pub kind: OrderKind,
    pub from_node: NodeId,
    pub to_node: NodeId,
    pub title: NonEmptyText,
    pub intent: NonEmptyText,
    pub acceptance_criteria: Vec<NonEmptyText>,
    pub created_at: TimestampMs,
}

#[derive(Debug, Clone)]
pub struct RestoredWorkOrderParams {
    pub id: WorkOrderId,
    pub group_id: Option<OrderGroupId>,
    pub kind: OrderKind,
    pub from_node: NodeId,
    pub to_node: NodeId,
    pub title: NonEmptyText,
    pub intent: NonEmptyText,
    pub acceptance_criteria: Vec<NonEmptyText>,
    pub state: OrderState,
    pub round_count: u8,
    pub created_at: TimestampMs,
    pub updated_at: TimestampMs,
}

impl WorkOrder {
    pub fn open(params: NewWorkOrderParams) -> Result<Self, WorkOrderError> {
        if params.from_node == params.to_node {
            return Err(WorkOrderError::SelfAddressed {
                order_id: params.id,
                node_id: params.from_node,
            });
        }
        if params.acceptance_criteria.is_empty() {
            return Err(WorkOrderError::EmptyAcceptanceCriteria {
                order_id: params.id,
            });
        }
        Ok(Self {
            id: params.id,
            group_id: params.group_id,
            kind: params.kind,
            from_node: params.from_node,
            to_node: params.to_node,
            title: params.title,
            intent: params.intent,
            acceptance_criteria: params.acceptance_criteria,
            state: OrderState::Open,
            round_count: 0,
            created_at: params.created_at,
            updated_at: params.created_at,
        })
    }

    /// Reconstructs a validated `WorkOrder` from verified persistent storage.
    pub fn from_storage(params: RestoredWorkOrderParams) -> Result<Self, WorkOrderError> {
        if params.from_node == params.to_node {
            return Err(WorkOrderError::SelfAddressed {
                order_id: params.id,
                node_id: params.from_node,
            });
        }
        if params.acceptance_criteria.is_empty() {
            return Err(WorkOrderError::EmptyAcceptanceCriteria {
                order_id: params.id,
            });
        }
        Ok(Self {
            id: params.id,
            group_id: params.group_id,
            kind: params.kind,
            from_node: params.from_node,
            to_node: params.to_node,
            title: params.title,
            intent: params.intent,
            acceptance_criteria: params.acceptance_criteria,
            state: params.state,
            round_count: params.round_count,
            created_at: params.created_at,
            updated_at: params.updated_at,
        })
    }

    pub(crate) fn with_transition(
        &self,
        next_state: OrderState,
        next_round_count: u8,
        updated_at: TimestampMs,
    ) -> Self {
        Self {
            id: self.id.clone(),
            group_id: self.group_id.clone(),
            kind: self.kind,
            from_node: self.from_node.clone(),
            to_node: self.to_node.clone(),
            title: self.title.clone(),
            intent: self.intent.clone(),
            acceptance_criteria: self.acceptance_criteria.clone(),
            state: next_state,
            round_count: next_round_count,
            created_at: self.created_at,
            updated_at,
        }
    }

    #[must_use]
    pub fn id(&self) -> &WorkOrderId {
        &self.id
    }

    #[must_use]
    pub fn group_id(&self) -> Option<&OrderGroupId> {
        self.group_id.as_ref()
    }

    #[must_use]
    pub const fn kind(&self) -> OrderKind {
        self.kind
    }

    #[must_use]
    pub fn from_node(&self) -> &NodeId {
        &self.from_node
    }

    #[must_use]
    pub fn to_node(&self) -> &NodeId {
        &self.to_node
    }

    #[must_use]
    pub fn title(&self) -> &NonEmptyText {
        &self.title
    }

    #[must_use]
    pub fn intent(&self) -> &NonEmptyText {
        &self.intent
    }

    #[must_use]
    pub fn acceptance_criteria(&self) -> &[NonEmptyText] {
        &self.acceptance_criteria
    }

    #[must_use]
    pub fn state(&self) -> &OrderState {
        &self.state
    }

    #[must_use]
    pub const fn round_count(&self) -> u8 {
        self.round_count
    }

    #[must_use]
    pub const fn created_at(&self) -> TimestampMs {
        self.created_at
    }

    #[must_use]
    pub const fn updated_at(&self) -> TimestampMs {
        self.updated_at
    }
}
