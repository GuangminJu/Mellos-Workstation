use std::fmt::Write;

use crate::data::message::{Message, MessageDirection};
use crate::data::node::NodeId;
use crate::data::paths::RelDirPath;
use crate::data::text::NonEmptyText;
use crate::data::timestamp::TimestampMs;

/// Who a terminal message is from, as the recipient sees it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Sender {
    Boss { clicked_path: Option<RelDirPath> },
    Superior(NodeId),
    Subordinate(NodeId),
    Peer(NodeId),
    Auditor(NodeId),
    Mellos,
}

impl Sender {
    /// The unit that sends; `None` for the BOSS and for Mellos.
    #[must_use]
    pub const fn unit(&self) -> Option<&NodeId> {
        match self {
            Self::Superior(unit)
            | Self::Subordinate(unit)
            | Self::Peer(unit)
            | Self::Auditor(unit) => Some(unit),
            Self::Boss { .. } | Self::Mellos => None,
        }
    }

    fn label(&self) -> String {
        match self {
            Self::Boss {
                clicked_path: Some(path),
            } => format!("BOSS | PATH: {path}"),
            Self::Boss { clicked_path: None } => "BOSS".to_owned(),
            Self::Superior(node_id) => format!("SUPERIOR:{node_id}"),
            Self::Subordinate(node_id) => format!("SUBORDINATE:{node_id}"),
            Self::Peer(node_id) => format!("PEER:{node_id}"),
            Self::Auditor(node_id) => format!("AUDITOR:{node_id}"),
            Self::Mellos => "MELLOS".to_owned(),
        }
    }

    fn reply_instruction(&self) -> String {
        match self {
            Self::Boss { .. } => "answer the BOSS in this terminal".to_owned(),
            Self::Superior(_) => {
                "with tell_superior, only when you have something it needs; no acknowledgement"
                    .to_owned()
            }
            Self::Subordinate(node_id) => format!(
                "with tell_subordinate to {node_id}, only when you have something it needs; \
                 no acknowledgement"
            ),
            Self::Peer(node_id) => format!(
                "with tell_peer to {node_id}, only when you have something it needs; \
                 no acknowledgement"
            ),
            Self::Auditor(_) => {
                "none — the auditor does not accept replies from units; fix the issue directly \
                 or raise it with your superior/BOSS"
                    .to_owned()
            }
            Self::Mellos => "none needed".to_owned(),
        }
    }
}

/// One message typed into a unit's terminal.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Envelope {
    pub sender: Sender,
    pub body: NonEmptyText,
    pub image_attachments: Vec<NonEmptyText>,
    pub created_at: TimestampMs,
}

impl Envelope {
    #[must_use]
    pub fn from_message(message: &Message) -> Self {
        let sender = match message.direction() {
            MessageDirection::Down => Sender::Superior(message.from_node().clone()),
            MessageDirection::Up => Sender::Subordinate(message.from_node().clone()),
            MessageDirection::Across => Sender::Peer(message.from_node().clone()),
            MessageDirection::Audit => Sender::Auditor(message.from_node().clone()),
        };
        Self {
            sender,
            body: message.body().clone(),
            image_attachments: Vec::new(),
            created_at: message.created_at(),
        }
    }

    /// Only Mellos writes the bracketed header and reply lines; every body line is quoted with
    /// `> `, so a sender cannot forge a header.
    #[must_use]
    pub fn format_rendered(&self) -> String {
        let mut out = format!(
            "[MELLOS MESSAGE | FROM: {} | AT: {}]",
            self.sender.label(),
            self.created_at.to_rfc3339()
        );
        for line in self.body.as_str().lines() {
            let _ = write!(out, "\n> {line}");
        }
        for path in &self.image_attachments {
            let _ = write!(out, "\n[IMAGE: {}]", path.as_str());
        }
        let _ = write!(out, "\n[REPLY: {}]", self.sender.reply_instruction());
        out
    }
}
