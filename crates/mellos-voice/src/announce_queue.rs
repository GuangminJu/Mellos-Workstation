use std::num::NonZeroUsize;

use mellos_core::data::node::NodeId;
use mellos_core::data::project::VoiceConfig;
use mellos_core::data::text::NonEmptyText;
use mellos_core::data::thought::ParticipationMode;
use mellos_core::data::timestamp::TimestampMs;
use mellos_core::rules::voice_policy::{
    MAX_SPOKEN_SUMMARY_CHARS, VoiceDecision, VoiceEvent, VoicePriority, evaluate_voice_policy,
};
use serde::Serialize;

use crate::winrt_tts::{MAX_TTS_DURATION_SECS, SpeechRequest, VoiceSlotIndex};

/// Default burst-coalescing window (3 seconds) preventing alert storms from flooding audio.
pub const DEFAULT_COALESCE_WINDOW_MS: u64 = 3_000;
/// Default maximum buffered announcements in the serial speech queue.
pub const DEFAULT_MAX_QUEUE_LEN: usize = 32;
/// Word budget keeping spoken summaries comfortably within `<= 15` seconds at normal TTS cadence.
pub const MAX_SPOKEN_WORDS_FOR_15S: usize = 36;

/// Single queued (or burst-coalesced) spoken alert ready for TTS dispatch.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct QueuedUtterance {
    pub utterance_id: NonEmptyText,
    pub node_id: NodeId,
    pub display_name: NonEmptyText,
    pub priority: VoicePriority,
    pub spoken_text: NonEmptyText,
    pub voice_slot: VoiceSlotIndex,
    pub coalesced_count: usize,
    pub enqueued_at: TimestampMs,
    pub sequence: u64,
}

impl QueuedUtterance {
    /// Converts this queued utterance into an owned `SpeechRequest` for worker-thread transfer.
    pub fn to_speech_request(&self) -> SpeechRequest {
        SpeechRequest::new(
            self.utterance_id.clone(),
            self.spoken_text.clone(),
            self.voice_slot,
        )
        .with_max_duration_secs(MAX_TTS_DURATION_SECS)
    }
}

/// Explicit reaction returned whenever a domain `VoiceEvent` is evaluated and offered to the queue.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "outcome", rename_all = "snake_case")]
pub enum EnqueueOutcome {
    Silent,
    Queued { utterance: QueuedUtterance },
    Coalesced { utterance: QueuedUtterance },
    DroppedCapacity { reason: &'static str },
}

/// Priority announcement queue (`Red > Approval > WatchedYellow`) with burst coalescing,
/// deterministic per-node voice routing, and strict `<= 15s` spoken summary enforcement.
#[derive(Debug, Clone)]
pub struct AnnounceQueue {
    items: Vec<QueuedUtterance>,
    coalesce_window_ms: u64,
    max_len: usize,
    next_sequence: u64,
}

impl AnnounceQueue {
    pub const fn new(coalesce_window_ms: u64, max_len: NonZeroUsize) -> Self {
        Self {
            items: Vec::new(),
            coalesce_window_ms,
            max_len: max_len.get(),
            next_sequence: 1,
        }
    }

    pub fn new_default() -> Self {
        Self::new(
            DEFAULT_COALESCE_WINDOW_MS,
            NonZeroUsize::new(DEFAULT_MAX_QUEUE_LEN).expect("DEFAULT_MAX_QUEUE_LEN is non-zero"),
        )
    }

    pub const fn len(&self) -> usize {
        self.items.len()
    }

    pub const fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    pub fn clear(&mut self) {
        self.items.clear();
    }

