use std::collections::BTreeSet;
use std::fmt;

use mellos_core::data::identity::{BossTrigger, Envelope, SenderIdentity};
use mellos_core::data::node::NodeId;
use mellos_core::data::text::{NonEmptyText, TextError};
use mellos_core::data::timestamp::TimestampMs;
use mellos_core::data::tree::TreeTopology;
use serde::Serialize;
use thiserror::Error;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ModifierKey {
    Ctrl,
    Alt,
    Shift,
    Win,
}

impl ModifierKey {
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "ctrl" | "control" => Some(Self::Ctrl),
            "alt" | "option" => Some(Self::Alt),
            "shift" => Some(Self::Shift),
            "win" | "super" | "meta" => Some(Self::Win),
            _ => None,
        }
    }

    pub const fn canonical_name(self) -> &'static str {
        match self {
            Self::Ctrl => "Ctrl",
            Self::Alt => "Alt",
            Self::Shift => "Shift",
            Self::Win => "Win",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum HotkeyError {
    #[error("hotkey descriptor cannot be empty")]
    Empty,
    #[error("hotkey '{raw}' contains an empty '+' segment")]
    EmptySegment { raw: String },
    #[error("hotkey '{raw}' has duplicate modifier '{modifier}'")]
    DuplicateModifier { raw: String, modifier: &'static str },
    #[error("hotkey '{raw}' must end with a non-modifier primary key")]
    MissingPrimaryKey { raw: String },
    #[error("hotkey '{raw}' specifies multiple primary keys ('{first}' and '{second}')")]
    MultiplePrimaryKeys {
        raw: String,
        first: String,
        second: String,
    },
    #[error("hotkey '{raw}' has unsupported key token '{token}'")]
    InvalidKeyToken { raw: String, token: String },
}

/// Valid-by-construction global PTT hotkey descriptor (e.g. `"Alt+Space"`, `"Ctrl+Shift+V"`).
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize)]
pub struct HotkeySpec {
    modifiers: Vec<ModifierKey>,
    primary_key: String,
}

impl HotkeySpec {
    pub fn default_ptt() -> Self {
        Self::parse("Alt+Space").expect("Alt+Space is a valid PTT hotkey")
    }

    pub fn parse(raw: &str) -> Result<Self, HotkeyError> {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return Err(HotkeyError::Empty);
        }

        let mut modifiers = BTreeSet::new();
        let mut primary_key: Option<String> = None;

        for part in trimmed.split('+') {
            let token = part.trim();
            if token.is_empty() {
                return Err(HotkeyError::EmptySegment {
                    raw: raw.to_owned(),
                });
            }

            if let Some(modifier) = ModifierKey::parse(token) {
                if !modifiers.insert(modifier) {
                    return Err(HotkeyError::DuplicateModifier {
                        raw: raw.to_owned(),
                        modifier: modifier.canonical_name(),
                    });
                }
            } else {
                let normalized = normalize_primary_key(token).ok_or_else(|| {
                    HotkeyError::InvalidKeyToken {
                        raw: raw.to_owned(),
                        token: token.to_owned(),
                    }
                })?;
                if let Some(first) = primary_key {
                    return Err(HotkeyError::MultiplePrimaryKeys {
                        raw: raw.to_owned(),
                        first,
                        second: normalized,
                    });
                }
                primary_key = Some(normalized);
            }
        }

        let Some(primary_key) = primary_key else {
            return Err(HotkeyError::MissingPrimaryKey {
                raw: raw.to_owned(),
            });
        };

        Ok(Self {
            modifiers: modifiers.into_iter().collect(),
            primary_key,
        })
    }

    pub fn modifiers(&self) -> &[ModifierKey] {
        &self.modifiers
    }

    pub fn primary_key(&self) -> &str {
        &self.primary_key
    }

    pub fn canonical_string(&self) -> String {
        let mut parts: Vec<&str> = self
            .modifiers
            .iter()
            .map(|m| m.canonical_name())
            .collect();
        parts.push(&self.primary_key);
        parts.join("+")
    }
}

impl fmt::Display for HotkeySpec {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.canonical_string())
    }
}

