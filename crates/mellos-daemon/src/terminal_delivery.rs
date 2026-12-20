//! The queues of messages for the live agents, and the delivery of a queue by typing: one
//! message at a time and in the order they came, as soon as the terminal has bracketed paste
//! on, so an agent that is working takes a message into the turn it is in. A session whose
//! program may open on a choice screen first waits for its start to be confirmed, and messages
//! between units wait while the emergency stop is on. An agent that is not reached by typing
//! has its queue delivered in `codex_delivery`.

use std::collections::{BTreeMap, VecDeque};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use mellos_core::data::identity::Sender;
use mellos_core::data::node::NodeId;
use mellos_pty::input_injection::{SUBMIT, TerminalInputState, encode_pasted_message};
use mellos_pty::protocol::PtyId;
use mellos_pty::session::{PtySession, PtySessionError};
use tokio::sync::broadcast::error::RecvError;
use tokio::sync::mpsc;
use tokio::task::JoinHandle;

const POLL: Duration = Duration::from_millis(200);
/// Enter is written once the program has drawn the paste and then drawn nothing for this
/// long. On Windows Codex receives a paste as single key presses and reads an Enter that
/// follows them within 120 ms, by its own clock, as a line break of the paste. Measured on a
/// 5000-character message: it draws the first few characters after 0.1 s, draws nothing for
/// the next 0.5 s while it takes the rest in, then draws the paste.
const PASTE_LANDED: Duration = Duration::from_millis(1500);
/// A program that is working redraws without pause, so its drawing never stops; it is given
/// this long to take the paste in.
const PASTE_LANDED_LATEST: Duration = Duration::from_secs(3);

/// One message queued for delivery into a hosted terminal.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct QueuedTerminalMessage {
    pub rendered: String,
    pub origin: MessageOrigin,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum MessageOrigin {
    Boss,
    Mellos,
    /// Another unit: waits while the emergency stop is on.
    Unit(NodeId),
}

impl From<&Sender> for MessageOrigin {
    fn from(sender: &Sender) -> Self {
        match sender {
            Sender::Boss { .. } => Self::Boss,
            Sender::Mellos => Self::Mellos,
            Sender::Superior(unit) | Sender::Subordinate(unit) | Sender::Peer(unit) => {
                Self::Unit(unit.clone())
            }
        }
    }
}

/// What the agent can be given at this moment.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Readiness {
    /// A message given now is read as one message.
    pub takes_message: bool,
    pub unit_messages_held: bool,
}

/// Live delivery readiness snapshot for a hosted terminal mailbox.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct TerminalDeliveryStatus {
    pub awaiting_boss_key: bool,
    pub queued_messages: usize,
}

pub(crate) enum MailboxCommand {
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
    /// The returned task ends when the terminal does, with the messages it never typed.
    pub(crate) fn open(
        self: &Arc<Self>,
        session: Arc<PtySession>,
        awaits_boss_key: bool,
        emergency_stop_on: bool,
        first: Vec<QueuedTerminalMessage>,
        on_status_change: impl Fn(TerminalDeliveryStatus) + Send + Sync + 'static,
    ) -> JoinHandle<Vec<QueuedTerminalMessage>> {
        let (rx, status) = self.register(session.id(), awaits_boss_key, emergency_stop_on, first);
        tokio::spawn(deliver(
            Arc::clone(self),
            session,
            awaits_boss_key,
            status,
            Arc::new(on_status_change),
            rx,
        ))
    }

    /// Makes the queue of the terminal `pty_id`, holding `first`; whoever delivers it reads
    /// the returned commands and keeps the returned status true.
    pub(crate) fn register(
        &self,
        pty_id: &PtyId,
        awaits_boss_key: bool,
        emergency_stop_on: bool,
        first: Vec<QueuedTerminalMessage>,
    ) -> (
        mpsc::UnboundedReceiver<MailboxCommand>,
        Arc<Mutex<TerminalDeliveryStatus>>,
    ) {
        let (tx, rx) = mpsc::unbounded_channel();
        let status = Arc::new(Mutex::new(TerminalDeliveryStatus {
            awaiting_boss_key: awaits_boss_key,
            queued_messages: first.len(),
        }));
        if emergency_stop_on {
            tx.send(MailboxCommand::HoldUnitMessages(true))
                .expect("receiver is returned below");
        }
        for message in first {
            tx.send(MailboxCommand::Enqueue(message))
                .expect("receiver is returned below");
        }
        self.lock().insert(
            pty_id.clone(),
            MailboxHandle {
                tx,
                status: Arc::clone(&status),
            },
        );
        (rx, status)
    }

