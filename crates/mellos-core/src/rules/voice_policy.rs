use serde::Serialize;

use crate::data::node::NodeId;
use crate::data::project::{VoiceAnnouncePolicy, VoiceConfig};
use crate::data::text::NonEmptyText;
use crate::data::thought::{ParticipationMode, ThoughtLevel};

pub const MAX_SPOKEN_SUMMARY_CHARS: usize = 120;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum VoiceEvent {
    ThoughtPosted {
        node_id: NodeId,
        display_name: NonEmptyText,
        level: ThoughtLevel,
        summary: NonEmptyText,
        node_watched: bool,
    },
    BossApprovalRequired {
        node_id: NodeId,
        display_name: NonEmptyText,
        summary: NonEmptyText,
    },
    BoundaryViolation {
        node_id: NodeId,
        display_name: NonEmptyText,
        summary: NonEmptyText,
    },
    BuildFailed {
        node_id: NodeId,
        display_name: NonEmptyText,
        error_count: usize,
        node_watched: bool,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum VoicePriority {
    WatchedYellow,
    Approval,
    Red,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "decision", rename_all = "snake_case")]
pub enum VoiceDecision {
    Silent,
    Speak {
        priority: VoicePriority,
        spoken_text: NonEmptyText,
        voice_seed_node: NodeId,
    },
}

/// Strips inline code spans, fenced blocks, raw braces/semicolons, and path slashes so TTS never
/// reads raw source code aloud, and bounds output to `MAX_SPOKEN_SUMMARY_CHARS`.
fn sanitize_for_speech(prefix: &str, raw: &str) -> NonEmptyText {
    let mut cleaned = String::with_capacity(raw.len());
    let mut in_backtick = false;
    for ch in raw.chars() {
        if ch == '`' {
            in_backtick = !in_backtick;
            continue;
        }
        if in_backtick {
            continue;
        }
        match ch {
            '{' | '}' | '[' | ']' | '<' | '>' | ';' | '\\' | '/' | '\n' | '\r' | '\t' => {
                cleaned.push(' ');
            }
            _ => cleaned.push(ch),
        }
    }

    let collapsed = cleaned.split_whitespace().collect::<Vec<_>>().join(" ");
    let body = if collapsed.is_empty() {
        "needs your attention".to_owned()
    } else {
        collapsed
    };

    let combined = format!("{prefix}: {body}");
    let truncated: String = combined.chars().take(MAX_SPOKEN_SUMMARY_CHARS).collect();
    NonEmptyText::parse(&truncated).expect("prefix ensures spoken text is never empty")
}

/// Pure voice announcement policy deciding whether an event speaks, its priority, and concise
/// spoken summary text (strictly bounded, zero raw code).
#[must_use]
pub fn evaluate_voice_policy(
    config: &VoiceConfig,
    participation: ParticipationMode,
    event: &VoiceEvent,
) -> VoiceDecision {
    if !config.enabled || config.announce_policy == VoiceAnnouncePolicy::Muted {
        return VoiceDecision::Silent;
    }

    match event {
        VoiceEvent::ThoughtPosted {
            node_id,
            display_name,
            level,
            summary,
            node_watched,
        } => match level {
            ThoughtLevel::Note => VoiceDecision::Silent,
            ThoughtLevel::Red => {
                let prefix = format!("{} red alert", display_name.as_str());
                VoiceDecision::Speak {
                    priority: VoicePriority::Red,
                    spoken_text: sanitize_for_speech(&prefix, summary.as_str()),
                    voice_seed_node: node_id.clone(),
                }
            }
            ThoughtLevel::Yellow => {
                if participation == ParticipationMode::Focus {
                    return VoiceDecision::Silent;
                }
                let allowed_by_policy = match config.announce_policy {
                    VoiceAnnouncePolicy::Muted | VoiceAnnouncePolicy::RedOnly => false,
                    VoiceAnnouncePolicy::RedAndWatched => *node_watched,
                    VoiceAnnouncePolicy::StudioAll => true,
                };
                if !allowed_by_policy {
                    return VoiceDecision::Silent;
                }
                let prefix = format!("{} note", display_name.as_str());
                VoiceDecision::Speak {
                    priority: VoicePriority::WatchedYellow,
                    spoken_text: sanitize_for_speech(&prefix, summary.as_str()),
                    voice_seed_node: node_id.clone(),
                }
            }
        },

        VoiceEvent::BossApprovalRequired {
            node_id,
            display_name,
            summary,
        } => {
            let prefix = format!("{} approval needed", display_name.as_str());
            VoiceDecision::Speak {
                priority: VoicePriority::Approval,
                spoken_text: sanitize_for_speech(&prefix, summary.as_str()),
                voice_seed_node: node_id.clone(),
            }
        }

        VoiceEvent::BoundaryViolation {
            node_id,
            display_name,
            summary,
        } => {
            let prefix = format!("{} boundary alarm", display_name.as_str());
            VoiceDecision::Speak {
                priority: VoicePriority::Red,
                spoken_text: sanitize_for_speech(&prefix, summary.as_str()),
                voice_seed_node: node_id.clone(),
            }
        }

        VoiceEvent::BuildFailed {
            node_id,
            display_name,
            error_count,
            node_watched,
        } => {
            if participation == ParticipationMode::Focus {
                return VoiceDecision::Silent;
            }
            let allowed = match config.announce_policy {
                VoiceAnnouncePolicy::Muted | VoiceAnnouncePolicy::RedOnly => false,
                VoiceAnnouncePolicy::RedAndWatched => *node_watched,
                VoiceAnnouncePolicy::StudioAll => true,
            };
            if !allowed {
                return VoiceDecision::Silent;
            }
            let prefix = format!("{} build failed", display_name.as_str());
            let body = format!("{error_count} compiler or test errors detected");
            VoiceDecision::Speak {
                priority: VoicePriority::WatchedYellow,
                spoken_text: sanitize_for_speech(&prefix, &body),
                voice_seed_node: node_id.clone(),
            }
        }
    }
}
