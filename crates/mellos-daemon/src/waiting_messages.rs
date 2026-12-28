//! The messages that wait for one agent, and whether the agent has to be called to them.

use std::collections::VecDeque;
use std::time::{Duration, Instant};

use mellos_store::inbox::InboxSeq;
use serde::Deserialize;

/// An agent that has been called this often and read nothing is not called again until there is
/// something new: each call costs it a turn.
const CALLS_WITHOUT_ANSWER: u8 = 3;

/// One message on its way to a live agent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct QueuedMessage {
    /// Its place in the stored inbox, which it leaves when the agent has read it. `None` for
    /// what holds only for this run of the agent, such as its brief.
    pub stored: Option<InboxSeq>,
    /// Whether it is kept from the agent while the emergency stop is on. What the BOSS says and
    /// what holds only for this run is not; everything else would set the agent working.
    pub waits_out_stop: bool,
    pub rendered: String,
}

/// A non-empty batch of deliverable messages currently leased to a client awaiting `inbox_ack`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct LeasedBatch {
    pub delivery_id: String,
    pub messages: Vec<QueuedMessage>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct InFlightLease {
    delivery_id: String,
    messages: Vec<QueuedMessage>,
    leased_at: Instant,
}

/// What the agent's program says about the turn when it is ready to be called.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum TurnNews {
    Runs,
    Ended,
    /// It failed, or ended with the call unread. A call now would most likely end the same way.
    BrokenOff,
    /// A person stopped it. Claude Code then tells its agent to take up no work until a person
    /// writes to it, so a call before that costs a turn and is not followed (seen with 2.1.355).
    Interrupted,
}

#[derive(Default)]
pub(crate) struct WaitingMessages {
    pending: VecDeque<QueuedMessage>,
    in_flight: Vec<InFlightLease>,
    stop_is_on: bool,
    /// Set from a call until the agent reads its messages or the turn it was called in ends:
    /// one call covers every message that arrives in between.
    called: bool,
    calls_unanswered: u8,
    /// A person stopped the agent and no turn has begun since.
    interrupted: bool,
}

impl WaitingMessages {
    pub(crate) fn len(&self) -> usize {
        self.pending.len()
    }

    pub(crate) const fn is_interrupted(&self) -> bool {
        self.interrupted
    }

    pub(crate) fn push(&mut self, message: QueuedMessage) {
        self.calls_unanswered = 0;
        self.pending.push_back(message);
    }

    pub(crate) fn emergency_stop(&mut self, on: bool) {
        if self.stop_is_on && !on {
            self.calls_unanswered = 0;
        }
        self.stop_is_on = on;
    }

    pub(crate) fn observe_turn(&mut self, news: TurnNews) {
        match news {
            TurnNews::Runs => {
                self.interrupted = false;
                if !self.called {
                    self.calls_unanswered = 0;
                }
            }
            TurnNews::Ended => self.called = false,
            TurnNews::BrokenOff => {
                self.called = false;
                self.calls_unanswered = CALLS_WITHOUT_ANSWER;
            }
            TurnNews::Interrupted => {
                self.called = false;
                self.interrupted = true;
            }
        }
    }

    pub(crate) fn has_deliverable(&self) -> bool {
        self.pending
            .iter()
            .any(|message| self.may_be_given(message))
    }

    pub(crate) fn call_due(&self) -> bool {
        !self.called
            && !self.interrupted
            && self.calls_unanswered < CALLS_WITHOUT_ANSWER
            && self.has_deliverable()
    }

    pub(crate) fn record_call(&mut self) {
        self.called = true;
        self.calls_unanswered += 1;
    }

