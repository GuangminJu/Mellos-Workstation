//! The mailboxes of the live agents, and the delivery task of an agent in a terminal: its
//! messages wait until the agent collects them with `mellos inbox` (or via session hooks), and
//! Mellos only calls it to do so (`collect_call`). So what others wrote never passes through the
//! terminal's input line, where it would mix with what the BOSS types and depend on how the
//! program takes a long paste. A session whose program may open on a choice screen first waits
//! for its start to be confirmed. An agent that has another way in has its mailbox delivered in
//! `codex_delivery`.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use mellos_adapters::adapter::CallPath;
use mellos_adapters::agy::HOOK_TIMEOUT_SECONDS;
use mellos_core::data::runtime::ProgramActivity;
use mellos_pty::input_injection::TerminalInputState;
use mellos_pty::program_status::{ProgramState, ProgramStatus, ProgramStatusEvent};
use mellos_pty::protocol::PtyId;
use mellos_pty::session::{PtySession, PtySessionError};
use mellos_store::inbox::InboxSeq;
use tokio::sync::broadcast::error::RecvError;
use tokio::sync::{OwnedMutexGuard, mpsc, oneshot};

use crate::collect_call::CollectCall;
use crate::id_gen::generate_prefixed_id;
use crate::program_activity_fusion::{OutOfBandSource, ProgramActivityFusion};
use crate::waiting_messages::{LeasedBatch, QueuedMessage, TurnNews, WaitingMessages};

const POLL: Duration = Duration::from_millis(200);
/// A program that starts alone is over its start after 0.6 s (measured with `agy` 1.6.2). One
/// that takes this long waits for a person, as `agy` does when nobody is signed in.
const START_LATEST: Duration = Duration::from_secs(10);
/// Caps consecutive `Stop` hook forced continuations within one turn to prevent infinite loops.
const MAX_STOP_CONTINUATIONS: u8 = 3;
/// Unacknowledged inbox leases expire after this duration, matching `agy`'s hook timeout.
const LEASE_TIMEOUT: Duration = Duration::from_secs(HOOK_TIMEOUT_SECONDS);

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
    /// True after a person interrupted a turn (e.g. Claude `Interrupt`) and no new turn has begun.
    pub interrupted: bool,
}

/// Which `agy` hook lifecycle event is calling into the terminal's mailbox.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum AgyHookKind {
    PreInvocation,
    Stop,
}

/// Result of leasing deliverable messages from a terminal's mailbox.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct LeasedDelivery {
    pub delivery_id: Option<String>,
    pub messages: Vec<QueuedMessage>,
}

impl LeasedDelivery {
    #[must_use]
    pub(crate) const fn empty() -> Self {
        Self {
            delivery_id: None,
            messages: Vec::new(),
        }
    }
}

impl From<Option<LeasedBatch>> for LeasedDelivery {
    fn from(batch: Option<LeasedBatch>) -> Self {
        match batch {
            Some(batch) => Self {
                delivery_id: Some(batch.delivery_id),
                messages: batch.messages,
            },
            None => Self::empty(),
        }
    }
}

