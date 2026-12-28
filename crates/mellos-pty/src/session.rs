use std::fmt;
use std::io::{Read, Write};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, mpsc};
use std::thread;
use std::time::{Duration, Instant};

use portable_pty::{Child, ChildKiller, MasterPty};
use thiserror::Error;
use tokio::sync::{broadcast, watch};

use crate::initial_dsr::{CONPTY_DSR_REPLY, InitialDsrFilter};
use crate::input_injection::is_typed_input;
use crate::job_object::JobObject;
use crate::private_modes::PrivateModeHistory;
use crate::program_status::{ProgramStatus, ProgramStatusEvent, ProgramStatusReader};
use crate::protocol::{
    PtyChunk, PtyDimensions, PtyExitInfo, PtyExitReason, PtyId, PtyServerControlFrame,
};
use crate::ring_buffer::{ReplaySnapshot, RingBuffer};
use crate::shutdown::{ShutdownClaim, ShutdownGate, ShutdownGateError, ShutdownPhase};
use crate::spawn::{SpawnError, SpawnSpec, spawn_conpty};

const READER_CHUNK_BYTES: usize = 8 * 1024;
const READER_DRAIN_WAIT_TIMEOUT: Duration = Duration::from_secs(2);
const DEFAULT_STATUS_EVENT_CAPACITY: usize = 256;

#[derive(Debug, Error)]
pub enum PtySessionError {
    #[error("failed to spawn PTY session: {0}")]
    Spawn(#[from] SpawnError),
    #[error("PTY session '{pty_id}' is not running (phase: {phase:?})")]
    NotRunning { pty_id: PtyId, phase: ShutdownPhase },
    #[error("PTY stdin writer channel is closed")]
    WriteChannelClosed,
    #[error("PTY stdin write queue is full")]
    WriteQueueFull,
    #[error("failed to resize PTY to {cols}x{rows}: {reason}")]
    ResizeFailed {
        cols: u16,
        rows: u16,
        reason: String,
    },
    #[error("failed to spawn PTY worker thread '{name}': {reason}")]
    ThreadSpawnFailed { name: &'static str, reason: String },
}

/// One sequenced `OSC 7501` status transition observed on the lossless OS reader stream.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SequencedProgramStatusEvent {
    pub seq: u64,
    pub event: ProgramStatusEvent,
}

/// Atomic subscription to a PTY session's lossless `OSC 7501` program status channel.
///
/// Decoupled from both the 512 KB replay ring buffer and the raw `PtyChunk` broadcast channel,
/// so PTY output bursts, broadcast lag, and ring wrap never drop or replay stale status reports.
pub struct ProgramStatusSubscription {
    /// Current status at the exact moment of subscription (reflecting all events `<= initial_seq`).
    pub initial: ProgramStatus,
    /// Sequence number of the last event reflected in `initial` (`0` if none yet).
    pub initial_seq: u64,
    /// Ordered stream of all subsequent transitions (`seq > initial_seq`).
    pub events: broadcast::Receiver<SequencedProgramStatusEvent>,
    /// Always-current lossless status snapshot for resync if `events` itself ever lagged.
    pub latest: watch::Receiver<ProgramStatus>,
}

impl fmt::Debug for ProgramStatusSubscription {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ProgramStatusSubscription")
            .field("initial", &self.initial)
            .field("initial_seq", &self.initial_seq)
            .finish_non_exhaustive()
    }
}

struct OutputHub {
    ring: RingBuffer,
    modes: PrivateModeHistory,
    program_status: ProgramStatusReader,
    broadcaster: broadcast::Sender<PtyChunk>,
    status_tx: watch::Sender<ProgramStatus>,
    status_events_tx: broadcast::Sender<SequencedProgramStatusEvent>,
    next_seq: u64,
    status_seq: u64,
}

impl OutputHub {
    fn new(ring: RingBuffer, broadcast_capacity: usize) -> Self {
        let (broadcaster, _) = broadcast::channel(broadcast_capacity);
        let (status_tx, _) = watch::channel(ProgramStatus::Unreported);
        let (status_events_tx, _) = broadcast::channel(DEFAULT_STATUS_EVENT_CAPACITY);
        Self {
            ring,
            modes: PrivateModeHistory::default(),
            program_status: ProgramStatusReader::default(),
            broadcaster,
            status_tx,
            status_events_tx,
            next_seq: 1,
            status_seq: 0,
        }
    }

