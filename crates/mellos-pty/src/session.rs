use std::fmt;
use std::io::{Read, Write};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, mpsc};
use std::thread;
use std::time::Duration;

use portable_pty::{Child, ChildKiller, MasterPty};
use thiserror::Error;
use tokio::sync::{broadcast, watch};

use crate::job_object::JobObject;
use crate::private_modes::PrivateModeHistory;
use crate::protocol::{
    PtyChunk, PtyDimensions, PtyExitInfo, PtyExitReason, PtyId, PtyServerControlFrame,
};
use crate::ring_buffer::{ReplaySnapshot, RingBuffer};
use crate::shutdown::{ShutdownClaim, ShutdownGate, ShutdownPhase};
use crate::spawn::{SpawnError, SpawnSpec, spawn_conpty};

const READER_CHUNK_BYTES: usize = 8 * 1024;
const READER_DRAIN_WAIT_TIMEOUT: Duration = Duration::from_secs(2);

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

struct OutputHub {
    ring: RingBuffer,
    modes: PrivateModeHistory,
    broadcaster: broadcast::Sender<PtyChunk>,
    next_seq: u64,
}

impl OutputHub {
    fn new(ring: RingBuffer, broadcast_capacity: usize) -> Self {
        let (broadcaster, _) = broadcast::channel(broadcast_capacity);
        Self {
            ring,
            modes: PrivateModeHistory::default(),
            broadcaster,
            next_seq: 1,
        }
    }

