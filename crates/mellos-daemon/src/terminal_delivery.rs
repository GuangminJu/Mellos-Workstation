//! The queues of messages for the live agents, and the delivery of a queue to an agent in a
//! terminal: the messages wait until the agent collects them with `mellos inbox`, and Mellos
//! types only one fixed line that tells the agent to do so, as soon as the terminal has
//! bracketed paste on. So what others wrote never passes through the terminal's input line,
//! where it would mix with what the BOSS types and depend on how the program takes a long
//! paste. A session whose program may open on a choice screen first waits for its start to be
//! confirmed, and messages between units wait while the emergency stop is on. A Claude Code
//! session reports an inbox of its own when it starts; from then on that one line goes into
//! the inbox and nothing is typed. An agent that has another way in has its queue delivered in
//! `codex_delivery`.

use std::collections::{BTreeMap, VecDeque};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use mellos_core::data::identity::Sender;
use mellos_core::data::node::NodeId;
use mellos_core::data::runtime::ProgramActivity;
use mellos_pty::input_injection::{SUBMIT, TerminalInputState, encode_pasted_message};
use mellos_pty::program_status::ProgramState;
use mellos_pty::protocol::PtyId;
use mellos_pty::session::{PtySession, PtySessionError};
use tokio::sync::broadcast::error::RecvError;
use tokio::sync::{mpsc, oneshot};
use tokio::task::JoinHandle;

use crate::claude_inbox::ClaudeInbox;

/// What Mellos types to an agent for which messages wait. It says everything the agent needs,
/// because an agent whose brief is among those messages has not read the brief yet.
const COLLECT_CALL: &str = "[MELLOS] Messages are waiting for you. Run `mellos inbox` in your shell now and act on what it prints.";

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

/// Live delivery readiness snapshot for a hosted terminal mailbox.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct TerminalDeliveryStatus {
    pub awaiting_boss_key: bool,
    pub queued_messages: usize,
    /// `None` until the program has said what it is doing.
    pub activity: Option<ProgramActivity>,
}

pub(crate) enum MailboxCommand {
    Enqueue(QueuedTerminalMessage),
    HoldUnitMessages(bool),
    ConfirmReady,
    /// The agent asks for the messages that wait for it.
    Collect(oneshot::Sender<Vec<QueuedTerminalMessage>>),
    /// The agent's program has started and takes messages here from now on.
    ProgramInbox(ClaudeInbox),
    /// The agent's program says what it is doing.
    ProgramActivity(ProgramActivity),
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
            activity: None,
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

