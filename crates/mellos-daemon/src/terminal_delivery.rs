//! The mailboxes of the live agents, and the delivery task of an agent in a terminal: its
//! messages wait until the agent collects them with `mellos inbox`, and Mellos only calls it to
//! do so (`collect_call`). So what others wrote never passes through the terminal's input line,
//! where it would mix with what the BOSS types and depend on how the program takes a long
//! paste. A session whose program may open on a choice screen first waits for its start to be
//! confirmed. An agent that has another way in has its mailbox delivered in `codex_delivery`.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use mellos_adapters::adapter::CallPath;
use mellos_core::data::runtime::ProgramActivity;
use mellos_pty::input_injection::TerminalInputState;
use mellos_pty::program_status::ProgramState;
use mellos_pty::protocol::PtyId;
use mellos_pty::session::{PtySession, PtySessionError};
use tokio::sync::broadcast::error::RecvError;
use tokio::sync::{OwnedMutexGuard, mpsc, oneshot};

use crate::collect_call::CollectCall;
use crate::waiting_messages::{QueuedMessage, TurnNews, WaitingMessages};

const POLL: Duration = Duration::from_millis(200);
/// A program that starts alone is over its start after 0.6 s (measured with `agy` 1.6.2). One
/// that takes this long waits for a person, as `agy` does when nobody is signed in.
const START_LATEST: Duration = Duration::from_secs(10);

/// A terminal whose agent has just been started.
pub(crate) struct StartedTerminal {
    pub session: Arc<PtySession>,
    pub call_path: CallPath,
    /// The program may show a start-up screen, so nothing is typed before its start is confirmed.
    pub awaits_boss_key: bool,
    /// Kept until the program is over its start, for one that must start alone.
    pub start_turn: Option<OwnedMutexGuard<()>>,
    pub first: Option<QueuedMessage>,
}

/// Live delivery readiness snapshot for a hosted terminal mailbox.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct TerminalDeliveryStatus {
    pub awaiting_boss_key: bool,
    pub queued_messages: usize,
    /// `None` until the program has said what it is doing.
    pub activity: Option<ProgramActivity>,
}

pub(crate) enum MailboxCommand {
    Enqueue(QueuedMessage),
    EmergencyStop(bool),
    ConfirmReady,
    /// The agent asks for the messages that wait for it.
    Collect(oneshot::Sender<Vec<QueuedMessage>>),
    /// The agent's program has a command waiting that calls the agent when it is answered.
    Wait(TurnNews, oneshot::Sender<()>),
    /// The agent's program says what it is doing.
    ProgramActivity(ProgramActivity),
    /// A person broke the turn off.
    TurnInterrupted,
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
    /// Starts the delivery task of a freshly spawned terminal; it ends when the terminal does.
    /// `on_status_change` fires whenever the mailbox's status is another.
    pub(crate) fn open(
        self: &Arc<Self>,
        started: StartedTerminal,
        on_status_change: impl Fn(TerminalDeliveryStatus) + Send + Sync + 'static,
    ) {
        let (rx, status) = self.register(started.session.id(), started.awaits_boss_key);
        tokio::spawn(deliver(
            Arc::clone(self),
            started,
            status,
            Arc::new(on_status_change),
            rx,
        ));
    }