    fn watch_status(&self) -> watch::Receiver<ProgramStatus> {
        self.status_tx.subscribe()
    }

    fn publish(&mut self, data: &[u8]) {
        if data.is_empty() {
            return;
        }
        self.ring.push(data);
        self.modes.observe(data);
        self.modes.settle_before(self.ring.retained_from());
        for event in self.program_status.observe(data) {
            self.status_seq = self.status_seq.saturating_add(1);
            let _ = self.status_events_tx.send(SequencedProgramStatusEvent {
                seq: self.status_seq,
                event,
            });
        }
        let latest_status = self.program_status.status();
        self.status_tx.send_if_modified(|current| {
            if *current == latest_status {
                false
            } else {
                *current = latest_status;
                true
            }
        });
        let seq = self.next_seq;
        self.next_seq = self.next_seq.saturating_add(1);
        let chunk = PtyChunk {
            seq,
            bytes: Arc::<[u8]>::from(data),
        };
        let _ = self.broadcaster.send(chunk);
    }

    fn subscribe_atomic(&self) -> (ReplaySnapshot, broadcast::Receiver<PtyChunk>) {
        // Holding `OutputHub` across both calls guarantees zero gaps and zero duplicates
        // between the ring-buffer replay snapshot and the live broadcast receiver.
        let snapshot = self.snapshot();
        let live = self.broadcaster.subscribe();
        (snapshot, live)
    }

    fn subscribe_status_atomic(&self) -> ProgramStatusSubscription {
        // Holding `OutputHub` across snapshot and subscription guarantees zero gaps and zero
        // duplicates between `initial` (`status_seq`) and `events`.
        ProgramStatusSubscription {
            initial: self.program_status.status(),
            initial_seq: self.status_seq,
            events: self.status_events_tx.subscribe(),
            latest: self.status_tx.subscribe(),
        }
    }

    /// The retained output, aligned to a UTF-8 boundary first and led by the modes the program
    /// had switched before it: a terminal shown only the retained part would otherwise not know
    /// of the alternate screen, mouse reporting, or bracketed paste turned on earlier.
    fn snapshot(&self) -> ReplaySnapshot {
        let raw = self.ring.snapshot();
        let aligned = raw.utf8_aligned_bytes();
        let preamble = self.modes.settled_sequence();
        let mut bytes = Vec::with_capacity(preamble.len() + aligned.len());
        bytes.extend_from_slice(&preamble);
        bytes.extend_from_slice(aligned);
        ReplaySnapshot {
            bytes,
            truncated: raw.truncated,
            total_bytes_written: raw.total_bytes_written,
        }
    }
}

struct ReaderDoneSignal {
    done: Mutex<bool>,
    condvar: Condvar,
}

impl ReaderDoneSignal {
    const fn new() -> Self {
        Self {
            done: Mutex::new(false),
            condvar: Condvar::new(),
        }
    }

    fn mark_done(&self) {
        let mut guard = self
            .done
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        *guard = true;
        self.condvar.notify_all();
    }

    fn wait_timeout(&self, timeout: Duration) -> bool {
        let guard = self
            .done
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if *guard {
            return true;
        }
        let (guard, _) = self
            .condvar
            .wait_timeout_while(guard, timeout, |done| !*done)
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        *guard
    }
}

struct ActivePtyHandles {
    master: Box<dyn MasterPty + Send>,
    writer_tx: mpsc::SyncSender<Vec<u8>>,
    job_object: JobObject,
    child_killer: Box<dyn ChildKiller + Send + Sync>,
}

