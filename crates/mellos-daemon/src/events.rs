use std::sync::atomic::{AtomicU64, Ordering};

use mellos_core::data::message::Message;
use mellos_core::data::node::NodeId;
use mellos_core::data::text::NonEmptyText;
use mellos_core::data::ticket::{TicketComment, TicketId};
use mellos_core::data::timestamp::TimestampMs;
use mellos_core::data::workspace::WorkspaceId;
use serde::{Deserialize, Serialize};
use tokio::sync::broadcast;

use crate::dto::{NodeDto, NodeRuntimeDto, UnmanagedDirDto};
use crate::id_gen::now_timestamp_ms;
use crate::tickets::TicketDto;
use crate::unit_replies::ReplyDto;

const EVENT_CHANNEL_CAPACITY: usize = 512;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum TranslationScope {
    Reply,
    Document,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum TranslationUpdateStatus {
    Ready,
    Failed,
}

#[derive(Debug, Clone, Serialize)]
#[serde(tag = "type")]
pub enum ServerEvent {
    TreeUpdated {
        nodes: Vec<NodeDto>,
        unmanaged_dirs: Vec<UnmanagedDirDto>,
        topology_error: Option<String>,
    },
    NodeRuntimeChanged {
        node_id: NodeId,
        #[serde(flatten)]
        runtime: NodeRuntimeDto,
    },
    MessageSent {
        message: Message,
    },
    EmergencyBrakeChanged {
        active: bool,
        reason: Option<NonEmptyText>,
    },
    NodeReplyUpdated {
        node_id: NodeId,
        reply: ReplyDto,
    },
    TranslationUpdated {
        scope: TranslationScope,
        node_id: Option<NodeId>,
        target_id: String,
        source_hash: String,
        status: TranslationUpdateStatus,
        translated_text: Option<String>,
        blocks_ready: Option<usize>,
        blocks_total: Option<usize>,
        error: Option<String>,
    },
    TicketUpdated {
        ticket: TicketDto,
    },
    TicketCommentAdded {
        ticket_id: TicketId,
        comment: TicketComment,
    },
}

#[derive(Debug, Clone, Serialize)]
pub struct EventEnvelope {
    pub seq: u64,
    pub timestamp: TimestampMs,
    pub workspace_id: WorkspaceId,
    pub event: ServerEvent,
}

#[derive(Debug, Clone, Serialize)]
#[serde(untagged)]
pub enum EventsWsServerFrame {
    Envelope(Box<EventEnvelope>),
    Pong {
        #[serde(rename = "type")]
        frame_type: &'static str,
        ts: u64,
    },
}

impl EventsWsServerFrame {
    #[must_use]
    pub const fn pong(ts: u64) -> Self {
        Self::Pong {
            frame_type: "Pong",
            ts,
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(tag = "type")]
pub enum EventsWsClientFrame {
    Ping { ts: u64 },
}

#[derive(Debug)]
pub struct EventHub {
    seq: AtomicU64,
    tx: broadcast::Sender<EventEnvelope>,
}

impl Default for EventHub {
    fn default() -> Self {
        Self::new()
    }
}

impl EventHub {
    #[must_use]
    pub fn new() -> Self {
        let (tx, _) = broadcast::channel(EVENT_CHANNEL_CAPACITY);
        Self {
            seq: AtomicU64::new(1),
            tx,
        }
    }

    pub fn make_envelope(&self, workspace_id: WorkspaceId, event: ServerEvent) -> EventEnvelope {
        EventEnvelope {
            seq: self.seq.fetch_add(1, Ordering::Relaxed),
            timestamp: now_timestamp_ms(),
            workspace_id,
            event,
        }
    }

    pub fn publish(&self, workspace_id: WorkspaceId, event: ServerEvent) -> EventEnvelope {
        let envelope = self.make_envelope(workspace_id, event);
        let _ = self.tx.send(envelope.clone());
        envelope
    }

    #[must_use]
    pub fn subscribe(&self) -> broadcast::Receiver<EventEnvelope> {
        self.tx.subscribe()
    }
}