    fn publish(&mut self, data: &[u8]) {
        if data.is_empty() {
            return;
        }
        self.ring.push(data);
        self.modes.observe(data);
        self.modes.settle_before(self.ring.retained_from());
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

    /// The retained output, led by the modes the program had switched before it: a terminal
    /// shown only the retained part would otherwise not know of the alternate screen, mouse
    /// reporting or bracketed paste the program turned on earlier.
    fn snapshot(&self) -> ReplaySnapshot {
        let mut snapshot = self.ring.snapshot();
        let mut bytes = self.modes.settled_sequence();
        bytes.append(&mut snapshot.bytes);
        snapshot.bytes = bytes;
        snapshot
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

/// Atomic subscription handle returned to each attached client (Studio, `--popup`, or `mellos attach`).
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

/// Live ConPTY session supporting multi-client fan-out, 512 KB replay, Job Object isolation,
/// non-blocking owned input writes, and idempotent shutdown.
pub struct PtySession {
    id: PtyId,
    child_pid: Option<u32>,
    job_bound: bool,
    dimensions: Mutex<PtyDimensions>,
    output_hub: Arc<Mutex<OutputHub>>,
    gate: Arc<ShutdownGate<ActivePtyHandles>>,
    exit_tx: watch::Sender<Option<PtyExitInfo>>,
    exit_rx: watch::Receiver<Option<PtyExitInfo>>,
    shutdown_requested: Arc<AtomicBool>,
    last_input_at: Mutex<Option<std::time::Instant>>,
    last_typed_at: Mutex<Option<std::time::Instant>>,
}

impl fmt::Debug for PtySession {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PtySession")
            .field("id", &self.id)
            .field("child_pid", &self.child_pid)
            .field("job_bound", &self.job_bound)
            .field("phase", &self.shutdown_phase())
            .field("dimensions", &self.dimensions())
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

        let output_hub = Arc::new(Mutex::new(OutputHub::new(
            RingBuffer::new(spec.ring_capacity()),
            spec.broadcast_capacity().get(),
        )));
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
            exit_tx,
            exit_rx,
            shutdown_requested: Arc::clone(&shutdown_requested),
            last_input_at: Mutex::new(None),
            last_typed_at: Mutex::new(None),
        });

        spawn_writer_thread(spawned.writer, writer_rx)?;
        spawn_reader_thread(
            spawned.reader,
            output_hub,
            Arc::clone(&reader_done),
            initial_dsr_tx,
        )?;
        spawn_waiter_thread(
            spawned.child,
            Arc::clone(&session),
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

    /// Transfers owned input bytes to the dedicated ConPTY writer thread without blocking the caller.
    pub fn write_input(&self, bytes: Vec<u8>) -> Result<(), PtySessionError> {
        if crate::input_injection::is_typed_input(&bytes) {
            *self
                .last_typed_at
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner) =
                Some(std::time::Instant::now());
        }
        self.write_keys_of_another_program(bytes)
    }

    /// Writes input that is not the person at this terminal typing: `last_typed_at` stays as
    /// it was.
    pub fn write_keys_of_another_program(&self, bytes: Vec<u8>) -> Result<(), PtySessionError> {
        if bytes.is_empty() {
            return Ok(());
        }
        *self
            .last_input_at
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(std::time::Instant::now());
        let send_result = self
            .gate
            .with_running(|handles| handles.writer_tx.try_send(bytes))
            .map_err(|err| match err {
                crate::shutdown::ShutdownGateError::NotRunning { phase } => {
                    PtySessionError::NotRunning {
                        pty_id: self.id.clone(),
                        phase,
                    }
                }
            })?;

        match send_result {
            Ok(()) => Ok(()),
            Err(mpsc::TrySendError::Full(_)) => Err(PtySessionError::WriteQueueFull),
            Err(mpsc::TrySendError::Disconnected(_)) => Err(PtySessionError::WriteChannelClosed),
        }
    }

    /// When input was last written to the terminal, by a person or by Mellos.
    #[must_use]
    pub fn last_input_at(&self) -> Option<std::time::Instant> {
        *self
            .last_input_at
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// When input that `is_typed_input` was last written to the terminal.
    #[must_use]
    pub fn last_typed_at(&self) -> Option<std::time::Instant> {
        *self
            .last_typed_at
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Resizes the active ConPTY grid to validated `PtyDimensions`.
    pub fn resize(&self, next: PtyDimensions) -> Result<(), PtySessionError> {
        self.gate
            .with_running(|handles| handles.master.resize(next.to_portable()))
            .map_err(|err| match err {
                crate::shutdown::ShutdownGateError::NotRunning { phase } => {
                    PtySessionError::NotRunning {
                        pty_id: self.id.clone(),
                        phase,
                    }
                }
            })?
            .map_err(|err| PtySessionError::ResizeFailed {
                cols: next.cols(),
                rows: next.rows(),
                reason: err.to_string(),
            })?;

        let mut dims = self
            .dimensions
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        *dims = next;
        Ok(())
    }

    /// Idempotently shuts down the PTY session (`Running -> Stopping -> Stopped`).
    ///
    /// Safe to invoke repeatedly or concurrently from multiple tasks; terminates the bound Win32
    /// Job Object tree and closes ConPTY strictly once.
    pub fn shutdown(&self) -> ShutdownClaim {
        self.shutdown_requested.store(true, Ordering::SeqCst);
        self.release_handles(true)
    }

    fn release_handles(&self, terminate_processes: bool) -> ShutdownClaim {
        self.gate.shutdown_with(|mut handles| {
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
            drop(handles.job_object);
        })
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

const CONPTY_DSR_QUERY: &[u8] = b"\x1b[6n";
const CONPTY_DSR_REPLY: &[u8] = b"\x1b[1;1R";
const CONPTY_DSR_SCAN_LIMIT_BYTES: usize = 256;

/// Pure startup filter detecting ConPTY's initial `PSEUDOCONSOLE_INHERIT_CURSOR` DSR query
/// (`\x1b[6n`), even if split across consecutive pipe reads, so headless spawns unblock and
/// ring-buffer replays never emit phantom CPR input.
#[derive(Debug)]
pub struct InitialDsrFilter {
    active: bool,
    carry: Vec<u8>,
    scanned_bytes: usize,
}

impl InitialDsrFilter {
    pub const fn new(active: bool) -> Self {
        Self {
            active,
            carry: Vec::new(),
            scanned_bytes: 0,
        }
    }

    /// Processes an incoming chunk, returning `(bytes_to_publish, should_send_cpr_reply)`.
    pub fn process(&mut self, incoming: &[u8]) -> (Vec<u8>, bool) {
        if !self.active {
            return (incoming.to_vec(), false);
        }

        let mut combined = Vec::with_capacity(self.carry.len() + incoming.len());
        combined.extend_from_slice(&self.carry);
        combined.extend_from_slice(incoming);
        self.carry.clear();

        if let Some(pos) = combined
            .windows(CONPTY_DSR_QUERY.len())
            .position(|w| w == CONPTY_DSR_QUERY)
        {
            self.active = false;
            let mut cleaned =
                Vec::with_capacity(combined.len().saturating_sub(CONPTY_DSR_QUERY.len()));
            cleaned.extend_from_slice(&combined[..pos]);
            cleaned.extend_from_slice(&combined[pos + CONPTY_DSR_QUERY.len()..]);
            return (cleaned, true);
        }

        self.scanned_bytes = self.scanned_bytes.saturating_add(incoming.len());
        if self.scanned_bytes >= CONPTY_DSR_SCAN_LIMIT_BYTES {
            self.active = false;
            return (combined, false);
        }

        // Hold back only a trailing prefix that could start `\x1b[6n` (up to 3 bytes).
        let suffix_len = longest_dsr_prefix_suffix(&combined);
        if suffix_len > 0 {
            let split = combined.len() - suffix_len;
            self.carry.extend_from_slice(&combined[split..]);
            combined.truncate(split);
        }
        (combined, false)
    }

    /// Flushes any held prefix bytes when the stream reaches EOF.
    pub fn finish(&mut self) -> Vec<u8> {
        self.active = false;
        std::mem::take(&mut self.carry)
    }
}

fn longest_dsr_prefix_suffix(buf: &[u8]) -> usize {
    let max_prefix = (CONPTY_DSR_QUERY.len() - 1).min(buf.len());
    for len in (1..=max_prefix).rev() {
        if buf.ends_with(&CONPTY_DSR_QUERY[..len]) {
            return len;
        }
    }
    0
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
                        } else if !dsr_filter.active {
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

fn spawn_waiter_thread(
    mut child: Box<dyn Child + Send + Sync>,
    session: Arc<PtySession>,
    shutdown_requested: Arc<AtomicBool>,
    reader_done: Arc<ReaderDoneSignal>,
) -> Result<(), PtySessionError> {
    thread::Builder::new()
        .name("mellos-pty-waiter".to_owned())
        .spawn(move || {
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

            // Release ConPTY master once so Windows ConPTY flushes buffered stdout and closes
            // the pipe cleanly while the reader thread drains all trailing output.
            let _ = session.release_handles(false);
            let _ = reader_done.wait_timeout(READER_DRAIN_WAIT_TIMEOUT);
            let _ = session.exit_tx.send(Some(exit_info));
        })
        .map(|_| ())
        .map_err(|err| PtySessionError::ThreadSpawnFailed {
            name: "mellos-pty-waiter",
            reason: err.to_string(),
        })
}
