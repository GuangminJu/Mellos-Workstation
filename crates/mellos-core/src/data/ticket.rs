use std::collections::BTreeMap;
use std::fmt;

use serde::Serialize;
use thiserror::Error;

use crate::data::node::NodeId;
use crate::data::text::NonEmptyText;
use crate::data::timestamp::TimestampMs;
use crate::data::workspace::WorkspaceId;

pub const MAX_TICKET_TITLE_CHARS: usize = 200;

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum TicketIdError {
    #[error("ticket id cannot be empty")]
    Empty,
    #[error("ticket id cannot contain whitespace or control characters")]
    InvalidCharacters,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
#[serde(transparent)]
pub struct TicketId(String);

impl TicketId {
    pub fn parse(raw: &str) -> Result<Self, TicketIdError> {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return Err(TicketIdError::Empty);
        }
        if trimmed
            .chars()
            .any(|c| c.is_whitespace() || c.is_control() || c == '/')
        {
            return Err(TicketIdError::InvalidCharacters);
        }
        Ok(Self(trimmed.to_owned()))
    }

    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for TicketId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
#[serde(transparent)]
pub struct TicketCommentId(String);

impl TicketCommentId {
    pub fn parse(raw: &str) -> Result<Self, TicketIdError> {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return Err(TicketIdError::Empty);
        }
        if trimmed.chars().any(|c| c.is_whitespace() || c.is_control()) {
            return Err(TicketIdError::InvalidCharacters);
        }
        Ok(Self(trimmed.to_owned()))
    }

    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for TicketCommentId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum TicketStatus {
    Open,
    InProgress,
    InReview,
    Done,
    Cancelled,
}

impl TicketStatus {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Open => "open",
            Self::InProgress => "in_progress",
            Self::InReview => "in_review",
            Self::Done => "done",
            Self::Cancelled => "cancelled",
        }
    }

    #[must_use]
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "open" => Some(Self::Open),
            "in_progress" | "in-progress" => Some(Self::InProgress),
            "in_review" | "in-review" => Some(Self::InReview),
            "done" => Some(Self::Done),
            "cancelled" | "canceled" => Some(Self::Cancelled),
            _ => None,
        }
    }

    #[must_use]
    pub const fn is_terminal(self) -> bool {
        matches!(self, Self::Done | Self::Cancelled)
    }

    #[must_use]
    pub const fn is_active(self) -> bool {
        !self.is_terminal()
    }
}

impl fmt::Display for TicketStatus {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum TicketPriority {
    Low,
    #[default]
    Normal,
    High,
    Urgent,
}

impl TicketPriority {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Low => "low",
            Self::Normal => "normal",
            Self::High => "high",
            Self::Urgent => "urgent",
        }
    }

    #[must_use]
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "low" => Some(Self::Low),
            "normal" | "medium" => Some(Self::Normal),
            "high" => Some(Self::High),
            "urgent" => Some(Self::Urgent),
            _ => None,
        }
    }

    /// Higher number means higher urgency.
    #[must_use]
    pub const fn rank(self) -> u8 {
        match self {
            Self::Low => 0,
            Self::Normal => 1,
            Self::High => 2,
            Self::Urgent => 3,
        }
    }
}

impl fmt::Display for TicketPriority {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum TicketActor {
    Boss,
    Unit { node_id: NodeId },
}

impl TicketActor {
    #[must_use]
    pub fn to_storage(&self) -> String {
        match self {
            Self::Boss => "boss".to_owned(),
            Self::Unit { node_id } => format!("unit:{node_id}"),
        }
    }

    #[must_use]
    pub fn parse_storage(raw: &str) -> Option<Self> {
        let trimmed = raw.trim();
        if trimmed == "boss" {
            return Some(Self::Boss);
        }
        let raw_node = trimmed.strip_prefix("unit:")?;
        let node_id = NodeId::parse(raw_node).ok()?;
        Some(Self::Unit { node_id })
    }

    #[must_use]
    pub fn display_label(&self) -> String {
        match self {
            Self::Boss => "BOSS".to_owned(),
            Self::Unit { node_id } => node_id.as_str().to_owned(),
        }
    }