fn normalize_primary_key(token: &str) -> Option<String> {
    let lower = token.to_ascii_lowercase();
    match lower.as_str() {
        "space" | "spacebar" => Some("Space".to_owned()),
        "tab" => Some("Tab".to_owned()),
        "enter" | "return" => Some("Enter".to_owned()),
        "esc" | "escape" => Some("Escape".to_owned()),
        "backspace" => Some("Backspace".to_owned()),
        "insert" => Some("Insert".to_owned()),
        "delete" => Some("Delete".to_owned()),
        "home" => Some("Home".to_owned()),
        "end" => Some("End".to_owned()),
        "pageup" => Some("PageUp".to_owned()),
        "pagedown" => Some("PageDown".to_owned()),
        "up" | "down" | "left" | "right" => {
            let mut chars = lower.chars();
            let first = chars.next()?.to_ascii_uppercase();
            Some(format!("{first}{}", chars.as_str()))
        }
        _ => {
            if let Some(rest) = lower.strip_prefix('f')
                && let Ok(num) = rest.parse::<u8>()
                && (1..=24).contains(&num)
            {
                return Some(format!("F{num}"));
            }
            if token.len() == 1 {
                let ch = token.chars().next()?;
                if ch.is_ascii_alphanumeric() {
                    return Some(ch.to_ascii_uppercase().to_string());
                }
            }
            None
        }
    }
}