    /// Queues a message for `pty_id`; returns `false` when that terminal is gone.
    pub(crate) fn post(&self, pty_id: &PtyId, rendered: String, origin: MessageOrigin) -> bool {
        let guard = self.lock();
        let Some(handle) = guard.get(pty_id) else {
            return false;
        };
        if handle
            .tx
            .send(MailboxCommand::Enqueue(QueuedTerminalMessage {
                rendered,
                origin,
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

    pub(crate) fn close(&self, pty_id: &PtyId) {
        self.lock().remove(pty_id);
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, BTreeMap<PtyId, MailboxHandle>> {
        self.handles
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }
}

/// Removes and returns the next message that may be given now: the oldest one, passing the
/// messages of other units while those are held.
pub(crate) fn pop_next_eligible(
    pending: &mut VecDeque<QueuedTerminalMessage>,
    ready: Readiness,
) -> Option<(usize, QueuedTerminalMessage)> {
    if !ready.takes_message {
        return None;
    }
    let idx = pending.iter().position(|message| {
        !(ready.unit_messages_held && matches!(message.origin, MessageOrigin::Unit(_)))
    })?;
    pending.remove(idx).map(|message| (idx, message))
}

pub(crate) fn sync_mailbox_status(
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
) -> Vec<QueuedTerminalMessage> {
    let pty_id = session.id().clone();
    let mut subscription = session.subscribe();
    let mut exit = subscription.exit.clone();
    let mut state = TerminalInputState::new(Instant::now());
    state.observe_output(subscription.replay_bytes(), Instant::now());
    let mut pending: VecDeque<QueuedTerminalMessage> = VecDeque::new();
    let mut unit_messages_held = false;
    // A message has been pasted and its Enter is still to be written.
    let mut awaits_submit: Option<Instant> = None;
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
                if awaits_boss_key {
                    continue;
                }
                if let Some(pasted_at) = awaits_submit {
                    let landed = state.drew_after(pasted_at)
                        && (state.accepts_message(now, PASTE_LANDED)
                            || now.duration_since(pasted_at) >= PASTE_LANDED_LATEST);
                    if !landed {
                        continue;
                    }
                    match session.write_input(SUBMIT.to_vec()) {
                        Ok(()) => {
                            awaits_submit = None;
                            state.observe_input(now);
                        }
                        Err(PtySessionError::WriteQueueFull) => {}
                        Err(_) => break,
                    }
                    continue;
                }
                let ready = Readiness {
                    takes_message: state.bracketed_paste(),
                    unit_messages_held,
                };
                let Some((idx, message)) = pop_next_eligible(&mut pending, ready) else {
                    continue;
                };
                match session.write_input(encode_pasted_message(&message.rendered)) {
                    Ok(()) => {
                        awaits_submit = Some(now);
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
    pending.into()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn message(rendered: &str, origin: MessageOrigin) -> QueuedTerminalMessage {
        QueuedTerminalMessage {
            rendered: rendered.to_owned(),
            origin,
        }
    }

    fn pop(queue: &mut VecDeque<QueuedTerminalMessage>, ready: Readiness) -> Option<String> {
        pop_next_eligible(queue, ready).map(|(_, message)| message.rendered)
    }

    const READY: Readiness = Readiness {
        takes_message: true,
        unit_messages_held: false,
    };

    fn from_unit(rendered: &str) -> QueuedTerminalMessage {
        message(rendered, MessageOrigin::Unit(NodeId::parse("sim").unwrap()))
    }

    #[test]
    fn unit_messages_wait_while_held_and_keep_their_order() {
        let mut queue = VecDeque::from([
            from_unit("from-superior"),
            message("stop-notice", MessageOrigin::Mellos),
            from_unit("from-subordinate"),
        ]);
        let held = Readiness {
            unit_messages_held: true,
            ..READY
        };

        assert_eq!(pop(&mut queue, held).as_deref(), Some("stop-notice"));
        assert_eq!(pop(&mut queue, held), None);
        assert_eq!(pop(&mut queue, READY).as_deref(), Some("from-superior"));
        assert_eq!(pop(&mut queue, READY).as_deref(), Some("from-subordinate"));
    }

    #[test]
    fn every_message_is_typed_in_arrival_order_once_the_terminal_takes_a_paste() {
        let mut queue = VecDeque::from([
            message("brief", MessageOrigin::Mellos),
            from_unit("from-subordinate"),
            message("boss", MessageOrigin::Boss),
        ]);
        let no_paste = Readiness {
            takes_message: false,
            ..READY
        };

        assert_eq!(pop(&mut queue, no_paste), None);
        assert_eq!(pop(&mut queue, READY).as_deref(), Some("brief"));
        assert_eq!(pop(&mut queue, READY).as_deref(), Some("from-subordinate"));
        assert_eq!(pop(&mut queue, READY).as_deref(), Some("boss"));
    }
}
