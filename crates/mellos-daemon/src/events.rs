use std::sync::atomic::{AtomicU64, Ordering};

use mellos_core::data::node::{AgentKind, NodeId};
use mellos_core::data::thought::{NodeGateState, NodeRuntimeState, PulseColor};
use mellos_core::data::timestamp::TimestampMs;
use mellos_store::workspaces::WorkspaceId;
use serde::{Deserialize, Serialize};
use tokio::sync::broadcast;

use crate::dto::{
    AttributedDiagnosticDto, DependencyEdgeDto, ThoughtDto, TimelineEntryDto, TreeNodeDto,
    UnmanagedDirDto, WorkOrderDto,
};
use crate::id_gen::now_timestamp_ms;

const EVENT_CHANNEL_CAPACITY: usize = 512;

#[derive(Debug, Clone, Serialize)]
pub struct AncestorPulseUpdate {
    pub node_id: NodeId,
    pub effective_pulse: PulseColor,
    pub bubbled_red_count: usize,
    pub bubbled_yellow_count: usize,
}

/// Exhaustive 12-variant domain event union broadcast over `/ws/events` (`wire-protocol.md §4.1`).
#[derive(Debug, Clone, Serialize)]
#[serde(tag = "type")]
pub enum ServerEvent {
    TreeUpdated {
        root_node_id: NodeId,
        nodes: Vec<TreeNodeDto>,
        unmanaged_dirs: Vec<UnmanagedDirDto>,
        dependency_edges: Vec<DependencyEdgeDto>,
        topology_error: Option<String>,
        disk_config_pending: Option<String>,
    },
    PulseChanged {
        node_id: NodeId,
        own_pulse: PulseColor,
        effective_pulse: PulseColor,
        affected_ancestors: Vec<AncestorPulseUpdate>,
    },
    ThoughtAdded {
        thought: Box<ThoughtDto>,
    },
    ThoughtUpdated {
        thought: Box<ThoughtDto>,
    },
    NodeRuntimeChanged {
        node_id: NodeId,
        branch: String,
        runtime_state: NodeRuntimeState,
        gate_state: NodeGateState,
        agent: Option<AgentKind>,
        active_pty_id: Option<String>,
        awaiting_boss_key: bool,
        queued_terminal_messages: usize,
        session_id: Option<String>,
        failover_recommended: bool,
        error_reason: Option<String>,
    },
    ApprovalRequested {
        kind: &'static str,
        approval_id: String,
        node_id: NodeId,
        summary: String,
        pending_boss_decisions: usize,
    },
    BuildOutput {
        run_id: String,
        status: &'static str,
        chunk: Option<String>,
        diagnostics: Vec<AttributedDiagnosticDto>,
    },
    VoiceAnnounce {
        utterance_id: String,
        node_id: NodeId,
        node_display_name: String,
        priority: &'static str,
        spoken_text: String,
        provider: &'static str,
        state: &'static str,
    },
    EmergencyBrakeChanged {
        active: bool,
        reason: Option<String>,
        scope: &'static str,
    },
    BranchSwitched {
        previous_branch: String,
        current_branch: String,
        suspended_nodes: Vec<NodeId>,
    },
    WorkOrderChanged {
        order: Box<WorkOrderDto>,
    },
    TimelineAppended {
        entry: Box<TimelineEntryDto>,
    },
}

/// Sequenced domain event envelope sent on `/ws/events`.
#[derive(Debug, Clone, Serialize)]
pub struct EventEnvelope {
    pub seq: u64,
    pub timestamp: TimestampMs,
    pub workspace_id: WorkspaceId,
    pub event: ServerEvent,
}

/// Top-level `/ws/events` Server -> Client frame union (domain envelope OR unwrapped `Pong`).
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

/// Client -> Server control frames accepted on `/ws/events`.
#[derive(Debug, Clone, Deserialize)]
#[serde(tag = "type")]
pub enum EventsWsClientFrame {
    Ping { ts: u64 },
}

/// Monotonic broadcast hub delivering real-time domain events to `/ws/events` subscribers.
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

    /// Publishes an event with a strictly monotonic sequence number and returns the envelope.
    pub fn publish(&self, workspace_id: WorkspaceId, event: ServerEvent) -> EventEnvelope {
        let envelope = EventEnvelope {
            seq: self.seq.fetch_add(1, Ordering::Relaxed),
            timestamp: now_timestamp_ms(),
            workspace_id,
            event,
        };
        let _ = self.tx.send(envelope.clone());
        envelope
    }

    #[must_use]
    pub fn subscribe(&self) -> broadcast::Receiver<EventEnvelope> {
        self.tx.subscribe()
    }
}
