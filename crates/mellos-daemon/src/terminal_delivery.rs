//! Delivers Mellos messages to a live agent by typing them into its terminal, one at a time,
//! only while the terminal is quiet. The agent sees them exactly as if the BOSS had pasted
//! them, so no agent CLI needs any Mellos configuration.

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

/// Queues of the live terminals, keyed by PTY.
#[derive(Debug, Default)]
pub(crate) struct TerminalMailboxes {
    senders: Mutex<BTreeMap<PtyId, mpsc::UnboundedSender<String>>>,
}

impl TerminalMailboxes {
    /// Starts the delivery task of a freshly spawned terminal, with `first` as its first message.
    pub(crate) fn open(self: &Arc<Self>, session: Arc<PtySession>, first: Vec<String>) {
        let (tx, rx) = mpsc::unbounded_channel();
        for message in first {
            tx.send(message).expect("receiver is held below");
        }
        self.lock().insert(session.id().clone(), tx);
        tokio::spawn(deliver(Arc::clone(self), session, rx));
    }

    /// Queues `rendered` for the terminal `pty_id`; false when that terminal is gone.
    pub(crate) fn post(&self, pty_id: &PtyId, rendered: String) -> bool {
        self.lock()
            .get(pty_id)
            .is_some_and(|tx| tx.send(rendered).is_ok())
    }

    fn close(&self, pty_id: &PtyId) {
        self.lock().remove(pty_id);
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, BTreeMap<PtyId, mpsc::UnboundedSender<String>>> {
        self.senders
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }
}

async fn deliver(
    mailboxes: Arc<TerminalMailboxes>,
    session: Arc<PtySession>,
    mut inbox: mpsc::UnboundedReceiver<String>,
) {
    let pty_id = session.id().clone();
    let mut subscription = session.subscribe();
    let mut exit = subscription.exit.clone();
    let mut state = TerminalInputState::new(Instant::now());
    state.observe_output(subscription.replay_bytes(), Instant::now());
    let mut pending: VecDeque<String> = VecDeque::new();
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
            message = inbox.recv() => match message {
                Some(message) => pending.push_back(message),
                None => break,
            },
            changed = exit.changed() => {
                if changed.is_err() || exit.borrow().is_some() {
                    break;
                }
            }
            _ = tick.tick() => {
                let now = Instant::now();
                if let Some(typed) = session.last_input_at() {
                    state.observe_input(typed);
                }
                if pending.is_empty() || !state.accepts_message(now, QUIET) {
                    continue;
                }
                let message = pending.pop_front().expect("checked non-empty");
                match session.write_input(encode_pasted_message(&message)) {
                    Ok(()) => state.observe_input(now),
                    Err(PtySessionError::WriteQueueFull) => pending.push_front(message),
                    Err(_) => break,
                }
            }
        }
    }

    mailboxes.close(&pty_id);
    pending.extend(std::iter::from_fn(|| inbox.try_recv().ok()));
    if !pending.is_empty() {
        eprintln!(
            "mellosd: terminal {pty_id} ended with {} undelivered message(s)",
            pending.len()
        );
    }
}