#[derive(Debug, Default, Clone, Copy)]
struct InputTimestamps {
    last_input_at: Option<Instant>,
    last_typed_at: Option<Instant>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum InputSource {
    User,
    Program,
}

/// Atomic subscription handle returned to each attached terminal client.
pub struct PtySubscription {
    pub snapshot: ReplaySnapshot,
    pub live: broadcast::Receiver<PtyChunk>,
    pub exit: watch::Receiver<Option<PtyExitInfo>>,
    pub dimensions: PtyDimensions,
    pub live_at_subscribe: bool,
}

impl PtySubscription {
    /// Canonical UTF-8 boundary-aligned replay bytes streamed between `ReplayBegin` and `ReplayEnd`.
    pub fn replay_bytes(&self) -> &[u8] {
        self.snapshot.utf8_aligned_bytes()
    }

    pub fn replay_begin_frame(&self) -> PtyServerControlFrame {
        PtyServerControlFrame::ReplayBegin {
            bytes: self.replay_bytes().len(),
            truncated: self.snapshot.truncated,
        }
    }

    pub const fn replay_end_frame(&self) -> PtyServerControlFrame {
        PtyServerControlFrame::ReplayEnd {
            cols: self.dimensions.cols(),
            rows: self.dimensions.rows(),
            live: self.live_at_subscribe,
        }
    }
}

impl fmt::Debug for PtySubscription {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PtySubscription")
            .field("snapshot_bytes", &self.snapshot.bytes.len())
            .field("truncated", &self.snapshot.truncated)
            .field("dimensions", &self.dimensions)
            .field("live_at_subscribe", &self.live_at_subscribe)
            .finish_non_exhaustive()
    }
}

/// Live ConPTY session supporting multi-client fan-out, 512 KB replay, lossless OSC 7501
/// program status tracking, Job Object isolation, non-blocking owned input writes, and
/// idempotent RAII shutdown.
pub struct PtySession {
    id: PtyId,
    child_pid: Option<u32>,
    job_bound: bool,
    dimensions: Mutex<PtyDimensions>,
    output_hub: Arc<Mutex<OutputHub>>,
    gate: Arc<ShutdownGate<ActivePtyHandles>>,
    exit_rx: watch::Receiver<Option<PtyExitInfo>>,
    status_rx: watch::Receiver<ProgramStatus>,
    shutdown_requested: Arc<AtomicBool>,
    input_timestamps: Mutex<InputTimestamps>,
}

impl fmt::Debug for PtySession {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PtySession")
            .field("id", &self.id)
            .field("child_pid", &self.child_pid)
            .field("job_bound", &self.job_bound)
            .field("phase", &self.shutdown_phase())
            .field("dimensions", &self.dimensions())
            .field("program_status", &self.program_status())
            .finish_non_exhaustive()
    }
}

impl PtySession {
    pub fn spawn(id: PtyId, spec: &SpawnSpec) -> Result<Arc<Self>, PtySessionError> {
        let spawned = spawn_conpty(spec)?;
        let child_killer = spawned.child.clone_killer();
        let (writer_tx, writer_rx) =
            mpsc::sync_channel::<Vec<u8>>(spec.write_queue_capacity().get());
        #[cfg(windows)]
        let initial_dsr_tx = Some(writer_tx.clone());
        #[cfg(not(windows))]
        let initial_dsr_tx: Option<mpsc::SyncSender<Vec<u8>>> = None;

        let hub = OutputHub::new(
            RingBuffer::new(spec.ring_capacity()),
            spec.broadcast_capacity().get(),
        );
        let status_rx = hub.watch_status();
        let output_hub = Arc::new(Mutex::new(hub));
        let gate = Arc::new(ShutdownGate::new(ActivePtyHandles {
            master: spawned.master,
            writer_tx,
            job_object: spawned.job_object,
            child_killer,
        }));
        let (exit_tx, exit_rx) = watch::channel(None);
        let shutdown_requested = Arc::new(AtomicBool::new(false));
        let reader_done = Arc::new(ReaderDoneSignal::new());

        let session = Arc::new(Self {
            id,
            child_pid: spawned.child_pid,
            job_bound: spawned.job_bound,
            dimensions: Mutex::new(spawned.dimensions),
            output_hub: Arc::clone(&output_hub),
            gate: Arc::clone(&gate),
            exit_rx,
            status_rx,
            shutdown_requested: Arc::clone(&shutdown_requested),
            input_timestamps: Mutex::new(InputTimestamps::default()),
        });

        spawn_writer_thread(spawned.writer, writer_rx)?;
        spawn_reader_thread(
            spawned.reader,
            output_hub,
            Arc::clone(&reader_done),
            initial_dsr_tx,
        )?;
        // Pass only the handles the waiter needs rather than `Arc<PtySession>`, so dropping the
        // last external `Arc<PtySession>` triggers `PtySession::drop` and shuts down cleanly.
        spawn_waiter_thread(
            spawned.child,
            gate,
            exit_tx,
            shutdown_requested,
            reader_done,
        )?;

        Ok(session)
    }

