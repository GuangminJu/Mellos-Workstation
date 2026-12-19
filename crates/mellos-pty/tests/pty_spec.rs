use std::num::NonZeroUsize;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use mellos_pty::input_injection::{
    InputDeliveryMode, TerminalInputState, encode_message_for_mode, encode_pasted_message,
    encode_plain_line_message,
};
use mellos_pty::job_object::JobObject;
use mellos_pty::protocol::{
    MAX_PTY_COLS, MAX_PTY_ROWS, MIN_PTY_COLS, MIN_PTY_ROWS, PtyClientControlFrame, PtyDimensions,
    PtyExitInfo, PtyExitReason, PtyId, PtyServerControlFrame,
};
use mellos_pty::registry::PtyRegistry;
use mellos_pty::ring_buffer::{DEFAULT_RING_CAPACITY_BYTES, RingBuffer};
use mellos_pty::session::{InitialDsrFilter, PtySession};
use mellos_pty::shutdown::{ShutdownClaim, ShutdownGate, ShutdownPhase, ShutdownState};
use mellos_pty::spawn::{SecretEnvEntry, SpawnSpec, UTF8_ENV_DEFAULTS};

#[test]
fn ring_buffer_preserves_order_and_wraps_cleanly() {
    let cap = NonZeroUsize::new(8).unwrap();
    let mut ring = RingBuffer::new(cap);
    assert!(ring.is_empty());
    assert!(!ring.is_truncated());

    ring.push(b"abcd");
    let snap1 = ring.snapshot();
    assert_eq!(snap1.bytes, b"abcd");
    assert!(!snap1.truncated);
    assert_eq!(snap1.total_bytes_written, 4);

    // Exact capacity fill is not truncated.
    ring.push(b"efgh");
    let snap2 = ring.snapshot();
    assert_eq!(snap2.bytes, b"abcdefgh");
    assert!(!snap2.truncated);
    assert_eq!(snap2.total_bytes_written, 8);

    // Wrap around by 3 bytes: drops "abc", keeps "defgh123".
    ring.push(b"123");
    let snap3 = ring.snapshot();
    assert_eq!(snap3.bytes, b"defgh123");
    assert!(snap3.truncated);
    assert_eq!(snap3.total_bytes_written, 11);

    // Single write larger than capacity keeps only the final `capacity` bytes.
    ring.push(b"0123456789ABCDEF");
    let snap4 = ring.snapshot();
    assert_eq!(snap4.bytes, b"89ABCDEF");
    assert!(snap4.truncated);
    assert_eq!(snap4.total_bytes_written, 27);
}

#[test]
fn ring_buffer_default_capacity_is_512_kb_and_trims_orphaned_utf8_continuation() {
    let default_ring = RingBuffer::new_default();
    assert_eq!(default_ring.capacity(), 512 * 1024);
    assert_eq!(DEFAULT_RING_CAPACITY_BYTES, 512 * 1024);

    // "你好" is 6 UTF-8 bytes ([0xE4, 0xBD, 0xA0, 0xE5, 0xA5, 0xBD]).
    // Capacity 5 slices off 0xE4, leaving two continuation bytes [0xBD, 0xA0] before "好".
    let mut small = RingBuffer::new(NonZeroUsize::new(5).unwrap());
    small.push("你好".as_bytes());
    let snap = small.snapshot();
    assert!(snap.truncated);
    assert_eq!(snap.bytes.len(), 5);
    assert_eq!(snap.utf8_aligned_bytes(), "好".as_bytes());
}

