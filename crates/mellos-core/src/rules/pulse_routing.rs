use std::collections::BTreeMap;

use serde::Serialize;

use crate::data::node::NodeId;
use crate::data::text::NonEmptyText;
use crate::data::thought::{
    ParticipationMode, PulseColor, Thought, ThoughtId, ThoughtLevel, ThoughtStatus,
};
use crate::data::tree::TreeTopology;
use crate::data::work_order::{OrderKind, WorkOrder};

/// Computed pulse summary for a single managed node, including upward-bubbled descendant alerts.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct NodePulse {
    pub own_color: PulseColor,
    pub effective_color: PulseColor,
    pub own_open_red: usize,
    pub own_open_yellow: usize,
    pub subtree_open_red: usize,
    pub subtree_open_yellow: usize,
}

impl NodePulse {
    const fn green() -> Self {
        Self {
            own_color: PulseColor::Green,
            effective_color: PulseColor::Green,
            own_open_red: 0,
            own_open_yellow: 0,
            subtree_open_red: 0,
            subtree_open_yellow: 0,
        }
    }
}

/// Computes per-node pulse colors and bubbles child Yellow/Red alerts upward through every ancestor
/// up to root so collapsed parent directories never hide descendant alerts.
#[must_use]
pub fn compute_tree_pulses(
    tree: &TreeTopology,
    thoughts: &[Thought],
) -> BTreeMap<NodeId, NodePulse> {
    let mut pulses: BTreeMap<NodeId, NodePulse> = tree
        .nodes()
        .map(|node| (node.id().clone(), NodePulse::green()))
        .collect();

    for thought in thoughts {
        let Some(entry) = pulses.get_mut(thought.node_id()) else {
            continue;
        };
        let contribution = match thought.status() {
            ThoughtStatus::Resolved { .. } => None,
            ThoughtStatus::Watchlist => match thought.level() {
                ThoughtLevel::Note => None,
                ThoughtLevel::Yellow | ThoughtLevel::Red => Some(PulseColor::Yellow),
            },
            ThoughtStatus::Open => match thought.level() {
                ThoughtLevel::Note => None,
                ThoughtLevel::Yellow => Some(PulseColor::Yellow),
                ThoughtLevel::Red => Some(PulseColor::Red),
            },
        };

        if let Some(color) = contribution {
            entry.own_color = entry.own_color.escalate(color);
            entry.effective_color = entry.effective_color.escalate(color);
            match color {
                PulseColor::Red => {
                    entry.own_open_red += 1;
                    entry.subtree_open_red += 1;
                }
                PulseColor::Yellow => {
                    entry.own_open_yellow += 1;
                    entry.subtree_open_yellow += 1;
                }
                PulseColor::Green => {}
            }
        }
    }

    // Bubble each node's own counts and color upward to every ancestor.
    let snapshot: Vec<(NodeId, PulseColor, usize, usize)> = pulses
        .iter()
        .map(|(id, pulse)| {
            (
                id.clone(),
                pulse.own_color,
                pulse.own_open_red,
                pulse.own_open_yellow,
            )
        })
        .collect();

    for (node_id, own_color, own_red, own_yellow) in snapshot {
        if own_color == PulseColor::Green && own_red == 0 && own_yellow == 0 {
            continue;
        }
        for ancestor_id in tree.ancestors_of(&node_id) {
            if let Some(ancestor_pulse) = pulses.get_mut(&ancestor_id) {
                ancestor_pulse.effective_color = ancestor_pulse.effective_color.escalate(own_color);
                ancestor_pulse.subtree_open_red += own_red;
                ancestor_pulse.subtree_open_yellow += own_yellow;
            }
        }
    }

    pulses
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "decision", rename_all = "snake_case")]
pub enum SoftPauseDecision {
    NoPause,
    TriggerSoftPause {
        thought_id: ThoughtId,
        reason: NonEmptyText,
    },
}

/// Decides whether posting `thought` triggers a write Soft-Pause under the active `ParticipationMode`.
#[must_use]
pub fn evaluate_soft_pause(
    thought: &Thought,
    participation: ParticipationMode,
    soft_pause_on_red: bool,
) -> SoftPauseDecision {
    if !matches!(thought.status(), ThoughtStatus::Open) {
        return SoftPauseDecision::NoPause;
    }

    match thought.level() {
        ThoughtLevel::Note => SoftPauseDecision::NoPause,
        ThoughtLevel::Red => {
            if soft_pause_on_red {
                SoftPauseDecision::TriggerSoftPause {
                    thought_id: thought.id().clone(),
                    reason: thought.summary().clone(),
                }
            } else {
                SoftPauseDecision::NoPause
            }
        }
        ThoughtLevel::Yellow => match participation {
            ParticipationMode::CoCreate => SoftPauseDecision::TriggerSoftPause {
                thought_id: thought.id().clone(),
                reason: thought.summary().clone(),
            },
            ParticipationMode::Lead | ParticipationMode::Focus => SoftPauseDecision::NoPause,
        },
    }
}

/// Recipients that must receive cognitive-sync notices when BOSS rules directly on a node.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct BossRulingSyncPlan {
    pub primary_target: NodeId,
    pub cc_recipients: Vec<NodeId>,
}

/// Computes the deterministic set of nodes to CC when BOSS directly rules on `ruled_node`,
/// preventing cognitive divergence between a child node, its direct parent Manager, and any
/// counterpart on an active work order.
#[must_use]
pub fn sync_recipients_on_boss_ruling(
    tree: &TreeTopology,
    ruled_node: &NodeId,
    related_order: Option<&WorkOrder>,
) -> BossRulingSyncPlan {
    let mut cc = Vec::new();
    let mut push_unique = |candidate: NodeId| {
        if &candidate != ruled_node && !cc.contains(&candidate) {
            cc.push(candidate);
        }
    };

    if let Some(parent) = tree.parent_of(ruled_node) {
        push_unique(parent.clone());
    }

    if let Some(order) = related_order {
        push_unique(order.from_node().clone());
        push_unique(order.to_node().clone());

        if order.kind() == OrderKind::PeerRequest
            && let Some(common_anc) = tree.common_ancestor(order.from_node(), order.to_node())
        {
            push_unique(common_anc);
        }
    }

    BossRulingSyncPlan {
        primary_target: ruled_node.clone(),
        cc_recipients: cc,
    }
}