    pub const fn id(&self) -> &PtyId {
        &self.id
    }

    pub const fn child_pid(&self) -> Option<u32> {
        self.child_pid
    }

    pub const fn is_job_bound(&self) -> bool {
        self.job_bound
    }

    pub fn dimensions(&self) -> PtyDimensions {
        *self
            .dimensions
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    pub fn shutdown_phase(&self) -> ShutdownPhase {
        self.gate.phase()
    }

    pub fn is_alive(&self) -> bool {
        self.gate.is_running() && self.exit_info().is_none()
    }

    pub fn exit_info(&self) -> Option<PtyExitInfo> {
        self.exit_rx.borrow().clone()
    }

    /// Returns a `watch` receiver notified once the process terminates and trailing output is drained.
    pub fn watch_exit(&self) -> watch::Receiver<Option<PtyExitInfo>> {
        self.exit_rx.clone()
    }

    /// Latest `OSC 7501` status observed on the lossless reader stream.
    #[must_use]
    pub fn program_status(&self) -> ProgramStatus {
        *self.status_rx.borrow()
    }

    /// Returns a `watch` receiver that tracks the latest lossless `ProgramStatus`.
    #[must_use]
    pub fn watch_program_status(&self) -> watch::Receiver<ProgramStatus> {
        self.status_rx.clone()
    }

    /// Atomically captures the current lossless `ProgramStatus` and subscribes to every
    /// subsequent `OSC 7501` status transition in order.
    #[must_use]
    pub fn subscribe_program_status(&self) -> ProgramStatusSubscription {
        let hub = self
            .output_hub
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        hub.subscribe_status_atomic()
    }

    /// Atomically captures the 512 KB replay snapshot and subscribes to all subsequent live chunks.
    pub fn subscribe(&self) -> PtySubscription {
        let (snapshot, live) = {
            let hub = self
                .output_hub
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            hub.subscribe_atomic()
        };
        PtySubscription {
            snapshot,
            live,
            exit: self.exit_rx.clone(),
            dimensions: self.dimensions(),
            live_at_subscribe: self.is_alive(),
        }
    }

    /// Captures the current ring-buffer snapshot without adding a live broadcast receiver.
    pub fn replay_snapshot(&self) -> ReplaySnapshot {
        let hub = self
            .output_hub
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        hub.snapshot()
    }

    /// Transfers input coming from a person's terminal client to the ConPTY writer thread.
    ///
    /// Updates `last_input_at` on successful enqueue, and updates `last_typed_at` when the
    /// payload is human-typed input (`is_typed_input`) rather than an emulator query reply.
    pub fn write_user_input(&self, bytes: Vec<u8>) -> Result<(), PtySessionError> {
        self.enqueue_input(bytes, InputSource::User)
    }

    /// Transfers programmatic input (such as Mellos collect calls or a superior pressing keys)
    /// to the ConPTY writer thread.
    ///
    /// Updates `last_input_at` on successful enqueue without touching `last_typed_at`.
    pub fn write_program_input(&self, bytes: Vec<u8>) -> Result<(), PtySessionError> {
        self.enqueue_input(bytes, InputSource::Program)
    }

    fn enqueue_input(&self, bytes: Vec<u8>, source: InputSource) -> Result<(), PtySessionError> {
        if bytes.is_empty() {
            return Ok(());
        }
        let typed = matches!(source, InputSource::User) && is_typed_input(&bytes);
        let send_result = self
            .gate
            .with_running(|handles| handles.writer_tx.try_send(bytes))
            .map_err(|err| match err {
                ShutdownGateError::NotRunning { phase } => PtySessionError::NotRunning {
                    pty_id: self.id.clone(),
                    phase,
                },
            })?;

        match send_result {
            Ok(()) => {
                let now = Instant::now();
                let mut timestamps = self
                    .input_timestamps
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                timestamps.last_input_at = Some(now);
                if typed {
                    timestamps.last_typed_at = Some(now);
                }
                Ok(())
            }
            Err(mpsc::TrySendError::Full(_)) => Err(PtySessionError::WriteQueueFull),
            Err(mpsc::TrySendError::Disconnected(_)) => Err(PtySessionError::WriteChannelClosed),
        }
    }

    /// When input was last accepted by the terminal, whether from a person or a program.
    #[must_use]
    pub fn last_input_at(&self) -> Option<Instant> {
        self.input_timestamps
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .last_input_at
    }

    /// When human-typed input (`write_user_input` matching `is_typed_input`) was last accepted.
    #[must_use]
    pub fn last_typed_at(&self) -> Option<Instant> {
        self.input_timestamps
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .last_typed_at
    }

    /// Resizes the active ConPTY grid to validated `PtyDimensions`.
    ///
    /// Serialized on `self.dimensions` so concurrent calls commit in the same order they reach
    /// ConPTY and never leave cached dimensions out of sync.
    pub fn resize(&self, next: PtyDimensions) -> Result<(), PtySessionError> {
        let mut dims = self
            .dimensions
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        self.gate
            .with_running(|handles| handles.master.resize(next.to_portable()))
            .map_err(|err| match err {
                ShutdownGateError::NotRunning { phase } => PtySessionError::NotRunning {
                    pty_id: self.id.clone(),
                    phase,
                },
            })?
            .map_err(|err| PtySessionError::ResizeFailed {
                cols: next.cols(),
                rows: next.rows(),
                reason: err.to_string(),
            })?;

        *dims = next;
        Ok(())
    }

    /// Idempotently shuts down the PTY session (`Running -> Stopping -> Stopped`).
    ///
    /// Safe to invoke repeatedly or concurrently from multiple tasks; terminates the bound Win32
    /// Job Object tree and closes ConPTY strictly once.
    pub fn shutdown(&self) -> ShutdownClaim {
        self.shutdown_requested.store(true, Ordering::SeqCst);
        release_handles(&self.gate, true)
    }

    /// Returns whether the spawned child PID is still registered inside this session's Job Object.
    pub fn is_child_in_job(&self) -> Option<bool> {
        let pid = self.child_pid?;
        self.gate
            .with_running(|handles| handles.job_object.is_process_assigned(pid).ok())
            .ok()
            .flatten()
    }
}

impl Drop for PtySession {
    fn drop(&mut self) {
        let _ = self.shutdown();
    }
}

fn release_handles(
    gate: &ShutdownGate<ActivePtyHandles>,
    terminate_processes: bool,
) -> ShutdownClaim {
    gate.shutdown_with(|mut handles| {
        // 1. Close writer channel so the dedicated writer thread exits cleanly.
        drop(handles.writer_tx);

        // 2. If shutting down explicitly, terminate the entire Win32 Job Object tree and child.
        if terminate_processes {
            let _ = handles.job_object.terminate(1);
            let _ = handles.child_killer.kill();
        }

        // 3. Drop ConPTY master once (ClosePseudoConsole flushes remaining bytes to the live
        //    reader thread and then closes the output pipe so the reader reaches EOF).
        drop(handles.master);

        // 4. Drop JobObject handle (JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE cleans up any stragglers).
        #[cfg(windows)]
        drop(handles.job_object);
    })
}

fn spawn_writer_thread(
    mut writer: Box<dyn Write + Send>,
    writer_rx: mpsc::Receiver<Vec<u8>>,
) -> Result<(), PtySessionError> {
    thread::Builder::new()
        .name("mellos-pty-writer".to_owned())
        .spawn(move || {
            for chunk in writer_rx {
                if writer.write_all(&chunk).is_err() {
                    break;
                }
                if writer.flush().is_err() {
                    break;
                }
            }
        })
        .map(|_| ())
        .map_err(|err| PtySessionError::ThreadSpawnFailed {
            name: "mellos-pty-writer",
            reason: err.to_string(),
        })
}

fn spawn_reader_thread(
    mut reader: Box<dyn Read + Send>,
    output_hub: Arc<Mutex<OutputHub>>,
    reader_done: Arc<ReaderDoneSignal>,
    mut initial_dsr_tx: Option<mpsc::SyncSender<Vec<u8>>>,
) -> Result<(), PtySessionError> {
    thread::Builder::new()
        .name("mellos-pty-reader".to_owned())
        .spawn(move || {
            struct DoneGuard(Arc<ReaderDoneSignal>);
            impl Drop for DoneGuard {
                fn drop(&mut self) {
                    self.0.mark_done();
                }
            }
            let _guard = DoneGuard(reader_done);
            let mut buf = [0u8; READER_CHUNK_BYTES];
            let mut dsr_filter = InitialDsrFilter::new(initial_dsr_tx.is_some());
            loop {
                match reader.read(&mut buf) {
                    Ok(0) | Err(_) => {
                        let tail = dsr_filter.finish();
                        if !tail.is_empty() {
                            let mut hub = output_hub
                                .lock()
                                .unwrap_or_else(std::sync::PoisonError::into_inner);
                            hub.publish(&tail);
                        }
                        break;
                    }
                    Ok(read_len) => {
                        let raw = &buf[..read_len];
                        let (payload, send_reply) = dsr_filter.process(raw);
                        if send_reply && let Some(tx) = initial_dsr_tx.take() {
                            let _ = tx.try_send(CONPTY_DSR_REPLY.to_vec());
                        } else if !dsr_filter.is_active() {
                            let _ = initial_dsr_tx.take();
                        }
                        if !payload.is_empty() {
                            let mut hub = output_hub
                                .lock()
                                .unwrap_or_else(std::sync::PoisonError::into_inner);
                            hub.publish(&payload);
                        }
                    }
                }
            }
        })
        .map(|_| ())
        .map_err(|err| PtySessionError::ThreadSpawnFailed {
            name: "mellos-pty-reader",
            reason: err.to_string(),
        })
}

struct ExitSenderGuard {
    exit_tx: watch::Sender<Option<PtyExitInfo>>,
}

impl ExitSenderGuard {
    const fn new(exit_tx: watch::Sender<Option<PtyExitInfo>>) -> Self {
        Self { exit_tx }
    }