    #[must_use]
    pub const fn unit_id(&self) -> Option<&NodeId> {
        match self {
            Self::Boss => None,
            Self::Unit { node_id } => Some(node_id),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Ticket {
    pub id: TicketId,
    pub workspace_id: WorkspaceId,
    pub number: u64,
    pub parent_id: Option<TicketId>,
    pub title: NonEmptyText,
    pub description: String,
    pub status: TicketStatus,
    pub priority: TicketPriority,
    pub assignee: NodeId,
    pub created_by: TicketActor,
    pub created_at: TimestampMs,
    pub updated_at: TimestampMs,
    pub closed_at: Option<TimestampMs>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct TicketComment {
    pub id: TicketCommentId,
    pub ticket_id: TicketId,
    pub author: TicketActor,
    pub body: NonEmptyText,
    pub created_at: TimestampMs,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
pub struct TicketChildProgress {
    pub total: usize,
    pub done: usize,
    pub in_review: usize,
    pub in_progress: usize,
    pub open: usize,
    pub cancelled: usize,
}

/// Computes direct child-ticket progress counts for every parent ticket present in `tickets`.
#[must_use]
pub fn compute_child_progress(tickets: &[Ticket]) -> BTreeMap<TicketId, TicketChildProgress> {
    let mut progress: BTreeMap<TicketId, TicketChildProgress> = BTreeMap::new();
    for ticket in tickets {
        let Some(parent_id) = &ticket.parent_id else {
            continue;
        };
        let entry = progress.entry(parent_id.clone()).or_default();
        entry.total += 1;
        match ticket.status {
            TicketStatus::Open => entry.open += 1,
            TicketStatus::InProgress => entry.in_progress += 1,
            TicketStatus::InReview => entry.in_review += 1,
            TicketStatus::Done => entry.done += 1,
            TicketStatus::Cancelled => entry.cancelled += 1,
        }
    }
    progress
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_ticket(
        id: &str,
        number: u64,
        parent_id: Option<&str>,
        status: TicketStatus,
    ) -> Ticket {
        Ticket {
            id: TicketId::parse(id).unwrap(),
            workspace_id: WorkspaceId::parse("ws_test").unwrap(),
            number,
            parent_id: parent_id.map(|raw| TicketId::parse(raw).unwrap()),
            title: NonEmptyText::parse("Task").unwrap(),
            description: String::new(),
            status,
            priority: TicketPriority::Normal,
            assignee: NodeId::parse("root").unwrap(),
            created_by: TicketActor::Boss,
            created_at: TimestampMs::from_epoch_ms(1_700_000_000_000),
            updated_at: TimestampMs::from_epoch_ms(1_700_000_000_000),
            closed_at: None,
        }
    }

    #[test]
    fn parses_status_priority_and_actor_round_trips() {
        assert_eq!(
            TicketStatus::parse("in-progress"),
            Some(TicketStatus::InProgress)
        );
        assert_eq!(
            TicketStatus::parse("in_review"),
            Some(TicketStatus::InReview)
        );
        assert_eq!(
            TicketStatus::parse("canceled"),
            Some(TicketStatus::Cancelled)
        );
        assert!(TicketStatus::Done.is_terminal());
        assert!(TicketStatus::InReview.is_active());

        assert_eq!(
            TicketPriority::parse("urgent"),
            Some(TicketPriority::Urgent)
        );
        assert_eq!(
            TicketPriority::parse("medium"),
            Some(TicketPriority::Normal)
        );
        assert!(TicketPriority::Urgent.rank() > TicketPriority::High.rank());

        let boss = TicketActor::Boss;
        assert_eq!(TicketActor::parse_storage(&boss.to_storage()), Some(boss));
        let unit = TicketActor::Unit {
            node_id: NodeId::parse("source/combat").unwrap(),
        };
        assert_eq!(TicketActor::parse_storage(&unit.to_storage()), Some(unit));
    }

    #[test]
    fn computes_child_progress_rollup_per_parent() {
        let tickets = vec![
            sample_ticket("tkt_1", 1, None, TicketStatus::InProgress),
            sample_ticket("tkt_2", 2, Some("tkt_1"), TicketStatus::Done),
            sample_ticket("tkt_3", 3, Some("tkt_1"), TicketStatus::InReview),
            sample_ticket("tkt_4", 4, Some("tkt_1"), TicketStatus::Open),
            sample_ticket("tkt_5", 5, Some("tkt_1"), TicketStatus::Cancelled),
        ];
        let map = compute_child_progress(&tickets);
        assert_eq!(
            map.get(&TicketId::parse("tkt_1").unwrap()),
            Some(&TicketChildProgress {
                total: 4,
                done: 1,
                in_review: 1,
                in_progress: 0,
                open: 1,
                cancelled: 1,
            })
        );
    }
}