    /// Says where the program in `pty_id` takes messages; `false` when that terminal is gone.
    pub(crate) fn program_inbox_opened(&self, pty_id: &PtyId, inbox: ClaudeInbox) -> bool {
        self.lock()
            .get(pty_id)
            .is_some_and(|handle| handle.tx.send(MailboxCommand::ProgramInbox(inbox)).is_ok())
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

    /// Asks for the messages that wait for the agent in `pty_id`, which are then its own;
    /// `None` when that terminal is gone.
    pub(crate) fn collect(
        &self,
        pty_id: &PtyId,
    ) -> Option<oneshot::Receiver<Vec<QueuedTerminalMessage>>> {
        let (reply, collected) = oneshot::channel();
        self.lock()
            .get(pty_id)?
            .tx
            .send(MailboxCommand::Collect(reply))
            .ok()
            .map(|()| collected)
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

fn may_be_given(message: &QueuedTerminalMessage, unit_messages_held: bool) -> bool {
    !(unit_messages_held && matches!(message.origin, MessageOrigin::Unit(_)))
}

/// Removes and returns the next message that may be given now: the oldest one, passing the
/// messages of other units while those are held.
pub(crate) fn pop_next_eligible(
    pending: &mut VecDeque<QueuedTerminalMessage>,
    unit_messages_held: bool,
) -> Option<(usize, QueuedTerminalMessage)> {
    let idx = pending
        .iter()
        .position(|message| may_be_given(message, unit_messages_held))?;
    pending.remove(idx).map(|message| (idx, message))
}

/// The messages that wait for one agent in a terminal, and whether the agent has been told
/// to collect them.
#[derive(Default)]
struct WaitingMessages {
    pending: VecDeque<QueuedTerminalMessage>,
    unit_messages_held: bool,
    /// Set from the call to collect until the agent next collects: one call covers every
    /// message that arrives in between.
    told_to_collect: bool,
}

impl WaitingMessages {
    fn call_due(&self) -> bool {
        !self.told_to_collect
            && self
                .pending
                .iter()
                .any(|message| may_be_given(message, self.unit_messages_held))
    }

    /// Removes and returns every message that may be given now, oldest first.
    fn collect(&mut self) -> Vec<QueuedTerminalMessage> {
        self.told_to_collect = false;
        let held = self.unit_messages_held;
        let (given, kept): (Vec<_>, Vec<_>) = std::mem::take(&mut self.pending)
            .into_iter()
            .partition(|message| may_be_given(message, held));
        self.pending = kept.into();
        given
    }

    /// Puts back, in front, messages that were collected and reached no one.
    fn put_back(&mut self, unread: Vec<QueuedTerminalMessage>) {
        self.pending = unread
            .into_iter()
            .chain(std::mem::take(&mut self.pending))
            .collect();
    }
}

/// How the call to collect reaches the agent: into its program's own inbox once that is
/// known, and typed into the terminal otherwise.
#[derive(Default)]
struct CollectCall {
    /// The call has been pasted and its Enter is still to be written.
    awaits_submit: Option<Instant>,
    program_inbox: Option<ClaudeInbox>,
}

impl CollectCall {
    /// Takes the next step of giving the call when one is due. Fails when the terminal is gone.
    async fn give(
        &mut self,
        session: &PtySession,
        state: &mut TerminalInputState,
        waiting: &mut WaitingMessages,
        now: Instant,
    ) -> Result<(), PtySessionError> {
        if let Some(pasted_at) = self.awaits_submit {
            let landed = state.drew_after(pasted_at)
                && (state.accepts_message(now, PASTE_LANDED)
                    || now.duration_since(pasted_at) >= PASTE_LANDED_LATEST);
            if landed && written(session.write_input(SUBMIT.to_vec()))? {
                self.awaits_submit = None;
                state.observe_input(now);
            }
            return Ok(());
        }
        if !waiting.call_due() {
            return Ok(());
        }
        if let Some(opened) = &self.program_inbox {
            match opened.post(COLLECT_CALL).await {
                Ok(()) => waiting.told_to_collect = true,
                // The inbox ends with the program that opened it, and a program that starts
                // in its place reports its own; until then the line is typed.
                Err(err) => {
                    eprintln!(
                        "mellosd: {} inbox of its program is gone: {err}",
                        session.id()
                    );
                    self.program_inbox = None;
                }
            }
            return Ok(());
        }
        if state.takes_typed_message()
            && written(session.write_input(encode_pasted_message(COLLECT_CALL)))?
        {
            waiting.told_to_collect = true;
            self.awaits_submit = Some(now);
            state.observe_input(now);
        }
        Ok(())
    }
}

/// Whether the terminal took the input; a full queue takes it on a later try.
fn written(result: Result<(), PtySessionError>) -> Result<bool, PtySessionError> {
    match result {
        Ok(()) => Ok(true),
        Err(PtySessionError::WriteQueueFull) => Ok(false),
        Err(gone) => Err(gone),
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
    let sync_reported = |state: &TerminalInputState| {
        if let Some(reported) = state.program_state() {
            sync_program_activity(
                &status,
                on_status_change.as_ref(),
                reported_activity(reported),
            );
        }
    };
    sync_reported(&state);
    let mut waiting = WaitingMessages::default();
    let mut call = CollectCall::default();
    let mut tick = tokio::time::interval(POLL);

    loop {
        tokio::select! {
            chunk = subscription.live.recv() => match chunk {
                Ok(chunk) => {
                    state.observe_output(&chunk.bytes, Instant::now());
                    sync_reported(&state);
                }
                Err(RecvError::Lagged(_)) => {
                    subscription = session.subscribe();
                    state.observe_output(subscription.replay_bytes(), Instant::now());
                    sync_reported(&state);
                }
                Err(RecvError::Closed) => break,
            },
            cmd = inbox.recv() => match cmd {
                Some(cmd) => {
                    match cmd {
                        MailboxCommand::Enqueue(message) => waiting.pending.push_back(message),
                        MailboxCommand::HoldUnitMessages(held) => waiting.unit_messages_held = held,
                        MailboxCommand::ConfirmReady => awaits_boss_key = false,
                        // A program that reports its inbox is past its start-up screens.
                        MailboxCommand::ProgramInbox(opened) => {
                            call.program_inbox = Some(opened);
                            awaits_boss_key = false;
                        }
                        MailboxCommand::ProgramActivity(activity) => {
                            sync_program_activity(&status, on_status_change.as_ref(), activity);
                        }
                        MailboxCommand::Collect(reply) => {
                            if let Err(unread) = reply.send(waiting.collect()) {
                                waiting.put_back(unread);
                            }
                        }
                    }
                    sync_mailbox_status(&status, on_status_change.as_ref(), awaits_boss_key, waiting.pending.len());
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
                    sync_mailbox_status(&status, on_status_change.as_ref(), awaits_boss_key, waiting.pending.len());
                }
                if awaits_boss_key {
                    continue;
                }
                if call.give(&session, &mut state, &mut waiting, now).await.is_err() {
                    break;
                }
            }
        }
    }

    mailboxes.close(&pty_id);
    while let Ok(cmd) = inbox.try_recv() {
        if let MailboxCommand::Enqueue(msg) = cmd {
            waiting.pending.push_back(msg);
        }
    }
    waiting.pending.into()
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

    fn from_unit(rendered: &str) -> QueuedTerminalMessage {
        message(rendered, MessageOrigin::Unit(NodeId::parse("sim").unwrap()))
    }

    fn texts(messages: &[QueuedTerminalMessage]) -> Vec<&str> {
        messages
            .iter()
            .map(|message| message.rendered.as_str())
            .collect()
    }

    #[test]
    fn unit_messages_wait_while_held_and_keep_their_order() {
        let mut queue = VecDeque::from([
            from_unit("from-superior"),
            message("stop-notice", MessageOrigin::Mellos),
            from_unit("from-subordinate"),
        ]);
        let pop = |queue: &mut VecDeque<_>, held| {
            pop_next_eligible(queue, held).map(|(_, message)| message.rendered)
        };

        assert_eq!(pop(&mut queue, true).as_deref(), Some("stop-notice"));
        assert_eq!(pop(&mut queue, true), None);
        assert_eq!(pop(&mut queue, false).as_deref(), Some("from-superior"));
        assert_eq!(pop(&mut queue, false).as_deref(), Some("from-subordinate"));
    }

    #[test]
    fn an_agent_collects_everything_that_waits_for_it_except_what_is_held() {
        let mut waiting = WaitingMessages {
            pending: VecDeque::from([
                message("brief", MessageOrigin::Mellos),
                from_unit("from-subordinate"),
                message("boss", MessageOrigin::Boss),
            ]),
            unit_messages_held: true,
            told_to_collect: false,
        };

        assert_eq!(texts(&waiting.collect()), ["brief", "boss"]);
        assert!(!waiting.call_due());
        waiting.unit_messages_held = false;
        assert!(waiting.call_due());
        assert_eq!(texts(&waiting.collect()), ["from-subordinate"]);
        assert!(waiting.pending.is_empty());
    }

    #[test]
    fn one_call_to_collect_covers_what_arrives_until_the_agent_collects() {
        let mut waiting = WaitingMessages::default();
        assert!(!waiting.call_due());

        waiting.pending.push_back(from_unit("first"));
        assert!(waiting.call_due());
        waiting.told_to_collect = true;
        waiting.pending.push_back(from_unit("second"));
        assert!(!waiting.call_due());

        assert_eq!(texts(&waiting.collect()), ["first", "second"]);
        waiting.pending.push_back(from_unit("third"));
        assert!(waiting.call_due());
    }

    #[test]
    fn collected_messages_that_reached_no_one_are_first_again() {
        let mut waiting = WaitingMessages::default();
        waiting.pending.push_back(from_unit("first"));
        let collected = waiting.collect();
        waiting.pending.push_back(from_unit("second"));
        waiting.put_back(collected);

        assert_eq!(texts(&waiting.collect()), ["first", "second"]);
    }
}