    fn send(&self, exit_info: PtyExitInfo) {
        let _ = self.exit_tx.send(Some(exit_info));
    }
}

impl Drop for ExitSenderGuard {
    fn drop(&mut self) {
        if self.exit_tx.borrow().is_none() {
            let _ = self.exit_tx.send(Some(PtyExitInfo {
                exit_code: None,
                reason: PtyExitReason::WaitError,
                signal: None,
            }));
        }
    }
}

fn spawn_waiter_thread(
    child: Box<dyn Child + Send + Sync>,
    gate: Arc<ShutdownGate<ActivePtyHandles>>,
    exit_tx: watch::Sender<Option<PtyExitInfo>>,
    shutdown_requested: Arc<AtomicBool>,
    reader_done: Arc<ReaderDoneSignal>,
) -> Result<(), PtySessionError> {
    spawn_waiter_thread_with_cleanup(child, exit_tx, shutdown_requested, reader_done, move || {
        // Release ConPTY master once so Windows ConPTY flushes buffered stdout and closes
        // the pipe cleanly while the reader thread drains all trailing output.
        let _ = release_handles(&gate, false);
    })
}

fn spawn_waiter_thread_with_cleanup(
    mut child: Box<dyn Child + Send + Sync>,
    exit_tx: watch::Sender<Option<PtyExitInfo>>,
    shutdown_requested: Arc<AtomicBool>,
    reader_done: Arc<ReaderDoneSignal>,
    on_exit: impl FnOnce() + Send + 'static,
) -> Result<(), PtySessionError> {
    thread::Builder::new()
        .name("mellos-pty-waiter".to_owned())
        .spawn(move || {
            let exit_guard = ExitSenderGuard::new(exit_tx);
            let exit_info = match child.wait() {
                Ok(status) => {
                    let reason = if shutdown_requested.load(Ordering::SeqCst) {
                        PtyExitReason::ShutdownRequested
                    } else {
                        PtyExitReason::ProcessExited
                    };
                    PtyExitInfo {
                        exit_code: Some(status.exit_code().cast_signed()),
                        reason,
                        signal: status.signal().map(str::to_owned),
                    }
                }
                Err(_) => PtyExitInfo {
                    exit_code: None,
                    reason: if shutdown_requested.load(Ordering::SeqCst) {
                        PtyExitReason::ShutdownRequested
                    } else {
                        PtyExitReason::WaitError
                    },
                    signal: None,
                },
            };

            on_exit();
            let _ = reader_done.wait_timeout(READER_DRAIN_WAIT_TIMEOUT);
            exit_guard.send(exit_info);
        })
        .map(|_| ())
        .map_err(|err| PtySessionError::ThreadSpawnFailed {
            name: "mellos-pty-waiter",
            reason: err.to_string(),
        })
}

#[cfg(test)]
mod tests {
    use std::num::NonZeroUsize;

