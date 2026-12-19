use std::num::NonZeroU8;

use serde::Serialize;
use thiserror::Error;

use crate::data::identity::SenderIdentity;
use crate::data::node::NodeId;
use crate::data::text::NonEmptyText;
use crate::data::timestamp::TimestampMs;
use crate::data::work_order::{OrderState, RejectionPayload, WorkOrder};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WorkOrderEvent {
    Accept {
        by: NodeId,
        at: TimestampMs,
    },
    Counter {
        by: NodeId,
        proposal: NonEmptyText,
        at: TimestampMs,
    },
    Reject {
        by: NodeId,
        payload: RejectionPayload,
        at: TimestampMs,
    },
    SupersededByBoss {
        sender: SenderIdentity,
        ruling_summary: NonEmptyText,
        at: TimestampMs,
    },
    Complete {
        by: NodeId,
        summary: NonEmptyText,
        verification_notes: NonEmptyText,
        at: TimestampMs,
    },
    Withdraw {
        by: NodeId,
        reason: NonEmptyText,
        at: TimestampMs,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum WorkOrderTransitionError {
    #[error("work order is already in terminal state '{current_state}'")]
    AlreadyTerminal { current_state: &'static str },
    #[error(
        "actor '{actual}' is not authorized to perform this transition (expected '{expected}')"
    )]
    UnauthorizedActor { expected: NodeId, actual: NodeId },
    #[error("actor '{actual}' is neither sender nor recipient of this work order")]
    NotOrderParticipant { actual: NodeId },
    #[error("superseding a work order requires BOSS authority")]
    BossAuthorityRequired,
    #[error("work order cannot be completed from state '{current_state}' (must be 'accepted')")]
    CannotCompleteBeforeAccept { current_state: &'static str },
    #[error("work order cannot be accepted from state '{current_state}'")]
    CannotAcceptInState { current_state: &'static str },
    #[error("work order cannot be countered from state '{current_state}'")]
    CannotCounterInState { current_state: &'static str },
    #[error("work order cannot be rejected from state '{current_state}'")]
    CannotRejectInState { current_state: &'static str },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct WorkOrderTransitionOutcome {
    pub updated: WorkOrder,
    pub auto_escalated: bool,
}

fn apply_counter(
    order: &WorkOrder,
    by: NodeId,
    proposal: NonEmptyText,
    at: TimestampMs,
    max_order_rounds: NonZeroU8,
) -> Result<WorkOrderTransitionOutcome, WorkOrderTransitionError> {
    if &by != order.to_node() && &by != order.from_node() {
        return Err(WorkOrderTransitionError::NotOrderParticipant { actual: by });
    }
    match order.state() {
        OrderState::Open | OrderState::Countered { .. } => {
            let next_round = order.round_count().saturating_add(1);
            if next_round > max_order_rounds.get() {
                let reason = NonEmptyText::parse(&format!(
                    "Work order exceeded max negotiation rounds ({}) — auto-escalated to BOSS: {}",
                    max_order_rounds.get(),
                    proposal.as_str()
                ))
                .expect("formatted escalation reason is always non-empty");
                let updated = order.with_transition(
                    OrderState::EscalatedToBoss {
                        reason,
                        escalated_at: at,
                    },
                    next_round,
                    at,
                );
                Ok(WorkOrderTransitionOutcome {
                    updated,
                    auto_escalated: true,
                })
            } else {
                let updated = order.with_transition(
                    OrderState::Countered {
                        round: next_round,
                        last_proposal: proposal,
                        last_by: by,
                    },
                    next_round,
                    at,
                );
                Ok(WorkOrderTransitionOutcome {
                    updated,
                    auto_escalated: false,
                })
            }
        }
        other => Err(WorkOrderTransitionError::CannotCounterInState {
            current_state: other.kind_name(),
        }),
    }
}

fn require_actor(expected: &NodeId, actual: &NodeId) -> Result<(), WorkOrderTransitionError> {
    if actual != expected {
        return Err(WorkOrderTransitionError::UnauthorizedActor {
            expected: expected.clone(),
            actual: actual.clone(),
        });
    }
    Ok(())
}

fn apply_accept(
    order: &WorkOrder,
    by: &NodeId,
    at: TimestampMs,
) -> Result<WorkOrderTransitionOutcome, WorkOrderTransitionError> {
    require_actor(order.to_node(), by)?;
    match order.state() {
        OrderState::Open | OrderState::Countered { .. } => Ok(WorkOrderTransitionOutcome {
            updated: order.with_transition(
                OrderState::Accepted { accepted_at: at },
                order.round_count(),
                at,
            ),
            auto_escalated: false,
        }),
        other => Err(WorkOrderTransitionError::CannotAcceptInState {
            current_state: other.kind_name(),
        }),
    }
}

fn apply_reject(
    order: &WorkOrder,
    by: &NodeId,
    payload: RejectionPayload,
    at: TimestampMs,
) -> Result<WorkOrderTransitionOutcome, WorkOrderTransitionError> {
    require_actor(order.to_node(), by)?;
    match order.state() {
        OrderState::Open | OrderState::Countered { .. } => Ok(WorkOrderTransitionOutcome {
            updated: order.with_transition(
                OrderState::Rejected {
                    payload,
                    rejected_at: at,
                },
                order.round_count(),
                at,
            ),
            auto_escalated: false,
        }),
        other => Err(WorkOrderTransitionError::CannotRejectInState {
            current_state: other.kind_name(),
        }),
    }
}

/// Pure state machine governing every legal work order transition.
pub fn transition_work_order(
    order: &WorkOrder,
    event: WorkOrderEvent,
    max_order_rounds: NonZeroU8,
) -> Result<WorkOrderTransitionOutcome, WorkOrderTransitionError> {
    if order.state().is_terminal() {
        return Err(WorkOrderTransitionError::AlreadyTerminal {
            current_state: order.state().kind_name(),
        });
    }

    match event {
        WorkOrderEvent::Accept { by, at } => apply_accept(order, &by, at),
        WorkOrderEvent::Counter { by, proposal, at } => {
            apply_counter(order, by, proposal, at, max_order_rounds)
        }
        WorkOrderEvent::Reject { by, payload, at } => apply_reject(order, &by, payload, at),
        WorkOrderEvent::SupersededByBoss {
            sender,
            ruling_summary,
            at,
        } => {
            if !sender.is_boss() {
                return Err(WorkOrderTransitionError::BossAuthorityRequired);
            }
            Ok(WorkOrderTransitionOutcome {
                updated: order.with_transition(
                    OrderState::SupersededByBoss {
                        ruling_summary,
                        ruled_at: at,
                    },
                    order.round_count(),
                    at,
                ),
                auto_escalated: false,
            })
        }
        WorkOrderEvent::Complete {
            by,
            summary,
            verification_notes,
            at,
        } => {
            require_actor(order.to_node(), &by)?;
            if !matches!(order.state(), OrderState::Accepted { .. }) {
                return Err(WorkOrderTransitionError::CannotCompleteBeforeAccept {
                    current_state: order.state().kind_name(),
                });
            }
            Ok(WorkOrderTransitionOutcome {
                updated: order.with_transition(
                    OrderState::Completed {
                        summary,
                        verification_notes,
                        completed_at: at,
                    },
                    order.round_count(),
                    at,
                ),
                auto_escalated: false,
            })
        }
        WorkOrderEvent::Withdraw { by, reason, at } => {
            require_actor(order.from_node(), &by)?;
            Ok(WorkOrderTransitionOutcome {
                updated: order.with_transition(
                    OrderState::Withdrawn {
                        reason,
                        withdrawn_at: at,
                    },
                    order.round_count(),
                    at,
                ),
                auto_escalated: false,
            })
        }
    }
}