    /// Makes the mailbox of the terminal `pty_id`; whoever delivers it reads the returned
    /// commands and keeps the returned status true.
    pub(crate) fn register(
        &self,
        pty_id: &PtyId,
        awaits_boss_key: bool,
    ) -> (
        mpsc::UnboundedReceiver<MailboxCommand>,
        Arc<Mutex<TerminalDeliveryStatus>>,
    ) {
        let (tx, rx) = mpsc::unbounded_channel();
        let status = Arc::new(Mutex::new(TerminalDeliveryStatus {
            awaiting_boss_key: awaits_boss_key,
            ..TerminalDeliveryStatus::default()
        }));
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
    ///
    /// Does not mutate `status` directly: the delivery task is the sole writer of
    /// `queued_messages`, so `sync_mailbox_status` detects the increment and fires
    /// `on_status_change`.
    pub(crate) fn post(&self, pty_id: &PtyId, message: QueuedMessage) -> bool {
        self.lock()
            .get(pty_id)
            .is_some_and(|handle| handle.tx.send(MailboxCommand::Enqueue(message)).is_ok())
    }

    /// Keeps the messages that would set the agent working from it while the stop is `on`.
    pub(crate) fn emergency_stop(&self, pty_id: &PtyId, on: bool) -> bool {
        self.lock()
            .get(pty_id)
            .is_some_and(|handle| handle.tx.send(MailboxCommand::EmergencyStop(on)).is_ok())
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

    /// Has the program in `pty_id` told when messages wait for its agent: the receiver gets its
    /// answer then, and an error when a newer command waits instead or the terminal ends.
    /// `None` when that terminal is gone.
    pub(crate) fn wait_for_call(
        &self,
        pty_id: &PtyId,
        news: TurnNews,
    ) -> Option<oneshot::Receiver<()>> {
        let (reply, called) = oneshot::channel();
        self.lock()
            .get(pty_id)?
            .tx
            .send(MailboxCommand::Wait(news, reply))
            .ok()
            .map(|()| called)
    }

    /// Says what the program in `pty_id` is doing; `false` when that terminal is gone.
    pub(crate) fn program_activity_reported(
        &self,
        pty_id: &PtyId,
        activity: ProgramActivity,
    ) -> bool {
        self.lock().get(pty_id).is_some_and(|handle| {
            handle
                .tx
                .send(MailboxCommand::ProgramActivity(activity))
                .is_ok()
        })
    }

    /// Says that a person broke off the turn in `pty_id`.
    pub(crate) fn turn_interrupted(&self, pty_id: &PtyId) {
        if let Some(handle) = self.lock().get(pty_id) {
            let _ = handle.tx.send(MailboxCommand::TurnInterrupted);
        }
    }

    /// Asks for the messages that wait for the agent in `pty_id`, which are then its own;
    /// `None` when that terminal is gone.
    pub(crate) fn collect(&self, pty_id: &PtyId) -> Option<oneshot::Receiver<Vec<QueuedMessage>>> {
        let (reply, collected) = oneshot::channel();
        self.lock()
            .get(pty_id)?
            .tx
            .send(MailboxCommand::Collect(reply))
            .ok()
            .map(|()| collected)
    }

    /// Returns the live delivery status for `pty_id`, or `None` when that mailbox is not active.
    #[must_use]
    pub(crate) fn live_status(&self, pty_id: &PtyId) -> Option<TerminalDeliveryStatus> {
        self.lock().get(pty_id).map(|handle| {
            *handle
                .status
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
        })
    }

    /// Returns the live delivery status for `pty_id` (or defaults when not active).
    #[must_use]
    pub(crate) fn status(&self, pty_id: &PtyId) -> TerminalDeliveryStatus {
        self.live_status(pty_id).unwrap_or_default()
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

pub(crate) fn sync_mailbox_status(
    status: &Mutex<TerminalDeliveryStatus>,
    on_change: &(dyn Fn(TerminalDeliveryStatus) + Send + Sync),
    awaiting_boss_key: bool,
    queued_messages: usize,
) {
    update_status(status, on_change, |current| TerminalDeliveryStatus {
        awaiting_boss_key,
        queued_messages,
        ..current
    });
}

pub(crate) fn sync_program_activity(
    status: &Mutex<TerminalDeliveryStatus>,
    on_change: &(dyn Fn(TerminalDeliveryStatus) + Send + Sync),
    activity: ProgramActivity,
) {
    update_status(status, on_change, |current| TerminalDeliveryStatus {
        activity: Some(activity),
        ..current
    });
}

fn update_status(
    status: &Mutex<TerminalDeliveryStatus>,
    on_change: &(dyn Fn(TerminalDeliveryStatus) + Send + Sync),
    next: impl FnOnce(TerminalDeliveryStatus) -> TerminalDeliveryStatus,
) {
    let changed = {
        let mut guard = status
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let next = next(*guard);
        (*guard != next).then(|| {
            *guard = next;
            next
        })
    };
    if let Some(next) = changed {
        on_change(next);
    }
}

/// What a status report in the terminal's output says of the program.
const fn reported_activity(state: ProgramState) -> ProgramActivity {
    match state {
        ProgramState::Idle | ProgramState::Done => ProgramActivity::AtInput,
        ProgramState::Working => ProgramActivity::Working,
        ProgramState::Blocked => ProgramActivity::Blocked,
        ProgramState::Error => ProgramActivity::Failed,
    }
}

/// Delivers one terminal's mailbox until the terminal ends.
struct Delivery {
    session: Arc<PtySession>,
    state: TerminalInputState,
    waiting: WaitingMessages,
    call: CollectCall,
    awaits_boss_key: bool,
    start_turn: Option<OwnedMutexGuard<()>>,
    status: Arc<Mutex<TerminalDeliveryStatus>>,
    on_status_change: Arc<dyn Fn(TerminalDeliveryStatus) + Send + Sync>,
}

impl Delivery {
    fn observe_output(&mut self, bytes: &[u8]) {
        let was = self.state.program_state();
        self.state.observe_output(bytes, Instant::now());
        self.call.observe_output(bytes, self.session.dimensions());
        let Some(reported) = self.state.program_state() else {
            return;
        };
        if reported != ProgramState::Blocked {
            self.start_turn = None;
        }
        // A turn that ended with the call unread may have been interrupted, so only a new
        // message makes another call.
        if was == Some(ProgramState::Working)
            && matches!(
                reported,
                ProgramState::Idle | ProgramState::Done | ProgramState::Error
            )
        {
            self.waiting.observe_turn(TurnNews::BrokenOff);
        }
        sync_program_activity(
            &self.status,
            self.on_status_change.as_ref(),
            reported_activity(reported),
        );
    }

    fn obey(&mut self, command: MailboxCommand) {
        match command {
            MailboxCommand::Enqueue(message) => self.waiting.push(message),
            MailboxCommand::EmergencyStop(on) => self.waiting.emergency_stop(on),
            MailboxCommand::ConfirmReady => self.awaits_boss_key = false,
            // A program that runs its own commands is past its start-up screens.
            MailboxCommand::Wait(news, waiter) => {
                self.waiting.observe_turn(news);
                self.call.take_waiter(waiter);
                self.awaits_boss_key = false;
            }
            MailboxCommand::ProgramActivity(activity) => {
                sync_program_activity(&self.status, self.on_status_change.as_ref(), activity);
            }
            MailboxCommand::TurnInterrupted => self.waiting.observe_turn(TurnNews::Interrupted),
            MailboxCommand::Collect(reply) => {
                if let Err(unread) = reply.send(self.waiting.collect()) {
                    for (place, message) in unread.into_iter().enumerate() {
                        self.waiting.put_back(place, message);
                    }
                }
            }
        }
        self.sync_mailbox();
    }

    fn sync_mailbox(&self) {
        sync_mailbox_status(
            &self.status,
            self.on_status_change.as_ref(),
            self.awaits_boss_key,
            self.waiting.len(),
        );
    }

    /// Fails when the terminal is gone.
    fn step(&mut self) -> Result<(), PtySessionError> {
        if let Some(input) = self.session.last_input_at() {
            self.state.observe_input(input);
        }
        // Mellos types nothing while it waits, so typed input so far is the BOSS's.
        if self.awaits_boss_key && self.session.last_typed_at().is_some() {
            self.awaits_boss_key = false;
            self.sync_mailbox();
        }
        if self.awaits_boss_key {
            return Ok(());
        }
        self.call.give(
            &self.session,
            &mut self.state,
            &mut self.waiting,
            Instant::now(),
        )
    }
}

async fn deliver(
    mailboxes: Arc<TerminalMailboxes>,
    started: StartedTerminal,
    status: Arc<Mutex<TerminalDeliveryStatus>>,
    on_status_change: Arc<dyn Fn(TerminalDeliveryStatus) + Send + Sync>,
    mut inbox: mpsc::UnboundedReceiver<MailboxCommand>,
) {
    let session = started.session;
    let started_at = Instant::now();
    let mut subscription = session.subscribe();
    let mut exit = subscription.exit.clone();
    let mut delivery = Delivery {
        session: Arc::clone(&session),
        state: TerminalInputState::new(started_at),
        waiting: WaitingMessages::default(),
        call: CollectCall::by(started.call_path, session.dimensions()),
        awaits_boss_key: started.awaits_boss_key,
        start_turn: started.start_turn,
        status,
        on_status_change,
    };
    if let Some(first) = started.first {
        delivery.obey(MailboxCommand::Enqueue(first));
    }
    delivery.observe_output(subscription.replay_bytes());
    let mut tick = tokio::time::interval(POLL);

    loop {
        tokio::select! {
            chunk = subscription.live.recv() => match chunk {
                Ok(chunk) => delivery.observe_output(&chunk.bytes),
                Err(RecvError::Lagged(_)) => {
                    subscription = session.subscribe();
                    delivery.observe_output(subscription.replay_bytes());
                }
                Err(RecvError::Closed) => break,
            },
            command = inbox.recv() => match command {
                Some(command) => delivery.obey(command),
                None => break,
            },
            changed = exit.changed() => {
                if changed.is_err() || exit.borrow().is_some() {
                    break;
                }
            }
            _ = tick.tick() => {
                if started_at.elapsed() >= START_LATEST {
                    delivery.start_turn = None;
                }
                if delivery.step().is_err() {
                    break;
                }
            }
        }
    }
    mailboxes.close(session.id());
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn posting_a_message_fires_on_status_change_when_delivery_processes_it() {
        let mailboxes = Arc::new(TerminalMailboxes::default());
        let pty_id = PtyId::next_generated();
        let (mut rx, status) = mailboxes.register(&pty_id, false);

        let (notify_tx, mut notify_rx) = mpsc::unbounded_channel();
        let on_change = move |next: TerminalDeliveryStatus| {
            let _ = notify_tx.send(next);
        };

        assert!(mailboxes.post(
            &pty_id,
            QueuedMessage {
                stored: None,
                waits_out_stop: true,
                rendered: "hello".to_owned(),
            }
        ));
        // Before the delivery task processes Enqueue, post() must not have pre-mutated status.
        assert_eq!(mailboxes.status(&pty_id).queued_messages, 0);

        let mut waiting = WaitingMessages::default();
        match rx.recv().await {
            Some(MailboxCommand::Enqueue(msg)) => {
                waiting.push(msg);
                sync_mailbox_status(&status, &on_change, false, waiting.len());
            }
            _ => panic!("expected Enqueue command"),
        }

        let updated = notify_rx.try_recv().expect("on_status_change must fire");
        assert_eq!(updated.queued_messages, 1);
        assert_eq!(mailboxes.status(&pty_id).queued_messages, 1);
    }
}
