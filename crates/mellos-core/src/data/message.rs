use serde::Serialize;
use thiserror::Error;

use crate::data::node::NodeId;
use crate::data::text::{NonEmptyText, TextError};
use crate::data::timestamp::TimestampMs;
use crate::data::tree::TreeTopology;

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
#[serde(transparent)]
pub struct MessageId(String);

impl MessageId {
    pub fn parse(raw: &str) -> Result<Self, TextError> {
        NonEmptyText::parse(raw).map(|text| Self(text.as_str().to_owned()))
    }

    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// `Up` goes to the sender's superior, `Down` to one of its direct subordinates, `Across` to a
/// unit under the same superior, and `Audit` is a one-way corrective notice from the auditor unit
/// to any non-auditor unit.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum MessageDirection {
    Up,
    Down,
    Across,
    Audit,
}

impl MessageDirection {
    #[must_use]
    pub fn parse(raw: &str) -> Option<Self> {
        match raw {
            "up" => Some(Self::Up),
            "down" => Some(Self::Down),
            "across" => Some(Self::Across),
            "audit" => Some(Self::Audit),
            _ => None,
        }
    }

    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Up => "up",
            Self::Down => "down",
            Self::Across => "across",
            Self::Audit => "audit",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum MessageError {
    #[error("unit '{node_id}' is not in the tree")]
    UnknownSender { node_id: NodeId },
    #[error("recipient unit '{node_id}' is not in the tree")]
    UnknownRecipient { node_id: NodeId },
    #[error(
        "'{node_id}' is the root unit and has no superior unit; ask the BOSS in your terminal instead"
    )]
    RootHasNoSuperior { node_id: NodeId },
    #[error("'{to}' is not a direct subordinate of '{from}'; its direct subordinates are: {}", list_or_none(.subordinates))]
    NotADirectSubordinate {
        from: NodeId,
        to: NodeId,
        subordinates: Vec<NodeId>,
    },
    #[error("'{to}' is not a peer of '{from}'; the units under the same superior are: {}", list_or_none(.peers))]
    NotAPeer {
        from: NodeId,
        to: NodeId,
        peers: Vec<NodeId>,
    },
    #[error(
        "only the auditor unit may send unrestricted audit messages; '{node_id}' is not an auditor"
    )]
    NotAnAuditor { node_id: NodeId },
    #[error(
        "auditor unit '{node_id}' is outside the directory hierarchy; use `tell-unit --to <unit>` to message any unit or answer the BOSS in this terminal"
    )]
    AuditorCannotUseHierarchyMessaging { node_id: NodeId },
    #[error("auditor unit '{to}' does not accept messages from other AI units")]
    AuditorCannotReceiveUnitMessages { to: NodeId },
    #[error("unit '{node_id}' cannot send a message to itself")]
    CannotMessageSelf { node_id: NodeId },
}

fn list_or_none(ids: &[NodeId]) -> String {
    if ids.is_empty() {
        return "(none)".to_owned();
    }
    ids.iter()
        .map(NodeId::as_str)
        .collect::<Vec<_>>()
        .join(", ")
}

/// What one unit wants to say; `Message::to_superior`, `Message::to_subordinate` and
/// `Message::to_peer` turn it into a message once the tree agrees.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MessageContent {
    pub id: MessageId,
    pub body: NonEmptyText,
    pub created_at: TimestampMs,
}

/// A message between a unit and its direct superior, one of its direct subordinates, or a peer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Message {
    id: MessageId,
    from_node: NodeId,
    to_node: NodeId,
    direction: MessageDirection,
    body: NonEmptyText,
    created_at: TimestampMs,
}

impl Message {
    pub fn to_superior(
        tree: &TreeTopology,
        from: &NodeId,
        content: MessageContent,
    ) -> Result<Self, MessageError> {
        if tree.get(from).is_none() {
            return Err(MessageError::UnknownSender {
                node_id: from.clone(),
            });
        }
        if tree.is_auditor(from) {
            return Err(MessageError::AuditorCannotUseHierarchyMessaging {
                node_id: from.clone(),
            });
        }
        let superior = tree
            .parent_of(from)
            .ok_or_else(|| MessageError::RootHasNoSuperior {
                node_id: from.clone(),
            })?;
        if tree.is_auditor(superior) {
            return Err(MessageError::AuditorCannotReceiveUnitMessages {
                to: superior.clone(),
            });
        }
        Ok(Self::assemble(
            from.clone(),
            superior.clone(),
            MessageDirection::Up,
            content,
        ))
    }