    /// Removes and returns every message that may be given now, oldest first.
    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) fn collect(&mut self) -> Vec<QueuedMessage> {
        self.called = false;
        self.calls_unanswered = 0;
        let (given, kept): (Vec<_>, Vec<_>) = std::mem::take(&mut self.pending)
            .into_iter()
            .partition(|message| self.may_be_given(message));
        self.pending = kept.into();
        given
    }

    /// Leases every deliverable message under `delivery_id` without discarding them until
    /// `ack_lease` is called. Returns `None` when no deliverable messages are pending.
    pub(crate) fn lease(&mut self, delivery_id: String, now: Instant) -> Option<LeasedBatch> {
        self.called = false;
        self.calls_unanswered = 0;
        let (given, kept): (Vec<_>, Vec<_>) = std::mem::take(&mut self.pending)
            .into_iter()
            .partition(|message| self.may_be_given(message));
        self.pending = kept.into();
        if given.is_empty() {
            return None;
        }
        self.in_flight.push(InFlightLease {
            delivery_id: delivery_id.clone(),
            messages: given.clone(),
            leased_at: now,
        });
        Some(LeasedBatch {
            delivery_id,
            messages: given,
        })
    }

    /// Returns the stored `InboxSeq` values belonging to an active lease without clearing it.
    pub(crate) fn peek_lease(&self, delivery_id: &str) -> Option<Vec<InboxSeq>> {
        self.in_flight
            .iter()
            .find(|lease| lease.delivery_id == delivery_id)
            .map(|lease| {
                lease
                    .messages
                    .iter()
                    .filter_map(|message| message.stored)
                    .collect()
            })
    }

    /// Clears an active lease once the client has acknowledged delivery and SQLite rows were
    /// removed. Idempotent: returns `false` when `delivery_id` is unknown or already cleared.
    pub(crate) fn ack_lease(&mut self, delivery_id: &str) -> bool {
        let Some(pos) = self
            .in_flight
            .iter()
            .position(|lease| lease.delivery_id == delivery_id)
        else {
            return false;
        };
        self.in_flight.remove(pos);
        true
    }

    /// Restores an active lease's messages to the front of `pending` in their original order.
    /// Returns `false` when `delivery_id` is unknown or already cleared.
    pub(crate) fn restore_lease(&mut self, delivery_id: &str) -> bool {
        let Some(pos) = self
            .in_flight
            .iter()
            .position(|lease| lease.delivery_id == delivery_id)
        else {
            return false;
        };
        let lease = self.in_flight.remove(pos);
        self.prepend_restored(lease.messages);
        true
    }

    /// Expires any in-flight leases older than `timeout`, restoring their messages to the front
    /// of `pending` in original order and returning the expired `delivery_id`s.
    pub(crate) fn expire_leases(&mut self, now: Instant, timeout: Duration) -> Vec<String> {
        let mut expired = Vec::new();
        let mut kept = Vec::with_capacity(self.in_flight.len());
        for lease in std::mem::take(&mut self.in_flight) {
            if now.saturating_duration_since(lease.leased_at) >= timeout {
                expired.push(lease);
            } else {
                kept.push(lease);
            }
        }
        self.in_flight = kept;
        if expired.is_empty() {
            return Vec::new();
        }
        let ids: Vec<String> = expired
            .iter()
            .map(|lease| lease.delivery_id.clone())
            .collect();
        // Restore newest expired lease first so the oldest lease ends up at the very front.
        for lease in expired.into_iter().rev() {
            self.prepend_restored(lease.messages);
        }
        ids
    }

    fn prepend_restored(&mut self, messages: Vec<QueuedMessage>) {
        if messages.is_empty() {
            return;
        }
        self.calls_unanswered = 0;
        for message in messages.into_iter().rev() {
            self.pending.push_front(message);
        }
    }

    /// Removes and returns the oldest message that may be given now, with the place it had.
    pub(crate) fn take_next(&mut self) -> Option<(usize, QueuedMessage)> {
        let place = self
            .pending
            .iter()
            .position(|message| self.may_be_given(message))?;
        self.pending.remove(place).map(|message| (place, message))
    }

    /// Puts back, at the place it had, a message that was taken and reached no one.
    pub(crate) fn put_back(&mut self, place: usize, unread: QueuedMessage) {
        self.pending.insert(place, unread);
    }

    fn may_be_given(&self, message: &QueuedMessage) -> bool {
        !(self.stop_is_on && message.waits_out_stop)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn notice(rendered: &str) -> QueuedMessage {
        QueuedMessage {
            stored: None,
            waits_out_stop: false,
            rendered: rendered.to_owned(),
        }
    }

    fn from_a_unit(rendered: &str) -> QueuedMessage {
        QueuedMessage {
            waits_out_stop: true,
            ..notice(rendered)
        }
    }

    fn waiting(messages: impl IntoIterator<Item = QueuedMessage>) -> WaitingMessages {
        let mut waiting = WaitingMessages::default();
        messages
            .into_iter()
            .for_each(|message| waiting.push(message));
        waiting
    }

    fn texts(messages: &[QueuedMessage]) -> Vec<&str> {
        messages
            .iter()
            .map(|message| message.rendered.as_str())
            .collect()
    }

    #[test]
    fn messages_wait_out_the_emergency_stop_and_keep_their_order() {
        let mut queue = waiting([
            from_a_unit("from-superior"),
            notice("stop-notice"),
            from_a_unit("from-subordinate"),
        ]);
        queue.emergency_stop(true);

        let (place, notice) = queue.take_next().unwrap();
        assert_eq!((place, notice.rendered.as_str()), (1, "stop-notice"));
        assert_eq!(queue.take_next(), None);
        queue.put_back(place, notice);

        assert_eq!(texts(&queue.collect()), ["stop-notice"]);
        assert!(!queue.call_due());
        queue.observe_turn(TurnNews::BrokenOff);
        queue.emergency_stop(false);
        assert!(queue.call_due());
        assert_eq!(
            texts(&queue.collect()),
            ["from-superior", "from-subordinate"]
        );
    }

    #[test]
    fn one_call_covers_what_arrives_until_the_agent_reads_its_messages() {
        let mut queue = waiting([from_a_unit("first")]);
        assert!(queue.call_due());
        queue.record_call();
        queue.observe_turn(TurnNews::Runs);
        queue.push(from_a_unit("second"));
        assert!(!queue.call_due());

        assert_eq!(texts(&queue.collect()), ["first", "second"]);
        queue.push(from_a_unit("third"));
        assert!(queue.call_due());
    }

    #[test]
    fn an_agent_that_ended_its_turn_without_reading_is_called_again_but_not_for_ever() {
        let mut queue = waiting([from_a_unit("first")]);
        for _ in 0..CALLS_WITHOUT_ANSWER {
            assert!(queue.call_due());
            queue.record_call();
            queue.observe_turn(TurnNews::Ended);
        }
        assert!(!queue.call_due());
        queue.push(from_a_unit("second"));
        assert!(queue.call_due());
    }

    #[test]
    fn a_turn_broken_off_is_followed_by_a_call_only_once_there_is_a_reason() {
        let mut queue = waiting([from_a_unit("first")]);
        queue.record_call();
        queue.observe_turn(TurnNews::BrokenOff);
        assert!(!queue.call_due());
        queue.observe_turn(TurnNews::Runs);
        assert!(queue.call_due(), "the BOSS set it going again");
    }

    #[test]
    fn an_agent_a_person_stopped_is_not_called_until_a_turn_begins() {
        let mut queue = waiting([from_a_unit("first")]);
        queue.record_call();
        queue.observe_turn(TurnNews::Interrupted);
        queue.push(from_a_unit("second"));
        assert!(!queue.call_due());
        queue.observe_turn(TurnNews::Runs);
        assert!(queue.call_due());
    }

    #[test]
    fn leases_prevent_double_delivery_and_restore_in_original_order_on_expiry() {
        let t0 = Instant::now();
        let mut queue = waiting([from_a_unit("first"), from_a_unit("second")]);

        let batch1 = queue.lease("dlv-1".to_owned(), t0).expect("lease 1");
        assert_eq!(texts(&batch1.messages), ["first", "second"]);
        assert_eq!(queue.len(), 0);
        // A concurrent lease does not double-deliver messages already in flight.
        assert_eq!(queue.lease("dlv-empty".to_owned(), t0), None);

        // A new message arrives while dlv-1 is active; a second lease gets only the new one.
        queue.push(from_a_unit("third"));
        let t1 = t0 + Duration::from_secs(1);
        let batch2 = queue.lease("dlv-2".to_owned(), t1).expect("lease 2");
        assert_eq!(texts(&batch2.messages), ["third"]);

        // Pushing a fourth message while both leases are active leaves it pending.
        queue.push(from_a_unit("fourth"));

        // At t0 + 5s, only dlv-1 has expired (timeout = 5s).
        let expired = queue.expire_leases(t0 + Duration::from_secs(5), Duration::from_secs(5));
        assert_eq!(expired, vec!["dlv-1".to_owned()]);
        // dlv-1 messages are restored to the front ahead of "fourth".
        let next = queue
            .lease("dlv-3".to_owned(), t0 + Duration::from_secs(5))
            .expect("lease 3");
        assert_eq!(texts(&next.messages), ["first", "second", "fourth"]);

        // Acking dlv-2 is idempotent.
        assert!(queue.ack_lease("dlv-2"));
        assert!(!queue.ack_lease("dlv-2"));
        assert!(!queue.ack_lease("unknown"));

        // Restoring dlv-3 puts its messages back in original order.
        assert!(queue.restore_lease("dlv-3"));
        assert!(!queue.restore_lease("dlv-3"));
        assert_eq!(texts(&queue.collect()), ["first", "second", "fourth"]);
    }
}
