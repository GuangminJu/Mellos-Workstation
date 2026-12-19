//! Delivers Mellos messages to a live agent by typing them into its terminal, one at a time,
//! only while the terminal is quiet and has bracketed paste on. A fresh session first waits for
//! the BOSS's first keystroke, and messages between units wait while the emergency stop is on.

use std::collections::{BTreeMap, VecDeque};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use mellos_pty::input_injection::{TerminalInputState, encode_pasted_message};
use mellos_pty::protocol::PtyId;
use mellos_pty::session::{PtySession, PtySessionError};
use tokio::sync::broadcast::error::RecvError;
use tokio::sync::mpsc;

/// How long the terminal must show no output and receive no keystrokes before a message is
/// typed. Agent CLIs redraw a spinner while they work, so a quiet terminal is waiting for input.
const QUIET: Duration = Duration::from_millis(1500);
const POLL: Duration = Duration::from_millis(200);

/// One message queued for delivery into a hosted terminal.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct QueuedTerminalMessage {
    pub rendered: String,
    /// `true` for what the BOSS and Mellos itself say; `false` for a message from another unit,
    /// which waits while the emergency stop is on.
    pub passes_emergency_stop: bool,
}

/// Live delivery readiness snapshot for a hosted terminal mailbox.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct TerminalDeliveryStatus {
    pub awaiting_boss_key: bool,
    pub queued_messages: usize,
}

enum MailboxCommand {
    Enqueue(QueuedTerminalMessage),
    HoldUnitMessages(bool),
    ConfirmReady,
}

struct MailboxHandle {
    tx: mpsc::UnboundedSender<MailboxCommand>,
    status: Arc<Mutex<TerminalDeliveryStatus>>,
}

impl std::fmt::Debug for MailboxHandle {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MailboxHandle")
            .field(
                "status",
                &*self
                    .status
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner),
            )
            .finish_non_exhaustive()
    }
}

/// Queues of the live terminals, keyed by PTY.
#[derive(Debug, Default)]
pub(crate) struct TerminalMailboxes {
    handles: Mutex<BTreeMap<PtyId, MailboxHandle>>,
}

impl TerminalMailboxes {
    /// Starts the delivery task of a freshly spawned terminal, with `first` as its opening messages.
    /// `on_status_change` fires whenever `awaiting_boss_key` or `queued_messages` transitions.
    pub(crate) fn open(
        self: &Arc<Self>,
        session: Arc<PtySession>,
        awaits_boss_key: bool,
        emergency_stop_on: bool,
        first: Vec<QueuedTerminalMessage>,
        on_status_change: impl Fn(TerminalDeliveryStatus) + Send + Sync + 'static,
    ) {
        let (tx, rx) = mpsc::unbounded_channel();
        let initial_status = TerminalDeliveryStatus {
            awaiting_boss_key: awaits_boss_key,
            queued_messages: first.len(),
        };
        let status = Arc::new(Mutex::new(initial_status));
        if emergency_stop_on {
            tx.send(MailboxCommand::HoldUnitMessages(true))
                .expect("receiver is held below");
        }
        for message in first {
            tx.send(MailboxCommand::Enqueue(message))
                .expect("receiver is held below");
        }
        self.lock().insert(
            session.id().clone(),
            MailboxHandle {
                tx,
                status: Arc::clone(&status),
            },
        );
        tokio::spawn(deliver(
            Arc::clone(self),
            session,
            awaits_boss_key,
            status,
            Arc::new(on_status_change),
            rx,
        ));
    }

    /// Queues a message for `pty_id`; returns `false` when that terminal is gone.
    pub(crate) fn post(
        &self,
        pty_id: &PtyId,
        rendered: String,
        passes_emergency_stop: bool,
    ) -> bool {
        let guard = self.lock();
        let Some(handle) = guard.get(pty_id) else {
            return false;
        };
        if handle
            .tx
            .send(MailboxCommand::Enqueue(QueuedTerminalMessage {
                rendered,
                passes_emergency_stop,
            }))
            .is_ok()
        {
            let mut st = handle
                .status
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            st.queued_messages += 1;
            true
        } else {
            false
        }
    }

    /// Holds back (`held == true`) or releases the queued messages from other units.
    pub(crate) fn hold_unit_messages(&self, pty_id: &PtyId, held: bool) -> bool {
        self.lock().get(pty_id).is_some_and(|handle| {
            handle
                .tx
                .send(MailboxCommand::HoldUnitMessages(held))
                .is_ok()
        })
    }

    /// Marks a fresh terminal as ready without a keystroke in it.
    pub(crate) fn confirm_ready(&self, pty_id: &PtyId) -> Option<TerminalDeliveryStatus> {
        let guard = self.lock();
        let handle = guard.get(pty_id)?;
        let _ = handle.tx.send(MailboxCommand::ConfirmReady);
        let mut st = handle
            .status
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        st.awaiting_boss_key = false;
        Some(*st)
    }

    /// Returns the live delivery status for `pty_id` (or defaults when not active).
    #[must_use]
    pub(crate) fn status(&self, pty_id: &PtyId) -> TerminalDeliveryStatus {
        self.lock()
            .get(pty_id)
            .map(|handle| {
                *handle
                    .status
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
            })
            .unwrap_or_default()
    }