    pub fn to_subordinate(
        tree: &TreeTopology,
        from: &NodeId,
        to: &NodeId,
        content: MessageContent,
    ) -> Result<Self, MessageError> {
        if tree.get(from).is_none() {
            return Err(MessageError::UnknownSender {
                node_id: from.clone(),
            });
        }
        if tree.is_auditor(from) {
            return Err(MessageError::AuditorCannotUseHierarchyMessaging {
                node_id: from.clone(),
            });
        }
        if tree.is_auditor(to) {
            return Err(MessageError::AuditorCannotReceiveUnitMessages { to: to.clone() });
        }
        let subordinates = tree.children_of(from);
        if !subordinates.contains(to) {
            return Err(MessageError::NotADirectSubordinate {
                from: from.clone(),
                to: to.clone(),
                subordinates: subordinates.to_vec(),
            });
        }
        Ok(Self::assemble(
            from.clone(),
            to.clone(),
            MessageDirection::Down,
            content,
        ))
    }

    pub fn to_peer(
        tree: &TreeTopology,
        from: &NodeId,
        to: &NodeId,
        content: MessageContent,
    ) -> Result<Self, MessageError> {
        if tree.get(from).is_none() {
            return Err(MessageError::UnknownSender {
                node_id: from.clone(),
            });
        }
        if tree.is_auditor(from) {
            return Err(MessageError::AuditorCannotUseHierarchyMessaging {
                node_id: from.clone(),
            });
        }
        if tree.is_auditor(to) {
            return Err(MessageError::AuditorCannotReceiveUnitMessages { to: to.clone() });
        }
        let peers = tree.peers_of(from);
        if !peers.contains(to) {
            return Err(MessageError::NotAPeer {
                from: from.clone(),
                to: to.clone(),
                peers,
            });
        }
        Ok(Self::assemble(
            from.clone(),
            to.clone(),
            MessageDirection::Across,
            content,
        ))
    }

    /// One-way corrective message from the auditor unit to any non-auditor unit in the workspace.
    pub fn from_auditor(
        tree: &TreeTopology,
        from: &NodeId,
        to: &NodeId,
        content: MessageContent,
    ) -> Result<Self, MessageError> {
        if tree.get(from).is_none() {
            return Err(MessageError::UnknownSender {
                node_id: from.clone(),
            });
        }
        if !tree.is_auditor(from) {
            return Err(MessageError::NotAnAuditor {
                node_id: from.clone(),
            });
        }
        if from == to {
            return Err(MessageError::CannotMessageSelf {
                node_id: from.clone(),
            });
        }
        if tree.get(to).is_none() {
            return Err(MessageError::UnknownRecipient {
                node_id: to.clone(),
            });
        }
        if tree.is_auditor(to) {
            return Err(MessageError::AuditorCannotReceiveUnitMessages { to: to.clone() });
        }
        Ok(Self::assemble(
            from.clone(),
            to.clone(),
            MessageDirection::Audit,
            content,
        ))
    }

    /// For a message read back from the store, which was checked against the tree when it was sent.
    #[must_use]
    pub fn from_stored(
        from_node: NodeId,
        to_node: NodeId,
        direction: MessageDirection,
        content: MessageContent,
    ) -> Self {
        Self::assemble(from_node, to_node, direction, content)
    }

    fn assemble(
        from_node: NodeId,
        to_node: NodeId,
        direction: MessageDirection,
        content: MessageContent,
    ) -> Self {
        Self {
            id: content.id,
            from_node,
            to_node,
            direction,
            body: content.body,
            created_at: content.created_at,
        }
    }

    #[must_use]
    pub const fn id(&self) -> &MessageId {
        &self.id
    }

    #[must_use]
    pub const fn from_node(&self) -> &NodeId {
        &self.from_node
    }

    #[must_use]
    pub const fn to_node(&self) -> &NodeId {
        &self.to_node
    }

    #[must_use]
    pub const fn direction(&self) -> MessageDirection {
        self.direction
    }

    #[must_use]
    pub const fn body(&self) -> &NonEmptyText {
        &self.body
    }

    #[must_use]
    pub const fn created_at(&self) -> TimestampMs {
        self.created_at
    }
}