    use tokio::sync::broadcast::error::TryRecvError;

    use super::{OutputHub, SequencedProgramStatusEvent};
    use crate::program_status::{ProgramState, ProgramStatus, ProgramStatusEvent};
    use crate::ring_buffer::RingBuffer;

    #[test]
    fn snapshot_aligns_truncated_utf8_before_prepending_settled_modes() {
        // Capacity 5 holds the trailing 5 bytes of "你好" (6 UTF-8 bytes), cutting off 0xE4
        // and leaving two orphaned continuation bytes [0xBD, 0xA0] before "好".
        let mut hub = OutputHub::new(RingBuffer::new(NonZeroUsize::new(5).expect("non-zero")), 8);
        hub.publish(b"\x1b[?1049h\x1b[?2004h");
        hub.publish("你好".as_bytes());

        let snapshot = hub.snapshot();
        assert!(snapshot.truncated);
        assert_eq!(
            std::str::from_utf8(&snapshot.bytes).expect("snapshot must remain valid UTF-8"),
            "\x1b[?1049h\x1b[?2004h好"
        );
        assert_eq!(snapshot.utf8_aligned_bytes(), snapshot.bytes.as_slice());
    }

    #[test]
    fn program_status_channel_survives_pty_broadcast_lag_and_ring_wrap_without_replaying_stale_osc()
    {
        // Tiny 64-byte ring and 4-slot PTY broadcast force both ring wrap and broadcast lag.
        let mut hub = OutputHub::new(RingBuffer::new(NonZeroUsize::new(64).expect("non-zero")), 4);
        let (_, mut pty_rx) = hub.subscribe_atomic();
        let mut status_sub = hub.subscribe_status_atomic();
        assert_eq!(status_sub.initial, ProgramStatus::Unreported);
        assert_eq!(status_sub.initial_seq, 0);

        // Single publish containing two back-to-back transitions plus a split third report.
        hub.publish(b"\x1b]7501;state=working\x07\x1b]7501;state=blocked\x1b\\\x1b]7501;state=do");

        // Overflow PTY broadcast and wrap the 64-byte ring completely with non-OSC output after
        // completing the split report.
        hub.publish(b"ne\x07");
        for _ in 0..16 {
            hub.publish(b"0123456789abcdef0123456789abcdef");
        }
        hub.publish(b"\x1b]7501;state=clear\x07");
        for _ in 0..16 {
            hub.publish(b"zzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzz");
        }

        // PTY chunk receiver must have lagged, and ring replay has rotated past all OSC 7501s.
        assert!(matches!(pty_rx.try_recv(), Err(TryRecvError::Lagged(_))));
        let replay = hub.snapshot();
        assert!(replay.truncated);
        assert!(!replay.bytes.windows(7).any(|w| w == b"\x1b]7501;"));

        // Yet the lossless status channel delivered every single transition in exact order.
        let mut received = Vec::new();
        while let Ok(ev) = status_sub.events.try_recv() {
            received.push(ev);
        }
        assert_eq!(
            received,
            vec![
                SequencedProgramStatusEvent {
                    seq: 1,
                    event: ProgramStatusEvent::Reported(ProgramState::Working),
                },
                SequencedProgramStatusEvent {
                    seq: 2,
                    event: ProgramStatusEvent::Reported(ProgramState::Blocked),
                },
                SequencedProgramStatusEvent {
                    seq: 3,
                    event: ProgramStatusEvent::Reported(ProgramState::Done),
                },
                SequencedProgramStatusEvent {
                    seq: 4,
                    event: ProgramStatusEvent::Cleared,
                },
            ]
        );
        assert_eq!(*status_sub.latest.borrow(), ProgramStatus::Cleared);

        // Late subscriber after ring wrap sees exact current status and zero stale replays.
        let mut late = hub.subscribe_status_atomic();
        assert_eq!(late.initial, ProgramStatus::Cleared);
        assert_eq!(late.initial_seq, 4);
        assert!(matches!(late.events.try_recv(), Err(TryRecvError::Empty)));
    }