    fn close(&self, pty_id: &PtyId) {
        self.lock().remove(pty_id);
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, BTreeMap<PtyId, MailboxHandle>> {
        self.handles
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }
}

/// Removes and returns the next message that may be typed now.
fn pop_next_eligible(
    pending: &mut VecDeque<QueuedTerminalMessage>,
    unit_messages_held: bool,
) -> Option<(usize, QueuedTerminalMessage)> {
    let idx = if unit_messages_held {
        pending.iter().position(|msg| msg.passes_emergency_stop)?
    } else if pending.is_empty() {
        return None;
    } else {
        0
    };
    pending.remove(idx).map(|msg| (idx, msg))
}

fn sync_mailbox_status(
    status: &Mutex<TerminalDeliveryStatus>,
    on_change: &(dyn Fn(TerminalDeliveryStatus) + Send + Sync),
    awaiting_boss_key: bool,
    queued_messages: usize,
) {
    let next = TerminalDeliveryStatus {
        awaiting_boss_key,
        queued_messages,
    };
    let changed = {
        let mut guard = status
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if *guard == next {
            false
        } else {
            *guard = next;
            true
        }
    };
    if changed {
        on_change(next);
    }
}

async fn deliver(
    mailboxes: Arc<TerminalMailboxes>,
    session: Arc<PtySession>,
    mut awaits_boss_key: bool,
    status: Arc<Mutex<TerminalDeliveryStatus>>,
    on_status_change: Arc<dyn Fn(TerminalDeliveryStatus) + Send + Sync>,
    mut inbox: mpsc::UnboundedReceiver<MailboxCommand>,
) {
    let pty_id = session.id().clone();
    let mut subscription = session.subscribe();
    let mut exit = subscription.exit.clone();
    let mut state = TerminalInputState::new(Instant::now());
    state.observe_output(subscription.replay_bytes(), Instant::now());
    let mut pending: VecDeque<QueuedTerminalMessage> = VecDeque::new();
    let mut unit_messages_held = false;
    let mut tick = tokio::time::interval(POLL);

    loop {
        tokio::select! {
            chunk = subscription.live.recv() => match chunk {
                Ok(chunk) => state.observe_output(&chunk.bytes, Instant::now()),
                Err(RecvError::Lagged(_)) => {
                    subscription = session.subscribe();
                    state.observe_output(subscription.replay_bytes(), Instant::now());
                }
                Err(RecvError::Closed) => break,
            },
            cmd = inbox.recv() => match cmd {
                Some(MailboxCommand::Enqueue(message)) => {
                    pending.push_back(message);
                    sync_mailbox_status(&status, on_status_change.as_ref(), awaits_boss_key, pending.len());
                }
                Some(MailboxCommand::HoldUnitMessages(held)) => unit_messages_held = held,
                Some(MailboxCommand::ConfirmReady) => {
                    awaits_boss_key = false;
                    sync_mailbox_status(&status, on_status_change.as_ref(), awaits_boss_key, pending.len());
                }
                None => break,
            },
            changed = exit.changed() => {
                if changed.is_err() || exit.borrow().is_some() {
                    break;
                }
            }
            _ = tick.tick() => {
                let now = Instant::now();
                if let Some(input) = session.last_input_at() {
                    state.observe_input(input);
                }
                // Mellos types nothing while it waits, so typed input so far is the BOSS's.
                if awaits_boss_key && session.last_typed_at().is_some() {
                    awaits_boss_key = false;
                    sync_mailbox_status(&status, on_status_change.as_ref(), awaits_boss_key, pending.len());
                }
                if awaits_boss_key || !state.accepts_message(now, QUIET) {
                    continue;
                }
                let Some((idx, message)) = pop_next_eligible(&mut pending, unit_messages_held) else {
                    continue;
                };
                match session.write_input(encode_pasted_message(&message.rendered)) {
                    Ok(()) => {
                        state.observe_input(now);
                        sync_mailbox_status(&status, on_status_change.as_ref(), awaits_boss_key, pending.len());
                    }
                    Err(PtySessionError::WriteQueueFull) => {
                        pending.insert(idx.min(pending.len()), message);
                    }
                    Err(_) => break,
                }
            }
        }
    }

    mailboxes.close(&pty_id);
    while let Ok(cmd) = inbox.try_recv() {
        if let MailboxCommand::Enqueue(msg) = cmd {
            pending.push_back(msg);
        }
    }
    if !pending.is_empty() {
        eprintln!(
            "mellosd: terminal {pty_id} ended with {} undelivered message(s)",
            pending.len()
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn message(rendered: &str, passes_emergency_stop: bool) -> QueuedTerminalMessage {
        QueuedTerminalMessage {
            rendered: rendered.to_owned(),
            passes_emergency_stop,
        }
    }

    #[test]
    fn unit_messages_wait_while_held_and_keep_their_order() {
        let mut queue = VecDeque::from([
            message("from-superior", false),
            message("stop-notice", true),
            message("from-subordinate", false),
        ]);

        let (_, first) = pop_next_eligible(&mut queue, true).expect("the stop notice passes");
        assert_eq!(first.rendered, "stop-notice");
        assert!(pop_next_eligible(&mut queue, true).is_none());

        let (_, second) = pop_next_eligible(&mut queue, false).expect("released");
        let (_, third) = pop_next_eligible(&mut queue, false).expect("released");
        assert_eq!(second.rendered, "from-superior");
        assert_eq!(third.rendered, "from-subordinate");
    }
}