pub(crate) enum MailboxCommand {
    Enqueue(QueuedMessage),
    EmergencyStop(bool),
    ConfirmReady,
    /// The agent asks for the messages that wait for it (leased until `inbox_ack`).
    Collect(oneshot::Sender<LeasedDelivery>),
    /// Inspects the stored `InboxSeq` rows for an active lease without clearing it.
    PeekLease {
        delivery_id: String,
        reply: oneshot::Sender<Option<Vec<InboxSeq>>>,
    },
    /// Clears an active lease once the client acknowledged receipt and SQLite rows were removed.
    AckLease {
        delivery_id: String,
        reply: oneshot::Sender<bool>,
    },
    /// Restores an active lease's messages to the front of the queue (e.g. on storage error).
    RestoreLease {
        delivery_id: String,
        reply: oneshot::Sender<bool>,
    },
    /// The agent's program has a command waiting that calls the agent when it is answered.
    Wait(TurnNews, oneshot::Sender<()>),
    /// The agent's program reports what it is doing out-of-band (Claude hooks or `agy` `title`).
    ProgramActivity {
        source: OutOfBandSource,
        activity: ProgramActivity,
        interrupted: bool,
    },
    /// `agy`'s `PreInvocation` or `Stop` hook updates state and atomically leases deliverable
    /// messages when appropriate.
    AgyHook {
        event: AgyHookKind,
        termination_reason: Option<String>,
        continuation_active: Option<bool>,
        reply: oneshot::Sender<LeasedDelivery>,
    },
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
        self.open_with_lease_timeout(started, LEASE_TIMEOUT, on_status_change);
    }

    pub(crate) fn open_with_lease_timeout(
        self: &Arc<Self>,
        started: StartedTerminal,
        lease_timeout: Duration,
        on_status_change: impl Fn(TerminalDeliveryStatus) + Send + Sync + 'static,
    ) {
        let (rx, status) = self.register(started.session.id(), started.awaits_boss_key);
        tokio::spawn(deliver(
            started,
            status,
            Arc::new(on_status_change),
            rx,
            lease_timeout,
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

    /// Reports out-of-band program activity for `pty_id`; `false` when that terminal is gone.
    pub(crate) fn program_activity_reported(
        &self,
        pty_id: &PtyId,
        source: OutOfBandSource,
        activity: ProgramActivity,
        interrupted: bool,
    ) -> bool {
        self.lock().get(pty_id).is_some_and(|handle| {
            handle
                .tx
                .send(MailboxCommand::ProgramActivity {
                    source,
                    activity,
                    interrupted,
                })
                .is_ok()
        })
    }

    /// Dispatches an `agy` `PreInvocation` or `Stop` hook atomically against `pty_id`'s mailbox.
    /// Returns `None` when that terminal is gone.
    pub(crate) fn agy_hook(
        &self,
        pty_id: &PtyId,
        event: AgyHookKind,
        termination_reason: Option<String>,
        continuation_active: Option<bool>,
    ) -> Option<oneshot::Receiver<LeasedDelivery>> {
        let (reply, collected) = oneshot::channel();
        self.lock()
            .get(pty_id)?
            .tx
            .send(MailboxCommand::AgyHook {
                event,
                termination_reason,
                continuation_active,
                reply,
            })
            .ok()
            .map(|()| collected)
    }

    /// Leases the messages that wait for the agent in `pty_id` until `inbox_ack`;
    /// `None` when that terminal is gone.
    pub(crate) fn collect(&self, pty_id: &PtyId) -> Option<oneshot::Receiver<LeasedDelivery>> {
        let (reply, collected) = oneshot::channel();
        self.lock()
            .get(pty_id)?
            .tx
            .send(MailboxCommand::Collect(reply))
            .ok()
            .map(|()| collected)
    }

    /// Inspects the stored `InboxSeq` values of an active lease without clearing it.
    pub(crate) fn peek_lease(
        &self,
        pty_id: &PtyId,
        delivery_id: String,
    ) -> Option<oneshot::Receiver<Option<Vec<InboxSeq>>>> {
        let (reply, rx) = oneshot::channel();
        self.lock()
            .get(pty_id)?
            .tx
            .send(MailboxCommand::PeekLease { delivery_id, reply })
            .ok()
            .map(|()| rx)
    }

    /// Clears an active lease once acknowledged.
    pub(crate) fn ack_lease(
        &self,
        pty_id: &PtyId,
        delivery_id: String,
    ) -> Option<oneshot::Receiver<bool>> {
        let (reply, rx) = oneshot::channel();
        self.lock()
            .get(pty_id)?
            .tx
            .send(MailboxCommand::AckLease { delivery_id, reply })
            .ok()
            .map(|()| rx)
    }

    /// Restores an active lease's messages back to the front of the queue in original order.
    pub(crate) fn restore_lease(
        &self,
        pty_id: &PtyId,
        delivery_id: String,
    ) -> Option<oneshot::Receiver<bool>> {
        let (reply, rx) = oneshot::channel();
        self.lock()
            .get(pty_id)?
            .tx
            .send(MailboxCommand::RestoreLease { delivery_id, reply })
            .ok()
            .map(|()| rx)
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

/// Delivers one terminal's mailbox until the terminal ends.
struct Delivery {
    session: Arc<PtySession>,
    state: TerminalInputState,
    fusion: ProgramActivityFusion,
    last_effective_activity: Option<ProgramActivity>,
    waiting: WaitingMessages,
    call: CollectCall,
    awaits_boss_key: bool,
    stop_continuations: u8,
    /// Monotonically incremented whenever a turn starts so lease expiry only reverts `Working`
    /// back to `AtInput` if no newer turn began after the expired `Stop` continuation.
    turn_epoch: u64,
    /// Maps active `Stop` continuation `delivery_id`s to the `turn_epoch` they started.
    stop_continuation_leases: BTreeMap<String, u64>,
    lease_timeout: Duration,
    start_turn: Option<OwnedMutexGuard<()>>,
    status: Arc<Mutex<TerminalDeliveryStatus>>,
    on_status_change: Arc<dyn Fn(TerminalDeliveryStatus) + Send + Sync>,
}

impl Delivery {
    fn observe_output(&mut self, bytes: &[u8]) {
        self.state.observe_output(bytes, Instant::now());
        self.call.observe_output(bytes, self.session.dimensions());
        self.fusion.set_input_ready(self.call.is_input_ready());
        self.sync_status();
    }

    fn apply_initial_program_status(&mut self, status: ProgramStatus) {
        if !matches!(
            status,
            ProgramStatus::Unreported | ProgramStatus::Reported(ProgramState::Blocked)
        ) {
            self.start_turn = None;
        }
        self.fusion.set_osc_status(status);
        self.sync_status();
    }

    fn observe_program_status_event(&mut self, event: ProgramStatusEvent) {
        let was_osc_working =
            self.fusion.osc_status() == ProgramStatus::Reported(ProgramState::Working);
        let next_status = match event {
            ProgramStatusEvent::Reported(state) => ProgramStatus::Reported(state),
            ProgramStatusEvent::Cleared => ProgramStatus::Cleared,
        };
        if !next_status.is_blocked() {
            self.start_turn = None;
        }
        if next_status == ProgramStatus::Reported(ProgramState::Working) {
            self.turn_epoch += 1;
        }
        self.fusion.set_osc_status(next_status);
        // On the pure-OSC path (no out-of-band hooks), leaving Working without reading the
        // mailbox may mean an interrupted turn, so avoid repeating calls until a new message or
        // a new Working turn begins.
        if !self.fusion.has_out_of_band()
            && was_osc_working
            && matches!(
                event,
                ProgramStatusEvent::Cleared
                    | ProgramStatusEvent::Reported(
                        ProgramState::Idle | ProgramState::Done | ProgramState::Error
                    )
            )
        {
            self.waiting.observe_turn(TurnNews::BrokenOff);
        }
        self.sync_status();
    }

    fn reconcile_program_status(&mut self, status: ProgramStatus) {
        let was_osc_working =
            self.fusion.osc_status() == ProgramStatus::Reported(ProgramState::Working);
        if !matches!(
            status,
            ProgramStatus::Unreported | ProgramStatus::Reported(ProgramState::Blocked)
        ) {
            self.start_turn = None;
        }
        if status == ProgramStatus::Reported(ProgramState::Working) {
            self.turn_epoch += 1;
        }
        self.fusion.set_osc_status(status);
        if !self.fusion.has_out_of_band()
            && was_osc_working
            && matches!(
                status,
                ProgramStatus::Cleared
                    | ProgramStatus::Reported(
                        ProgramState::Idle | ProgramState::Done | ProgramState::Error
                    )
            )
        {
            self.waiting.observe_turn(TurnNews::BrokenOff);
        }
        self.sync_status();
    }

    fn obey(&mut self, command: MailboxCommand) {
        match command {
            MailboxCommand::Enqueue(message) => self.waiting.push(message),
            MailboxCommand::EmergencyStop(on) => self.waiting.emergency_stop(on),
            MailboxCommand::ConfirmReady => self.awaits_boss_key = false,
            // A program that runs its own commands is past its start-up screens.
            MailboxCommand::Wait(news, waiter) => {
                if news == TurnNews::Runs {
                    self.turn_epoch += 1;
                }
                self.waiting.observe_turn(news);
                self.call.take_waiter(waiter);
                self.awaits_boss_key = false;
            }
            MailboxCommand::ProgramActivity {
                source,
                activity,
                interrupted,
            } => {
                if !matches!(activity, ProgramActivity::Blocked) {
                    self.start_turn = None;
                }
                if activity == ProgramActivity::Working {
                    self.turn_epoch += 1;
                }
                self.fusion.observe_out_of_band(source, activity);
                if interrupted {
                    self.waiting.observe_turn(TurnNews::Interrupted);
                }
            }
            MailboxCommand::AgyHook {
                event,
                termination_reason,
                continuation_active,
                reply,
            } => {
                self.expire_leases(Instant::now());
                self.handle_agy_hook(
                    event,
                    termination_reason.as_deref(),
                    continuation_active,
                    reply,
                );
            }
            MailboxCommand::Collect(reply) => {
                self.expire_leases(Instant::now());
                let leased = LeasedDelivery::from(
                    self.waiting
                        .lease(generate_prefixed_id("dlv"), Instant::now()),
                );
                if let Err(unsent) = reply.send(leased)
                    && let Some(delivery_id) = unsent.delivery_id
                {
                    self.waiting.restore_lease(&delivery_id);
                }
            }
            MailboxCommand::PeekLease { delivery_id, reply } => {
                let _ = reply.send(self.waiting.peek_lease(&delivery_id));
            }
            MailboxCommand::AckLease { delivery_id, reply } => {
                self.stop_continuation_leases.remove(&delivery_id);
                let _ = reply.send(self.waiting.ack_lease(&delivery_id));
            }
            MailboxCommand::RestoreLease { delivery_id, reply } => {
                self.stop_continuation_leases.remove(&delivery_id);
                let _ = reply.send(self.waiting.restore_lease(&delivery_id));
            }
        }
        self.sync_status();
    }

    fn handle_agy_hook(
        &mut self,
        event: AgyHookKind,
        termination_reason: Option<&str>,
        continuation_active: Option<bool>,
        reply: oneshot::Sender<LeasedDelivery>,
    ) {
        self.start_turn = None;
        self.awaits_boss_key = false;
        match event {
            AgyHookKind::PreInvocation => {
                self.turn_epoch += 1;
                self.fusion
                    .observe_out_of_band(OutOfBandSource::AgyHook, ProgramActivity::Working);
                self.waiting.observe_turn(TurnNews::Runs);
                let leased = LeasedDelivery::from(
                    self.waiting
                        .lease(generate_prefixed_id("dlv"), Instant::now()),
                );
                if let Err(unsent) = reply.send(leased)
                    && let Some(delivery_id) = unsent.delivery_id
                {
                    self.waiting.restore_lease(&delivery_id);
                }
            }
            AgyHookKind::Stop => match termination_reason {
                Some("USER_CANCELED") => {
                    self.stop_continuations = 0;
                    self.fusion
                        .observe_out_of_band(OutOfBandSource::AgyHook, ProgramActivity::AtInput);
                    self.waiting.observe_turn(TurnNews::Interrupted);
                    let _ = reply.send(LeasedDelivery::empty());
                }
                Some("ERROR" | "MAX_TOKEN_BUDGET_EXCEEDED") => {
                    self.stop_continuations = 0;
                    self.fusion.latch_failed();
                    self.waiting.observe_turn(TurnNews::BrokenOff);
                    let _ = reply.send(LeasedDelivery::empty());
                }
                _ => {
                    if continuation_active == Some(false) {
                        self.stop_continuations = 0;
                    }
                    if self.waiting.has_deliverable()
                        && self.stop_continuations < MAX_STOP_CONTINUATIONS
                        && let Some(batch) = self
                            .waiting
                            .lease(generate_prefixed_id("dlv"), Instant::now())
                    {
                        let delivery_id = batch.delivery_id.clone();
                        if reply.send(LeasedDelivery::from(Some(batch))).is_ok() {
                            self.stop_continuations += 1;
                            self.turn_epoch += 1;
                            self.stop_continuation_leases
                                .insert(delivery_id, self.turn_epoch);
                            self.fusion.observe_out_of_band(
                                OutOfBandSource::AgyHook,
                                ProgramActivity::Working,
                            );
                            self.waiting.observe_turn(TurnNews::Runs);
                        } else {
                            self.waiting.restore_lease(&delivery_id);
                            self.fusion.observe_out_of_band(
                                OutOfBandSource::AgyHook,
                                ProgramActivity::AtInput,
                            );
                            self.waiting.observe_turn(TurnNews::Ended);
                        }
                    } else {
                        self.stop_continuations = 0;
                        self.fusion.observe_out_of_band(
                            OutOfBandSource::AgyHook,
                            ProgramActivity::AtInput,
                        );
                        self.waiting.observe_turn(TurnNews::Ended);
                        let _ = reply.send(LeasedDelivery::empty());
                    }
                }
            },
        }
    }

    fn expire_leases(&mut self, now: Instant) -> bool {
        let expired = self.waiting.expire_leases(now, self.lease_timeout);
        if expired.is_empty() {
            return false;
        }
        let mut revert_to_at_input = false;
        for delivery_id in expired {
            if let Some(epoch) = self.stop_continuation_leases.remove(&delivery_id)
                && epoch == self.turn_epoch
            {
                revert_to_at_input = true;
            }
        }
        if revert_to_at_input && self.fusion.effective() == Some(ProgramActivity::Working) {
            self.stop_continuations = 0;
            self.fusion
                .observe_out_of_band(OutOfBandSource::AgyHook, ProgramActivity::AtInput);
            self.waiting.observe_turn(TurnNews::Ended);
        }
        true
    }

    /// Synchronizes fused activity, queue length, and `TurnNews::Runs` reset atomically.
    fn sync_status(&mut self) {
        let next_activity = self.fusion.effective();
        if self.last_effective_activity != Some(ProgramActivity::Working)
            && next_activity == Some(ProgramActivity::Working)
        {
            self.waiting.observe_turn(TurnNews::Runs);
        }
        self.last_effective_activity = next_activity;

        let awaiting_boss_key = self.awaits_boss_key;
        let queued_messages = self.waiting.len();
        let interrupted = self.waiting.is_interrupted();
        update_status(&self.status, self.on_status_change.as_ref(), |current| {
            TerminalDeliveryStatus {
                awaiting_boss_key,
                queued_messages,
                activity: next_activity.or(current.activity),
                interrupted,
            }
        });
    }

    /// Fails when the terminal is gone.
    fn step(&mut self) -> Result<(), PtySessionError> {
        if self.expire_leases(Instant::now()) {
            self.sync_status();
        }
        if let Some(input) = self.session.last_input_at() {
            self.state.observe_input(input);
        }
        // Mellos types nothing while it waits, so typed input so far is the BOSS's.
        if self.awaits_boss_key && self.session.last_typed_at().is_some() {
            self.awaits_boss_key = false;
            self.sync_status();
        }
        if self.awaits_boss_key {
            return Ok(());
        }
        self.call.give(
            &self.session,
            &mut self.state,
            self.fusion.osc_status(),
            self.fusion.effective(),
            &mut self.waiting,
            Instant::now(),
        )
    }
}

async fn deliver(
    started: StartedTerminal,
    status: Arc<Mutex<TerminalDeliveryStatus>>,
    on_status_change: Arc<dyn Fn(TerminalDeliveryStatus) + Send + Sync>,
    mut inbox: mpsc::UnboundedReceiver<MailboxCommand>,
    lease_timeout: Duration,
) {
    let session = started.session;
    let started_at = Instant::now();
    let mut subscription = session.subscribe();
    let mut status_sub = session.subscribe_program_status();
    let mut last_status_seq = status_sub.initial_seq;
    let mut exit = subscription.exit.clone();
    let call = CollectCall::by(started.call_path, session.dimensions());
    let initial_input_ready = !call.needs_screen();
    let mut delivery = Delivery {
        session: Arc::clone(&session),
        state: TerminalInputState::new(started_at),
        fusion: ProgramActivityFusion::new(initial_input_ready),
        last_effective_activity: None,
        waiting: WaitingMessages::default(),
        call,
        awaits_boss_key: started.awaits_boss_key,
        stop_continuations: 0,
        turn_epoch: 0,
        stop_continuation_leases: BTreeMap::new(),
        lease_timeout,
        start_turn: started.start_turn,
        status,
        on_status_change,
    };
    if let Some(first) = started.first {
        delivery.obey(MailboxCommand::Enqueue(first));
    }
    delivery.observe_output(subscription.replay_bytes());
    delivery.apply_initial_program_status(status_sub.initial);
    let mut tick = tokio::time::interval(POLL);
    let mut status_events_open = true;

    loop {
        tokio::select! {
            status_ev = status_sub.events.recv(), if status_events_open => match status_ev {
                Ok(sequenced) if sequenced.seq > last_status_seq => {
                    last_status_seq = sequenced.seq;
                    delivery.observe_program_status_event(sequenced.event);
                }
                Ok(_) => {}
                Err(RecvError::Lagged(_)) => {
                    let latest = *status_sub.latest.borrow_and_update();
                    delivery.reconcile_program_status(latest);
                }
                Err(RecvError::Closed) => {
                    status_events_open = false;
                }
            },
            chunk = subscription.live.recv() => match chunk {
                Ok(chunk) => delivery.observe_output(&chunk.bytes),
                Err(RecvError::Lagged(_)) => {
                    delivery.state.reset_stream_boundary();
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
    // Intentionally leave the final `TerminalDeliveryStatus` in `TerminalMailboxes` while
    // dropping `inbox` (so `post()` returns `false`). The session lifecycle owner removes the
    // entry via `mailboxes.close(pty_id)` right after clearing `live.active_pty_id`, preventing
    // any transient bounce back to `Working` during exit.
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

    #[tokio::test]
    async fn entering_working_resets_broken_off_and_agy_stop_caps_continuations() {
        use mellos_adapters::adapter::{InputReadiness, MidTurnDelivery};
        use mellos_pty::spawn::SpawnSpec;

        let spec = if cfg!(windows) {
            SpawnSpec::new("cmd.exe").expect("cmd").with_args(vec![
                "/Q".to_owned(),
                "/C".to_owned(),
                "ping -n 30 127.0.0.1 >nul".to_owned(),
            ])
        } else {
            SpawnSpec::new("sleep")
                .expect("sleep")
                .with_args(vec!["30".to_owned()])
        };
        let session = PtySession::spawn(PtyId::next_generated(), &spec).expect("spawn");
        let mailboxes = Arc::new(TerminalMailboxes::default());
        mailboxes.open(
            StartedTerminal {
                session: Arc::clone(&session),
                call_path: CallPath::Typed {
                    readiness: InputReadiness::Immediate,
                    mid_turn: MidTurnDelivery::Hooks,
                },
                awaits_boss_key: false,
                start_turn: None,
                first: None,
            },
            |_| {},
        );

        let msg = |text: &str| QueuedMessage {
            stored: None,
            waits_out_stop: true,
            rendered: text.to_owned(),
        };

        // 3 consecutive Stop continuations succeed; the 4th stops and transitions to AtInput.
        for idx in 1..=3 {
            assert!(mailboxes.post(session.id(), msg(&format!("m{idx}"))));
            let rx = mailboxes
                .agy_hook(
                    session.id(),
                    AgyHookKind::Stop,
                    Some("NO_TOOL_CALL".to_owned()),
                    Some(idx > 1),
                )
                .expect("hook channel");
            let collected = rx.await.expect("reply");
            assert_eq!(collected.messages.len(), 1);
            assert!(collected.delivery_id.is_some());
            assert_eq!(
                mailboxes.status(session.id()).activity,
                Some(ProgramActivity::Working)
            );
        }

        // 4th continuation hits the cap -> returns empty and moves to AtInput.
        assert!(mailboxes.post(session.id(), msg("m4")));
        let rx = mailboxes
            .agy_hook(
                session.id(),
                AgyHookKind::Stop,
                Some("NO_TOOL_CALL".to_owned()),
                Some(true),
            )
            .expect("hook channel");
        assert_eq!(rx.await.expect("reply"), LeasedDelivery::empty());
        assert_eq!(
            mailboxes.status(session.id()).activity,
            Some(ProgramActivity::AtInput)
        );
        assert_eq!(mailboxes.status(session.id()).queued_messages, 1);

        // PreInvocation starts a new turn, collects m4, and moves back to Working.
        let rx = mailboxes
            .agy_hook(session.id(), AgyHookKind::PreInvocation, None, None)
            .expect("hook channel");
        let collected = rx.await.expect("reply");
        assert_eq!(collected.messages.len(), 1);
        assert_eq!(collected.messages[0].rendered, "m4");
        assert_eq!(
            mailboxes.status(session.id()).activity,
            Some(ProgramActivity::Working)
        );

        let _ = session.shutdown();
        mailboxes.close(session.id());
    }

    fn spawn_sleep_session() -> Arc<PtySession> {
        use mellos_pty::spawn::SpawnSpec;

        let spec = if cfg!(windows) {
            SpawnSpec::new("cmd.exe").expect("cmd").with_args(vec![
                "/Q".to_owned(),
                "/C".to_owned(),
                "ping -n 30 127.0.0.1 >nul".to_owned(),
            ])
        } else {
            SpawnSpec::new("sleep")
                .expect("sleep")
                .with_args(vec!["30".to_owned()])
        };
        PtySession::spawn(PtyId::next_generated(), &spec).expect("spawn")
    }

    #[tokio::test]
    async fn dropped_stop_receiver_leaves_stop_continuations_unchanged_and_keeps_fusion_at_input() {
        use mellos_adapters::adapter::{InputReadiness, MidTurnDelivery};

        let session = spawn_sleep_session();
        let mailboxes = Arc::new(TerminalMailboxes::default());
        mailboxes.open(
            StartedTerminal {
                session: Arc::clone(&session),
                call_path: CallPath::Typed {
                    readiness: InputReadiness::Immediate,
                    mid_turn: MidTurnDelivery::Hooks,
                },
                awaits_boss_key: false,
                start_turn: None,
                first: None,
            },
            |_| {},
        );

        let msg = |text: &str| QueuedMessage {
            stored: None,
            waits_out_stop: true,
            rendered: text.to_owned(),
        };

        // Start in Working via PreInvocation.
        let pre = mailboxes
            .agy_hook(session.id(), AgyHookKind::PreInvocation, None, None)
            .expect("pre hook")
            .await
            .expect("pre reply");
        assert_eq!(pre, LeasedDelivery::empty());
        assert_eq!(
            mailboxes.status(session.id()).activity,
            Some(ProgramActivity::Working)
        );

        assert!(mailboxes.post(session.id(), msg("first")));
        assert!(mailboxes.post(session.id(), msg("second")));

        // Issue Stop and immediately drop the oneshot receiver before Delivery replies.
        let dropped_rx = mailboxes
            .agy_hook(
                session.id(),
                AgyHookKind::Stop,
                Some("NO_TOOL_CALL".to_owned()),
                Some(false),
            )
            .expect("stop hook");
        drop(dropped_rx);

        // Give the delivery task a moment to process the dropped Stop command.
        tokio::time::sleep(Duration::from_millis(80)).await;
        assert_eq!(
            mailboxes.status(session.id()).activity,
            Some(ProgramActivity::AtInput),
            "dropped Stop reply must not leave fusion stuck in Working"
        );
        assert_eq!(
            mailboxes.status(session.id()).queued_messages,
            2,
            "dropped Stop reply must restore all messages"
        );

        // All MAX_STOP_CONTINUATIONS (3) must still be available because stop_continuations was
        // not incremented when reply.send failed.
        let rx1 = mailboxes
            .agy_hook(
                session.id(),
                AgyHookKind::Stop,
                Some("NO_TOOL_CALL".to_owned()),
                Some(true),
            )
            .expect("stop 1");
        let batch1 = rx1.await.expect("reply 1");
        let texts1: Vec<&str> = batch1
            .messages
            .iter()
            .map(|m| m.rendered.as_str())
            .collect();
        assert_eq!(texts1, ["first", "second"]);

        for idx in 2..=3 {
            assert!(mailboxes.post(session.id(), msg(&format!("m{idx}"))));
            let rx = mailboxes
                .agy_hook(
                    session.id(),
                    AgyHookKind::Stop,
                    Some("NO_TOOL_CALL".to_owned()),
                    Some(true),
                )
                .expect("stop");
            let batch = rx.await.expect("reply");
            assert_eq!(batch.messages.len(), 1);
            assert_eq!(
                mailboxes.status(session.id()).activity,
                Some(ProgramActivity::Working)
            );
        }

        let _ = session.shutdown();
        mailboxes.close(session.id());
    }

    #[tokio::test]
    async fn expired_stop_lease_restores_messages_in_order_and_reverts_fusion_unless_newer_turn_started()
     {
        use mellos_adapters::adapter::{InputReadiness, MidTurnDelivery};

        let session = spawn_sleep_session();
        let mailboxes = Arc::new(TerminalMailboxes::default());
        mailboxes.open_with_lease_timeout(
            StartedTerminal {
                session: Arc::clone(&session),
                call_path: CallPath::Typed {
                    readiness: InputReadiness::Immediate,
                    mid_turn: MidTurnDelivery::Hooks,
                },
                awaits_boss_key: false,
                start_turn: None,
                first: None,
            },
            Duration::from_millis(80),
            |_| {},
        );

        let msg = |text: &str| QueuedMessage {
            stored: None,
            waits_out_stop: true,
            rendered: text.to_owned(),
        };

        assert!(mailboxes.post(session.id(), msg("first")));
        assert!(mailboxes.post(session.id(), msg("second")));

        // Stop leases both messages and moves fusion to Working.
        let leased = mailboxes
            .agy_hook(
                session.id(),
                AgyHookKind::Stop,
                Some("NO_TOOL_CALL".to_owned()),
                Some(false),
            )
            .expect("stop")
            .await
            .expect("reply");
        assert!(leased.delivery_id.is_some());
        assert_eq!(leased.messages.len(), 2);
        assert_eq!(
            mailboxes.status(session.id()).activity,
            Some(ProgramActivity::Working)
        );

        // Enqueue a third message while the lease is in flight.
        assert!(mailboxes.post(session.id(), msg("third")));

        // Do not ack; wait for lease expiry + POLL tick.
        tokio::time::sleep(Duration::from_millis(350)).await;
        assert_eq!(
            mailboxes.status(session.id()).activity,
            Some(ProgramActivity::AtInput),
            "expired Stop lease with no newer turn must revert fusion to AtInput"
        );
        assert_eq!(mailboxes.status(session.id()).queued_messages, 3);

        // Collecting now returns the restored messages at the front in original order.
        let collected = mailboxes
            .collect(session.id())
            .expect("collect")
            .await
            .expect("collect reply");
        let texts: Vec<&str> = collected
            .messages
            .iter()
            .map(|m| m.rendered.as_str())
            .collect();
        assert_eq!(texts, ["first", "second", "third"]);
        if let Some(id) = collected.delivery_id {
            let _ = mailboxes.ack_lease(session.id(), id).expect("ack").await;
        }

        // Now verify that if a newer turn starts before an unacked Stop lease expires,
        // expiry restores messages without reverting fusion from Working to AtInput.
        assert!(mailboxes.post(session.id(), msg("fourth")));
        let _unacked = mailboxes
            .agy_hook(
                session.id(),
                AgyHookKind::Stop,
                Some("NO_TOOL_CALL".to_owned()),
                Some(false),
            )
            .expect("stop 2")
            .await
            .expect("reply 2");
        assert_eq!(
            mailboxes.status(session.id()).activity,
            Some(ProgramActivity::Working)
        );
        let _newer_turn = mailboxes
            .agy_hook(session.id(), AgyHookKind::PreInvocation, None, None)
            .expect("pre")
            .await
            .expect("pre reply");

        tokio::time::sleep(Duration::from_millis(350)).await;
        assert_eq!(mailboxes.status(session.id()).queued_messages, 1);
        assert_eq!(
            mailboxes.status(session.id()).activity,
            Some(ProgramActivity::Working),
            "newer turn started so expired Stop lease must not revert Working to AtInput"
        );

        let _ = session.shutdown();
        mailboxes.close(session.id());
    }
}