/// Caller-supplied UI context used for fallback routing when no node is explicitly mentioned.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct VoiceRoutingContext {
    pub focused_node: Option<NodeId>,
    pub last_announced_node: Option<NodeId>,
    pub latest_red_node: Option<NodeId>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum VoiceRouteReason {
    ExplicitMention { matched_tokens: Vec<String> },
    FocusedFallback,
    LastAnnouncedFallback,
    LatestRedFallback,
    RootFallback,
}

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum VoiceRouteError {
    #[error("voice transcript is empty: {0}")]
    EmptyTranscript(#[from] TextError),
    #[error("mentioned node '{node_id}' does not have an active AI agent (mode: {mode})")]
    MentionedNodeHasNoAgent { node_id: NodeId, mode: &'static str },
    #[error("no eligible agent-bearing node found in topology to receive voice command")]
    NoEligibleTargetNode,
}

/// Explicit routing result containing target node IDs and ready-to-deliver `BOSS (VoiceCommand)` envelopes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct VoiceRoutePlan {
    pub targets: Vec<NodeId>,
    pub reason: VoiceRouteReason,
    pub envelopes: Vec<Envelope>,
}

/// Pure functional voice mention router mapping spoken BOSS transcripts onto `TreeTopology` nodes.
///
/// Resolution order:
/// 1. Explicit node mentions matching a node's `display_name` or `id` (longest match first,
///    word-boundary aware, case-insensitive).
/// 2. Fallback to `context.focused_node` (if present and agent-bearing).
/// 3. Fallback to `context.last_announced_node` (if present and agent-bearing).
/// 4. Fallback to `context.latest_red_node` (if present and agent-bearing).
/// 5. Fallback to `topology.root_id()` (if agent-bearing).
pub fn route_voice_transcript(
    topology: &TreeTopology,
    raw_transcript: &str,
    context: &VoiceRoutingContext,
    now: TimestampMs,
) -> Result<VoiceRoutePlan, VoiceRouteError> {
    let body = NonEmptyText::parse(raw_transcript)?;
    let lower_transcript = body.as_str().to_ascii_lowercase();

    let mentions = find_explicit_mentions(topology, &lower_transcript);
    let (targets, reason) = if !mentions.is_empty() {
        let mut target_ids = Vec::with_capacity(mentions.len());
        let mut matched_tokens = Vec::with_capacity(mentions.len());
        for (node_id, token) in mentions {
            let node = topology
                .get(&node_id)
                .expect("mentioned node came from topology");
            if node.agent().is_none() {
                return Err(VoiceRouteError::MentionedNodeHasNoAgent {
                    node_id,
                    mode: node.mode().kind_name(),
                });
            }
            target_ids.push(node_id);
            matched_tokens.push(token);
        }
        (
            target_ids,
            VoiceRouteReason::ExplicitMention { matched_tokens },
        )
    } else if let Some(id) = resolve_eligible_node(topology, context.focused_node.as_ref()) {
        (vec![id], VoiceRouteReason::FocusedFallback)
    } else if let Some(id) = resolve_eligible_node(topology, context.last_announced_node.as_ref()) {
        (vec![id], VoiceRouteReason::LastAnnouncedFallback)
    } else if let Some(id) = resolve_eligible_node(topology, context.latest_red_node.as_ref()) {
        (vec![id], VoiceRouteReason::LatestRedFallback)
    } else if topology.root().agent().is_some() {
        (
            vec![topology.root_id().clone()],
            VoiceRouteReason::RootFallback,
        )
    } else {
        return Err(VoiceRouteError::NoEligibleTargetNode);
    };

    let envelopes = targets
        .iter()
        .map(|recipient| Envelope {
            sender: SenderIdentity::boss(BossTrigger::VoiceCommand, None),
            recipient: recipient.clone(),
            body: body.clone(),
            active_order_id: None,
            image_attachments: Vec::new(),
            created_at: now,
        })
        .collect();

    Ok(VoiceRoutePlan {
        targets,
        reason,
        envelopes,
    })
}

fn resolve_eligible_node(topology: &TreeTopology, candidate: Option<&NodeId>) -> Option<NodeId> {
    let id = candidate?;
    let node = topology.get(id)?;
    if node.agent().is_some() {
        Some(id.clone())
    } else {
        None
    }
}

fn find_explicit_mentions(
    topology: &TreeTopology,
    lower_transcript: &str,
) -> Vec<(NodeId, String)> {
    struct Candidate<'a> {
        node_id: &'a NodeId,
        pattern: String,
        original: String,
    }

    let mut candidates = Vec::new();
    for node in topology.nodes() {
        let id_str = node.id().as_str();
        let display = node.display_name().as_str();

        // Full canonical NodeId (e.g. "source/game-core").
        candidates.push(Candidate {
            node_id: node.id(),
            pattern: id_str.to_ascii_lowercase(),
            original: id_str.to_owned(),
        });

        // Display name (e.g. "GameCore").
        let display_lower = display.to_ascii_lowercase();
        if display_lower != id_str {
            candidates.push(Candidate {
                node_id: node.id(),
                pattern: display_lower,
                original: display.to_owned(),
            });
        }

        // Leaf segment of multi-segment NodeId (e.g. "game-core" from "source/game-core").
        if let Some((_, leaf_seg)) = id_str.rsplit_once('/')
            && leaf_seg.len() >= 3
        {
            candidates.push(Candidate {
                node_id: node.id(),
                pattern: leaf_seg.to_ascii_lowercase(),
                original: leaf_seg.to_owned(),
            });
        }
    }

    // Sort longest pattern first so more specific names win overlapping spans.
    candidates.sort_by(|a, b| {
        b.pattern
            .len()
            .cmp(&a.pattern.len())
            .then_with(|| a.node_id.cmp(b.node_id))
    });

    let mut claimed_ranges: Vec<(usize, usize)> = Vec::new();
    let mut hits: Vec<(usize, NodeId, String)> = Vec::new();
    let mut seen_nodes: BTreeSet<NodeId> = BTreeSet::new();

    for cand in candidates {
        if seen_nodes.contains(cand.node_id) {
            continue;
        }
        if let Some((start, end)) = find_bounded_match(lower_transcript, &cand.pattern) {
            let overlaps = claimed_ranges
                .iter()
                .any(|&(s, e)| start < e && end > s);
            if !overlaps {
                claimed_ranges.push((start, end));
                seen_nodes.insert(cand.node_id.clone());
                hits.push((start, cand.node_id.clone(), cand.original));
            }
        }
    }

    // Return mentions in the order spoken by the BOSS.
    hits.sort_by_key(|(start, _, _)| *start);
    hits.into_iter()
        .map(|(_, node_id, token)| (node_id, token))
        .collect()
}

fn find_bounded_match(haystack: &str, needle: &str) -> Option<(usize, usize)> {
    if needle.is_empty() {
        return None;
    }
    let mut search_from = 0;
    while let Some(rel_idx) = haystack[search_from..].find(needle) {
        let start = search_from + rel_idx;
        let end = start + needle.len();

        let left_ok = haystack[..start]
            .chars()
            .next_back()
            .is_none_or(is_mention_boundary);
        let right_ok = haystack[end..]
            .chars()
            .next()
            .is_none_or(is_mention_boundary);

        if left_ok && right_ok {
            return Some((start, end));
        }

        // Advance safely past the matched start character boundary.
        let step = haystack[start..]
            .chars()
            .next()
            .map_or(1, char::len_utf8);
        search_from = start + step;
    }
    None
}

fn is_mention_boundary(ch: char) -> bool {
    !(ch.is_ascii_alphanumeric() || ch == '_' || ch == '-' || ch == '/')
}