    /// Evaluates `event` through `mellos_core::rules::voice_policy` and inserts or coalesces it.
    pub fn enqueue_event(
        &mut self,
        config: &VoiceConfig,
        participation: ParticipationMode,
        event: &VoiceEvent,
        now: TimestampMs,
    ) -> EnqueueOutcome {
        let VoiceDecision::Speak {
            priority,
            spoken_text,
            voice_seed_node,
        } = evaluate_voice_policy(config, participation, event)
        else {
            return EnqueueOutcome::Silent;
        };

        let display_name = event_display_name(event);
        let bounded_speech = clamp_to_15s_budget(spoken_text.as_str());

        // Coalesce burst alerts from the same node at the same priority inside the window.
        if let Some(existing) = self.items.iter_mut().find(|item| {
            item.node_id == voice_seed_node
                && item.priority == priority
                && within_window(item.enqueued_at, now, self.coalesce_window_ms)
        }) {
            existing.coalesced_count = existing.coalesced_count.saturating_add(1);
            existing.enqueued_at = now;
            let merged = format_coalesced_summary(
                existing.display_name.as_str(),
                priority,
                existing.coalesced_count,
                bounded_speech.as_str(),
            );
            existing.spoken_text = merged;
            return EnqueueOutcome::Coalesced {
                utterance: existing.clone(),
            };
        }

        // Enforce capacity: evict lowest-priority (newest) item only if incoming outranks it.
        if self.items.len() >= self.max_len {
            let lowest_idx = self.find_lowest_priority_index();
            if let Some(idx) = lowest_idx
                && self.items[idx].priority < priority
            {
                self.items.remove(idx);
            } else {
                return EnqueueOutcome::DroppedCapacity {
                    reason: "announce queue full with equal or higher priority alerts",
                };
            }
        }

        let seq = self.next_sequence;
        self.next_sequence = self.next_sequence.saturating_add(1);

        let utterance_id = NonEmptyText::parse(&format!("utt_{seq:06}"))
            .expect("formatted utterance_id is non-empty");
        let voice_slot = VoiceSlotIndex::for_node(&voice_seed_node);

        let utterance = QueuedUtterance {
            utterance_id,
            node_id: voice_seed_node,
            display_name,
            priority,
            spoken_text: bounded_speech,
            voice_slot,
            coalesced_count: 1,
            enqueued_at: now,
            sequence: seq,
        };
        self.items.push(utterance.clone());
        EnqueueOutcome::Queued { utterance }
    }

    /// Peeks at the highest-priority next announcement (`Red > Approval > WatchedYellow`, FIFO tie-break).
    pub fn peek_next(&self) -> Option<&QueuedUtterance> {
        let idx = self.find_highest_priority_index()?;
        self.items.get(idx)
    }

    /// Pops the highest-priority next announcement (`Red > Approval > WatchedYellow`, FIFO tie-break).
    pub fn pop_next(&mut self) -> Option<QueuedUtterance> {
        let idx = self.find_highest_priority_index()?;
        Some(self.items.remove(idx))
    }

    fn find_highest_priority_index(&self) -> Option<usize> {
        self.items
            .iter()
            .enumerate()
            .min_by(|(_, a), (_, b)| {
                // Reverse priority so Red (highest) sorts first; ascending sequence for FIFO.
                b.priority
                    .cmp(&a.priority)
                    .then(a.sequence.cmp(&b.sequence))
            })
            .map(|(idx, _)| idx)
    }

    fn find_lowest_priority_index(&self) -> Option<usize> {
        self.items
            .iter()
            .enumerate()
            .min_by(|(_, a), (_, b)| {
                // Lowest priority first; among equal low-priority items evict the newest.
                a.priority
                    .cmp(&b.priority)
                    .then(b.sequence.cmp(&a.sequence))
            })
            .map(|(idx, _)| idx)
    }
}

fn event_display_name(event: &VoiceEvent) -> NonEmptyText {
    match event {
        VoiceEvent::ThoughtPosted { display_name, .. }
        | VoiceEvent::BossApprovalRequired { display_name, .. }
        | VoiceEvent::BoundaryViolation { display_name, .. }
        | VoiceEvent::BuildFailed { display_name, .. } => display_name.clone(),
    }
}

const fn within_window(earlier: TimestampMs, later: TimestampMs, window_ms: u64) -> bool {
    let delta = later.as_epoch_ms().saturating_sub(earlier.as_epoch_ms());
    delta <= window_ms
}

fn priority_label(priority: VoicePriority) -> &'static str {
    match priority {
        VoicePriority::Red => "red alerts",
        VoicePriority::Approval => "approvals",
        VoicePriority::WatchedYellow => "updates",
    }
}

fn format_coalesced_summary(
    display_name: &str,
    priority: VoicePriority,
    count: usize,
    latest_text: &str,
) -> NonEmptyText {
    let latest_tail = latest_text
        .split_once(':')
        .map_or(latest_text, |(_, tail)| tail.trim());
    let combined = format!(
        "{display_name} has {count} {}: {latest_tail}",
        priority_label(priority)
    );
    clamp_to_15s_budget(&combined)
}

/// Bounds any spoken summary to both `MAX_SPOKEN_WORDS_FOR_15S` and `MAX_SPOKEN_SUMMARY_CHARS`
/// so TTS playback always stays concise (`<= 15` seconds).
pub fn clamp_to_15s_budget(raw: &str) -> NonEmptyText {
    let words_bounded = raw
        .split_whitespace()
        .take(MAX_SPOKEN_WORDS_FOR_15S)
        .collect::<Vec<_>>()
        .join(" ");
    let chars_bounded: String = words_bounded
        .chars()
        .take(MAX_SPOKEN_SUMMARY_CHARS)
        .collect();
    NonEmptyText::parse(&chars_bounded)
        .unwrap_or_else(|_| NonEmptyText::parse("Attention needed").expect("static fallback"))
}