    #[derive(Debug)]
    struct StubChild {
        panic_on_wait: bool,
        exit_code: u32,
    }

    impl portable_pty::ChildKiller for StubChild {
        fn kill(&mut self) -> std::io::Result<()> {
            Ok(())
        }

        fn clone_killer(&self) -> Box<dyn portable_pty::ChildKiller + Send + Sync> {
            Box::new(Self {
                panic_on_wait: self.panic_on_wait,
                exit_code: self.exit_code,
            })
        }
    }

    impl portable_pty::Child for StubChild {
        fn try_wait(&mut self) -> std::io::Result<Option<portable_pty::ExitStatus>> {
            Ok(None)
        }

        fn wait(&mut self) -> std::io::Result<portable_pty::ExitStatus> {
            assert!(!self.panic_on_wait, "simulated waiter thread unwind");
            Ok(portable_pty::ExitStatus::with_exit_code(self.exit_code))
        }

        fn process_id(&self) -> Option<u32> {
            None
        }

        #[cfg(windows)]
        fn as_raw_handle(&self) -> Option<std::os::windows::io::RawHandle> {
            None
        }
    }

    #[tokio::test]
    async fn waiter_thread_early_unwind_delivers_wait_error_exit_status() {
        let (exit_tx, mut exit_rx) = tokio::sync::watch::channel(None);
        let shutdown_requested = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let reader_done = std::sync::Arc::new(super::ReaderDoneSignal::new());
        reader_done.mark_done();

        super::spawn_waiter_thread_with_cleanup(
            Box::new(StubChild {
                panic_on_wait: true,
                exit_code: 0,
            }),
            exit_tx,
            shutdown_requested,
            reader_done,
            || {},
        )
        .expect("spawn waiter thread");

        tokio::time::timeout(std::time::Duration::from_secs(5), exit_rx.changed())
            .await
            .expect("exit watch timed out")
            .expect("exit watch must receive fallback WaitError status");

        let status = exit_rx.borrow().clone().expect("fallback exit info");
        assert_eq!(
            status,
            crate::protocol::PtyExitInfo {
                exit_code: None,
                reason: crate::protocol::PtyExitReason::WaitError,
                signal: None,
            }
        );
    }

    #[tokio::test]
    async fn waiter_thread_normal_exit_preserves_process_exit_status() {
        let (exit_tx, mut exit_rx) = tokio::sync::watch::channel(None);
        let shutdown_requested = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let reader_done = std::sync::Arc::new(super::ReaderDoneSignal::new());
        reader_done.mark_done();

        super::spawn_waiter_thread_with_cleanup(
            Box::new(StubChild {
                panic_on_wait: false,
                exit_code: 42,
            }),
            exit_tx,
            shutdown_requested,
            reader_done,
            || {},
        )
        .expect("spawn waiter thread");

        tokio::time::timeout(std::time::Duration::from_secs(5), exit_rx.changed())
            .await
            .expect("exit watch timed out")
            .expect("exit watch must receive process exit status");

        let status = exit_rx.borrow().clone().expect("process exit info");
        assert_eq!(
            status,
            crate::protocol::PtyExitInfo {
                exit_code: Some(42),
                reason: crate::protocol::PtyExitReason::ProcessExited,
                signal: None,
            }
        );
    }
}
