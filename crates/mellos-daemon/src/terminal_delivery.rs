//! Delivers Mellos messages to a live agent by typing them into its terminal, one at a time,
//! only while the terminal is quiet. Supports `BracketedPaste` for TUI CLIs (`agy`, `claude`,
//! `codex`) and `PlainLine` after startup grace for `generic` CLIs, plus per-PTY non-BOSS
//! pause gating for Soft-Pause and Emergency Brake.

use std::collections::{BTreeMap, VecDeque};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use mellos_pty::input_injection::{InputDeliveryMode, TerminalInputState};
use mellos_pty::protocol::PtyId;
use mellos_pty::session::{PtySession, PtySessionError};
use tokio::sync::broadcast::error::RecvError;
use tokio::sync::mpsc;

/// How long the terminal must show no output and receive no keystrokes before a message is
/// typed. Agent CLIs redraw a spinner while they work, so a quiet terminal is waiting for input.
const QUIET: Duration = Duration::from_millis(1500);
const POLL: Duration = Duration::from_millis(200);
pub(crate) const PLAIN_LINE_STARTUP_GRACE: Duration = Duration::from_millis(2000);

/// One message queued for delivery into a hosted terminal.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct QueuedTerminalMessage {
    pub rendered: String,
    /// `true` for BOSS messages and SYSTEM control/emergency notices (bypass Soft-Pause / Brake);
    /// `false` for MANAGER and PEER messages (held back while `paused_non_boss` is true).
    pub is_boss: bool,
}

enum MailboxCommand {
    Enqueue(QueuedTerminalMessage),
    SetPauseNonBoss(bool),
}

/// Queues of the live terminals, keyed by PTY.
#[derive(Debug, Default)]
pub(crate) struct TerminalMailboxes {
    senders: Mutex<BTreeMap<PtyId, mpsc::UnboundedSender<MailboxCommand>>>,
}

impl TerminalMailboxes {
    /// Starts the delivery task of a freshly spawned terminal, with `first` as its opening messages.
    pub(crate) fn open(
        self: &Arc<Self>,
        session: Arc<PtySession>,
        mode: InputDeliveryMode,
        initially_paused: bool,
        first: Vec<QueuedTerminalMessage>,
    ) {
        let (tx, rx) = mpsc::unbounded_channel();
        if initially_paused {
            tx.send(MailboxCommand::SetPauseNonBoss(true))
                .expect("receiver is held below");
        }
        for message in first {
            tx.send(MailboxCommand::Enqueue(message))
                .expect("receiver is held below");
        }
        self.lock().insert(session.id().clone(), tx);
        tokio::spawn(deliver(Arc::clone(self), session, mode, rx));
    }

    /// Queues a message for `pty_id`; returns `false` when that terminal is gone.
    pub(crate) fn post(&self, pty_id: &PtyId, rendered: String, is_boss: bool) -> bool {
        self.lock()
            .get(pty_id)
            .is_some_and(|tx| {
                tx.send(MailboxCommand::Enqueue(QueuedTerminalMessage {
                    rendered,
                    is_boss,
                }))
                .is_ok()
            })
    }

    /// Holds back (when `paused == true`) or releases (`paused == false`) queued non-BOSS
    /// (`MANAGER`/`PEER`) messages for `pty_id`. BOSS and SYSTEM notices always bypass pause.
    pub(crate) fn pause_non_boss(&self, pty_id: &PtyId, paused: bool) -> bool {
        self.lock()
            .get(pty_id)
            .is_some_and(|tx| tx.send(MailboxCommand::SetPauseNonBoss(paused)).is_ok())
    }

    fn close(&self, pty_id: &PtyId) {
        self.lock().remove(pty_id);
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, BTreeMap<PtyId, mpsc::UnboundedSender<MailboxCommand>>> {
        self.senders
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }
}

/// Selects the next eligible message from `pending` (respecting `paused_non_boss`), removing it.
fn pop_next_eligible(
    pending: &mut VecDeque<QueuedTerminalMessage>,
    paused_non_boss: bool,
) -> Option<(usize, QueuedTerminalMessage)> {
    let idx = if paused_non_boss {
        pending.iter().position(|msg| msg.is_boss)?
    } else if pending.is_empty() {
        return None;
    } else {
        0
    };
    pending.remove(idx).map(|msg| (idx, msg))
}

async fn deliver(
    mailboxes: Arc<TerminalMailboxes>,
    session: Arc<PtySession>,
    mode: InputDeliveryMode,
    mut inbox: mpsc::UnboundedReceiver<MailboxCommand>,
) {
    let pty_id = session.id().clone();
    let mut subscription = session.subscribe();
    let mut exit = subscription.exit.clone();
    let mut state = TerminalInputState::new(Instant::now());
    state.observe_output(subscription.replay_bytes(), Instant::now());
    let mut pending: VecDeque<QueuedTerminalMessage> = VecDeque::new();
    let mut paused_non_boss = false;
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
                Some(MailboxCommand::Enqueue(message)) => pending.push_back(message),
                Some(MailboxCommand::SetPauseNonBoss(paused)) => paused_non_boss = paused,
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
                if !state.accepts_message_with_mode(now, QUIET, mode) {
                    continue;
                }
                let Some((idx, message)) = pop_next_eligible(&mut pending, paused_non_boss) else {
                    continue;
                };
                let encoded = state.encode_message(&message.rendered, mode);
                match session.write_input(encoded) {
                    Ok(()) => state.observe_input(now),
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

    #[test]
    fn paused_mailbox_holds_non_boss_while_delivering_boss_and_releases_on_unpause() {
        let mut queue = VecDeque::from([
            QueuedTerminalMessage {
                rendered: "peer-1".to_owned(),
                is_boss: false,
            },
            QueuedTerminalMessage {
                rendered: "boss-halt".to_owned(),
                is_boss: true,
            },
            QueuedTerminalMessage {
                rendered: "mgr-2".to_owned(),
                is_boss: false,
            },
        ]);

        // While paused, only BOSS/SYSTEM messages pop; non-BOSS stay queued in FIFO order.
        let (_, first) = pop_next_eligible(&mut queue, true).expect("boss message delivered");
        assert_eq!(first.rendered, "boss-halt");
        assert!(pop_next_eligible(&mut queue, true).is_none());
        assert_eq!(queue.len(), 2);

        // Once unpaused, held non-BOSS messages drain in original order.
        let (_, second) = pop_next_eligible(&mut queue, false).expect("peer-1 released");
        let (_, third) = pop_next_eligible(&mut queue, false).expect("mgr-2 released");
        assert_eq!(second.rendered, "peer-1");
        assert_eq!(third.rendered, "mgr-2");
        assert!(queue.is_empty());
    }
}