#[test]
fn shutdown_state_machine_and_gate_enforce_idempotent_single_cleanup() {
    let mut state = ShutdownState::new();
    assert_eq!(state.phase(), ShutdownPhase::Running);
    assert_eq!(state.try_begin(), ShutdownClaim::Acquired);
    assert_eq!(state.phase(), ShutdownPhase::Stopping);
    assert_eq!(state.try_begin(), ShutdownClaim::AlreadyStopping);
    assert!(state.mark_stopped());
    assert_eq!(state.phase(), ShutdownPhase::Stopped);
    assert_eq!(state.try_begin(), ShutdownClaim::AlreadyStopped);
    assert!(!state.mark_stopped());

    let cleanup_runs = Arc::new(AtomicUsize::new(0));
    let gate = Arc::new(ShutdownGate::new(42_u32));

    assert_eq!(gate.with_running(|v| *v).unwrap(), 42);

    let mut threads = Vec::new();
    for _ in 0..8 {
        let g = Arc::clone(&gate);
        let counter = Arc::clone(&cleanup_runs);
        threads.push(std::thread::spawn(move || {
            g.shutdown_with(|val| {
                assert_eq!(val, 42);
                std::thread::sleep(Duration::from_millis(15));
                counter.fetch_add(1, Ordering::SeqCst);
            })
        }));
    }

    let claims: Vec<ShutdownClaim> = threads.into_iter().map(|t| t.join().unwrap()).collect();
    let acquired_count = claims.iter().filter(|c| c.is_acquired()).count();
    assert_eq!(acquired_count, 1);
    assert_eq!(cleanup_runs.load(Ordering::SeqCst), 1);
    assert_eq!(gate.phase(), ShutdownPhase::Stopped);
    assert!(gate.with_running(|v| *v).is_err());
    assert_eq!(
        gate.shutdown_with(|_| {
            cleanup_runs.fetch_add(1, Ordering::SeqCst);
        }),
        ShutdownClaim::AlreadyStopped
    );
    assert_eq!(cleanup_runs.load(Ordering::SeqCst), 1);
}

#[test]
fn protocol_dimensions_clamp_and_frames_serialize_to_wire_contract() {
    assert_eq!(PtyDimensions::clamped(5, 1), PtyDimensions::parse(MIN_PTY_COLS, MIN_PTY_ROWS).unwrap());
    assert_eq!(PtyDimensions::clamped(999, 999), PtyDimensions::parse(MAX_PTY_COLS, MAX_PTY_ROWS).unwrap());
    assert!(PtyDimensions::parse(19, 24).is_err());
    assert!(PtyDimensions::parse(80, 4).is_err());

    let parsed = PtyClientControlFrame::parse_json(r#"{"type":"Resize","cols":120,"rows":36}"#).unwrap();
    assert_eq!(parsed, PtyClientControlFrame::Resize { cols: 120, rows: 36 });

    let frame = PtyServerControlFrame::ReplayBegin {
        bytes: 131_072,
        truncated: false,
    };
    let json = serde_json::to_string(&frame).unwrap();
    assert!(json.contains(r#""type":"ReplayBegin""#));
    assert!(json.contains(r#""bytes":131072"#));

    let exited_some = PtyExitInfo {
        exit_code: Some(0),
        reason: PtyExitReason::ProcessExited,
        signal: None,
    };
    let exited_some_json = serde_json::to_string(&exited_some.to_control_frame()).unwrap();
    assert!(exited_some_json.contains(r#""exit_code":0"#));

    let exited_null = PtyExitInfo {
        exit_code: None,
        reason: PtyExitReason::WaitError,
        signal: None,
    };
    let exited_null_json = serde_json::to_string(&exited_null.to_control_frame()).unwrap();
    assert!(exited_null_json.contains(r#""exit_code":null"#));

    // Verify InitialDsrFilter strips split-read `\x1b[6n` and triggers one CPR reply.
    let mut filter = InitialDsrFilter::new(true);
    let (out1, reply1) = filter.process(b"hi\x1b[");
    assert_eq!(out1, b"hi");
    assert!(!reply1);
    let (out2, reply2) = filter.process(b"6nok");
    assert_eq!(out2, b"ok");
    assert!(reply2);
    let (out3, reply3) = filter.process(b"\x1b[6n");
    assert_eq!(out3, b"\x1b[6n");
    assert!(!reply3);

    let secret = SecretEnvEntry::parse("MELLOS_TOKEN", "super_secret_token_value").unwrap();
    let spec = SpawnSpec::new("cmd.exe").unwrap().with_secret_env(secret);
    let debug_text = format!("{spec:?}");
    assert!(debug_text.contains("[REDACTED]"));
    assert!(!debug_text.contains("super_secret_token_value"));

    let env = spec.effective_public_env();
    for &(key, val) in UTF8_ENV_DEFAULTS {
        assert_eq!(env.get(key).map(String::as_str), Some(val));
    }
}

#[cfg(windows)]
#[tokio::test]
async fn real_conpty_executes_command_captures_output_and_exit_code() {
    let spec = SpawnSpec::new("cmd.exe")
        .unwrap()
        .with_args(["/C", "echo MELLOS_CONPTY_HELLO & exit /B 7"]);

    let session = PtySession::spawn(PtyId::parse("pty_exec_test").unwrap(), &spec).unwrap();
    let mut exit_rx = session.watch_exit();

    if tokio::time::timeout(Duration::from_secs(4), async {
        while exit_rx.borrow().is_none() {
            exit_rx.changed().await.unwrap();
        }
    })
    .await
    .is_err()
    {
        let snap = session.replay_snapshot();
        panic!(
            "ConPTY child command timed out; phase={:?}, pid={:?}, bytes={:?}",
            session.shutdown_phase(),
            session.child_pid(),
            String::from_utf8_lossy(&snap.bytes)
        );
    }

    let exit_info = exit_rx.borrow().clone().unwrap();
    assert_eq!(exit_info.exit_code, Some(7));
    assert_eq!(exit_info.reason, PtyExitReason::ProcessExited);

    let snapshot = session.replay_snapshot();
    let text = String::from_utf8_lossy(&snapshot.bytes);
    assert!(
        text.contains("MELLOS_CONPTY_HELLO"),
        "expected output in replay snapshot, got: {text:?}"
    );

    // Second explicit shutdown after natural exit must be an idempotent no-op.
    assert_eq!(session.shutdown(), ShutdownClaim::AlreadyStopped);
}

#[cfg(windows)]
#[tokio::test]
async fn multi_subscriber_fanout_and_job_object_cleanup_on_double_shutdown() {
    let registry = PtyRegistry::new();
    let spec = SpawnSpec::new("cmd.exe").unwrap().with_args(["/Q", "/K"]);

    let session = registry.spawn_session(&spec).unwrap();
    assert_eq!(registry.len(), 1);
    assert!(session.is_job_bound(), "live cmd.exe should be bound to Win32 Job Object");
    assert_eq!(session.is_child_in_job(), Some(true));

    // Client 1 attaches immediately (Studio).
    let mut sub_studio = session.subscribe();
    // Write a command and verify Client 1 receives live broadcast bytes.
    session
        .write_input(b"echo FANOUT_STAGE_ONE\r\n".to_vec())
        .unwrap();

    let mut studio_buf = sub_studio.snapshot.bytes.clone();
    if tokio::time::timeout(Duration::from_secs(4), async {
        while !String::from_utf8_lossy(&studio_buf).contains("FANOUT_STAGE_ONE") {
            let chunk = sub_studio.live.recv().await.unwrap();
            studio_buf.extend_from_slice(&chunk.bytes);
        }
    })
    .await
    .is_err()
    {
        panic!(
            "Studio subscriber timed out; phase={:?}, buf={:?}, snap={:?}",
            session.shutdown_phase(),
            String::from_utf8_lossy(&studio_buf),
            String::from_utf8_lossy(&session.replay_snapshot().bytes)
        );
    }

    // Client 2 attaches later (--popup / reconnect): snapshot MUST already contain STAGE_ONE,
    // and live stream MUST receive STAGE_TWO simultaneously with Client 1.
    let mut sub_popup = session.subscribe();
    let popup_replay = String::from_utf8_lossy(sub_popup.replay_bytes());
    assert!(
        popup_replay.contains("FANOUT_STAGE_ONE"),
        "Late subscriber replay missing prior output: {popup_replay:?}"
    );
    assert_eq!(
        sub_popup.replay_begin_frame(),
        PtyServerControlFrame::ReplayBegin {
            bytes: sub_popup.replay_bytes().len(),
            truncated: sub_popup.snapshot.truncated,
        }
    );
    assert_eq!(
        sub_popup.replay_end_frame(),
        PtyServerControlFrame::ReplayEnd {
            cols: 120,
            rows: 36,
            live: true
        }
    );

    // Resize works while live.
    let resized = PtyDimensions::clamped(100, 30);
    session.resize(resized).unwrap();
    assert_eq!(session.dimensions(), resized);

    session
        .write_input(b"echo FANOUT_STAGE_TWO\r\n".to_vec())
        .unwrap();

    let mut popup_buf = Vec::new();
    tokio::time::timeout(Duration::from_secs(10), async {
        while !String::from_utf8_lossy(&studio_buf).contains("FANOUT_STAGE_TWO")
            || !String::from_utf8_lossy(&popup_buf).contains("FANOUT_STAGE_TWO")
        {
            tokio::select! {
                Ok(chunk) = sub_studio.live.recv() => {
                    studio_buf.extend_from_slice(&chunk.bytes);
                }
                Ok(chunk) = sub_popup.live.recv() => {
                    popup_buf.extend_from_slice(&chunk.bytes);
                }
            }
        }
    })
    .await
    .expect("Both subscribers should receive live stage two output");

    let child_pid = session.child_pid().unwrap();

    // Idempotent double shutdown via registry + direct session handle.
    let first_claim = registry.shutdown_session(session.id()).unwrap();
    assert_eq!(first_claim, ShutdownClaim::Acquired);
    assert_eq!(session.shutdown(), ShutdownClaim::AlreadyStopped);
    assert_eq!(session.shutdown_phase(), ShutdownPhase::Stopped);
    assert!(session.write_input(b"echo after\r\n".to_vec()).is_err());

    // Waiter observes exit after Job Object termination.
    let mut exit_rx = session.watch_exit();
    tokio::time::timeout(Duration::from_secs(5), async {
        while exit_rx.borrow().is_none() {
            exit_rx.changed().await.unwrap();
        }
    })
    .await
    .expect("Terminated process should publish exit notification");

    assert_eq!(
        exit_rx.borrow().as_ref().unwrap().reason,
        PtyExitReason::ShutdownRequested
    );

    // Verify Job Object killed the child PID (a fresh JobObject cannot assign a terminated PID
    // or wait confirms it is gone).
    let probe_job = JobObject::create_kill_on_close().unwrap();
    let still_alive_in_job = probe_job.is_process_assigned(child_pid);
    assert!(
        matches!(still_alive_in_job, Err(_) | Ok(false)),
        "terminated process {child_pid} must not linger"
    );
}

#[cfg(windows)]
#[tokio::test]
async fn real_conpty_propagates_utf8_env_defaults() {
    let spec = SpawnSpec::new("cmd.exe")
        .unwrap()
        .with_args(["/C", "echo PY=%PYTHONIOENCODING% LANG=%LANG%"]);

    let session = PtySession::spawn(PtyId::parse("pty_utf8_env").unwrap(), &spec).unwrap();
    let mut exit_rx = session.watch_exit();

    tokio::time::timeout(Duration::from_secs(5), async {
        while exit_rx.borrow().is_none() {
            exit_rx.changed().await.unwrap();
        }
    })
    .await
    .expect("UTF-8 env check command should exit within timeout");

    let text = String::from_utf8_lossy(&session.replay_snapshot().bytes).into_owned();
    assert!(
        text.contains("PY=utf-8") && text.contains("LANG=C.UTF-8"),
        "expected UTF-8 env defaults in ConPTY child, got: {text:?}"
    );
}

#[test]
fn input_injection_handles_bracketed_paste_chunk_split_and_plain_line_startup_grace() {
    use std::time::Instant;

    let t0 = Instant::now();
    let quiet = Duration::from_millis(500);
    let grace = Duration::from_millis(1200);

    // 1. BracketedPaste waits for ESC[?2004h even if split across chunks, and obeys quiet window.
    let mut bp_state = TerminalInputState::new(t0);
    assert!(!bp_state.accepts_message_with_mode(
        t0 + Duration::from_secs(5),
        quiet,
        InputDeliveryMode::BracketedPaste,
    ));
    bp_state.observe_output(b"banner \x1b[?20", t0 + Duration::from_millis(100));
    assert!(!bp_state.bracketed_paste());
    bp_state.observe_output(b"04h> ", t0 + Duration::from_millis(200));
    assert!(bp_state.bracketed_paste());
    // Not quiet yet at +500ms from t0 (only 300ms since last output).
    assert!(!bp_state.accepts_message(t0 + Duration::from_millis(500), quiet));
    // Quiet at +700ms (500ms since last output).
    assert!(bp_state.accepts_message(t0 + Duration::from_millis(700), quiet));
    // Disabling bracketed paste stops delivery again.
    bp_state.observe_output(b"\x1b[?2004l", t0 + Duration::from_millis(800));
    assert!(!bp_state.bracketed_paste());
    assert!(!bp_state.accepts_message(t0 + Duration::from_secs(5), quiet));

    // 2. PlainLine mode for generic CLIs that never emit ESC[?2004h waits for startup_grace + quiet
    //    and never starves forever.
    let mut plain_state = TerminalInputState::new(t0);
    let plain_mode = InputDeliveryMode::PlainLine {
        startup_grace: grace,
    };
    plain_state.observe_output(b"ready> ", t0 + Duration::from_millis(100));
    // Quiet at +700ms (600ms since output), but still before 1200ms startup_grace.
    assert!(!plain_state.accepts_message_with_mode(t0 + Duration::from_millis(700), quiet, plain_mode));
    // Past both startup_grace (1200ms) and quiet (500ms) -> ready!
    assert!(plain_state.accepts_message_with_mode(t0 + Duration::from_millis(1300), quiet, plain_mode));
    // Recent user typing resets quiet window.
    plain_state.observe_input(t0 + Duration::from_millis(1250));
    assert!(!plain_state.accepts_message_with_mode(t0 + Duration::from_millis(1400), quiet, plain_mode));
    assert!(plain_state.accepts_message_with_mode(t0 + Duration::from_millis(1800), quiet, plain_mode));

    // 3. Encoding: BracketedPaste wraps in ESC[200~...ESC[201~\r; PlainLine flattens into one safe line + \r.
    let pasted = encode_message_for_mode(
        "line1\n\x1b[201~line2",
        InputDeliveryMode::BracketedPaste,
    );
    assert_eq!(pasted, encode_pasted_message("line1\n\x1b[201~line2"));
    assert_eq!(pasted, b"\x1b[200~line1\rline2\x1b[201~\r");

    let plain = encode_plain_line_message("[MELLOS]\r\nline1\n\x07line2\n");
    assert_eq!(plain, b"[MELLOS] line1 line2\r");
    assert_eq!(plain_state.encode_message("hello\nworld", plain_mode), b"hello world\r");
    // If a PlainLine CLI actually emits ESC[?2004h, state.encode_message upgrades to bracketed paste.
    plain_state.observe_output(b"\x1b[?2004h", t0 + Duration::from_millis(1900));
    assert_eq!(
        plain_state.encode_message("hello\nworld", plain_mode),
        b"\x1b[200~hello\rworld\x1b[201~\r"
    );
}
