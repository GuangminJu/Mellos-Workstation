use std::num::NonZeroUsize;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use mellos_pty::initial_dsr::InitialDsrFilter;
#[cfg(windows)]
use mellos_pty::job_object::JobObject;
#[cfg(windows)]
use mellos_pty::program_status::{ProgramState, ProgramStatus, ProgramStatusEvent};
#[cfg(windows)]
use mellos_pty::protocol::PtyId;
use mellos_pty::protocol::{
    MAX_PTY_COLS, MAX_PTY_ROWS, MIN_PTY_COLS, MIN_PTY_ROWS, PtyClientControlFrame, PtyDimensions,
    PtyExitInfo, PtyExitReason, PtyServerControlFrame,
};
#[cfg(windows)]
use mellos_pty::registry::PtyRegistry;
use mellos_pty::ring_buffer::{DEFAULT_RING_CAPACITY_BYTES, RingBuffer};
#[cfg(windows)]
use mellos_pty::session::PtySession;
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
    assert_eq!(
        PtyDimensions::clamped(5, 1),
        PtyDimensions::parse(MIN_PTY_COLS, MIN_PTY_ROWS).unwrap()
    );
    assert_eq!(
        PtyDimensions::clamped(999, 999),
        PtyDimensions::parse(MAX_PTY_COLS, MAX_PTY_ROWS).unwrap()
    );
    assert!(PtyDimensions::parse(19, 24).is_err());
    assert!(PtyDimensions::parse(80, 4).is_err());

    let parsed =
        PtyClientControlFrame::parse_json(r#"{"type":"Resize","cols":120,"rows":36}"#).unwrap();
    assert_eq!(
        parsed,
        PtyClientControlFrame::Resize {
            cols: 120,
            rows: 36
        }
    );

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
async fn wait_for_exit(
    exit_rx: &mut tokio::sync::watch::Receiver<Option<PtyExitInfo>>,
    timeout: Duration,
    context: &str,
) -> PtyExitInfo {
    tokio::time::timeout(timeout, async {
        while exit_rx.borrow().is_none() {
            exit_rx.changed().await.unwrap();
        }
    })
    .await
    .expect(context);
    exit_rx.borrow().clone().unwrap()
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
    assert!(
        session.is_job_bound(),
        "live cmd.exe should be bound to Win32 Job Object"
    );
    assert_eq!(session.is_child_in_job(), Some(true));

    // Client 1 attaches immediately (Studio).
    let mut sub_studio = session.subscribe();
    // Write a command and verify Client 1 receives live broadcast bytes.
    session
        .write_user_input(b"echo FANOUT_STAGE_ONE\r\n".to_vec())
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
        .write_user_input(b"echo FANOUT_STAGE_TWO\r\n".to_vec())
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
    assert!(
        session
            .write_user_input(b"echo after\r\n".to_vec())
            .is_err()
    );

    // Waiter observes exit after Job Object termination.
    let mut exit_rx = session.watch_exit();
    let exit = wait_for_exit(
        &mut exit_rx,
        Duration::from_secs(5),
        "Terminated process should publish exit notification",
    )
    .await;
    assert_eq!(exit.reason, PtyExitReason::ShutdownRequested);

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
fn a_bare_program_name_resolves_to_the_file_with_a_program_extension() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("codex"), "#!/bin/sh\n").unwrap();
    std::fs::write(dir.path().join("codex.cmd"), "@echo off\r\n").unwrap();
    let search_path = std::env::join_paths([dir.path()]).unwrap();

    assert_eq!(
        mellos_pty::program_path::find_program("codex", &search_path, ".EXE;.CMD"),
        Some(dir.path().join("codex.cmd"))
    );
    assert_eq!(
        mellos_pty::program_path::find_program("absent", &search_path, ".EXE;.CMD"),
        None
    );
    assert_eq!(
        mellos_pty::program_path::find_program("C:/tools/agent.exe", &search_path, ".EXE"),
        Some(std::path::PathBuf::from("C:/tools/agent.exe"))
    );
}

#[test]
fn windows_extension_precedence_and_on_disk_casing_are_preserved() {
    let dir = tempfile::tempdir().unwrap();
    let missing_dir = dir.path().join("does-not-exist");
    std::fs::write(dir.path().join("Codex.Cmd"), "@echo off\r\n").unwrap();
    std::fs::write(dir.path().join("codex.exe"), "binary").unwrap();
    let search_path = std::env::join_paths([missing_dir.as_path(), dir.path()]).unwrap();

    assert_eq!(
        mellos_pty::program_path::find_program("codex", &search_path, ".EXE;.CMD"),
        Some(dir.path().join("codex.exe"))
    );
    assert_eq!(
        mellos_pty::program_path::find_program("codex", &search_path, ".CMD;.EXE"),
        Some(dir.path().join("Codex.Cmd"))
    );
    assert_eq!(
        mellos_pty::program_path::find_program("tool.exe", &search_path, ".EXE;.CMD"),
        Some(std::path::PathBuf::from("tool.exe"))
    );
}

#[test]
fn posix_bare_program_lookup_resolves_executables_and_dotted_names() {
    #[cfg(unix)]
    use std::os::unix::fs::PermissionsExt;

    let first_dir = tempfile::tempdir().unwrap();
    let second_dir = tempfile::tempdir().unwrap();
    let missing_dir = first_dir.path().join("missing");

    let bare = second_dir.path().join("my-shell");
    let dotted = second_dir.path().join("python3.11");
    std::fs::write(&bare, "#!/bin/sh\n").unwrap();
    std::fs::write(&dotted, "#!/bin/sh\n").unwrap();

    #[cfg(unix)]
    {
        std::fs::set_permissions(&bare, std::fs::Permissions::from_mode(0o755)).unwrap();
        std::fs::set_permissions(&dotted, std::fs::Permissions::from_mode(0o755)).unwrap();
    }

    let search_path =
        std::env::join_paths([missing_dir.as_path(), first_dir.path(), second_dir.path()]).unwrap();

    assert_eq!(
        mellos_pty::program_path::find_program("my-shell", &search_path, ""),
        Some(bare)
    );
    assert_eq!(
        mellos_pty::program_path::find_program("python3.11", &search_path, ""),
        Some(dotted)
    );
    assert_eq!(
        mellos_pty::program_path::find_program("absent", &search_path, ""),
        None
    );
}

#[cfg(unix)]
#[test]
fn unix_bare_program_lookup_requires_execute_bit_and_follows_symlinks() {
    use std::os::unix::fs::{PermissionsExt, symlink};

    let first_dir = tempfile::tempdir().unwrap();
    let second_dir = tempfile::tempdir().unwrap();
    let target_dir = tempfile::tempdir().unwrap();

    // Non-executable file in first_dir should be skipped in favor of executable in second_dir.
    let non_exec = first_dir.path().join("tool");
    std::fs::write(&non_exec, "#!/bin/sh\n").unwrap();
    std::fs::set_permissions(&non_exec, std::fs::Permissions::from_mode(0o644)).unwrap();

    let exec = second_dir.path().join("tool");
    std::fs::write(&exec, "#!/bin/sh\n").unwrap();
    std::fs::set_permissions(&exec, std::fs::Permissions::from_mode(0o755)).unwrap();

    // Directory with the same name as a program must be skipped.
    std::fs::create_dir(first_dir.path().join("subdir-cmd")).unwrap();

    // Symlink to an executable file should resolve; broken symlink should be skipped.
    let target_bin = target_dir.path().join("real-sh");
    std::fs::write(&target_bin, "#!/bin/sh\n").unwrap();
    std::fs::set_permissions(&target_bin, std::fs::Permissions::from_mode(0o755)).unwrap();

    let valid_link = first_dir.path().join("sh-link");
    symlink(&target_bin, &valid_link).unwrap();

    let broken_link = first_dir.path().join("broken-link");
    symlink(target_dir.path().join("nonexistent"), &broken_link).unwrap();

    let search_path = std::env::join_paths([first_dir.path(), second_dir.path()]).unwrap();

    assert_eq!(
        mellos_pty::program_path::find_program("tool", &search_path, ""),
        Some(exec)
    );
    assert_eq!(
        mellos_pty::program_path::find_program("subdir-cmd", &search_path, ""),
        None
    );
    assert_eq!(
        mellos_pty::program_path::find_program("sh-link", &search_path, ""),
        Some(valid_link)
    );
    assert_eq!(
        mellos_pty::program_path::find_program("broken-link", &search_path, ""),
        None
    );
}

#[test]
fn a_screen_drawn_with_cursor_moves_reads_as_its_rows_of_text() {
    use mellos_pty::protocol::PtyDimensions;
    let drawn =
        b"junk\x1b[2J\x1b[1;1HTrust this folder?\x1b[3;3H1. Trust\x1b[4;3H2. Quit\x1b[1;7Hthat";
    assert_eq!(
        mellos_pty::screen_text::screen_text(drawn, PtyDimensions::parse(40, 10).unwrap()),
        "Trust that folder?\n\n  1. Trust\n  2. Quit"
    );
}

#[test]
fn keys_are_read_by_name_or_as_one_character() {
    use mellos_pty::terminal_key::TerminalKey;
    let typed = |given: &str| -> Vec<u8> {
        TerminalKey::parse_typed(given)
            .unwrap()
            .into_iter()
            .flat_map(TerminalKey::input_bytes)
            .collect()
    };
    assert_eq!(typed("Enter"), b"\r");
    assert_eq!(typed("down"), b"\x1b[B");
    assert_eq!(typed("2"), b"2");
    assert_eq!(typed("/model sonnet"), b"/model sonnet");
    assert!(TerminalKey::parse_typed("").is_err());
    assert!(TerminalKey::parse_typed("\u{1b}").is_err());
}

#[cfg(windows)]
#[tokio::test]
async fn program_input_and_failed_writes_do_not_pollute_timestamps() {
    let spec = SpawnSpec::new("cmd.exe").unwrap().with_args(["/Q", "/K"]);
    let session = PtySession::spawn(PtyId::parse("pty_input_ts").unwrap(), &spec).unwrap();

    assert_eq!(session.last_input_at(), None);
    assert_eq!(session.last_typed_at(), None);

    // Empty writes are no-ops and do not set timestamps.
    session.write_user_input(Vec::new()).unwrap();
    session.write_program_input(Vec::new()).unwrap();
    assert_eq!(session.last_input_at(), None);
    assert_eq!(session.last_typed_at(), None);

    // Programmatic input records activity but must not mark the terminal as user-typed.
    session
        .write_program_input(b"echo PROG\r\n".to_vec())
        .unwrap();
    assert!(session.last_input_at().is_some());
    assert_eq!(session.last_typed_at(), None);

    // Terminal emulator ESC reply through user channel is not typed input either.
    session.write_user_input(b"\x1b[1;1R".to_vec()).unwrap();
    assert_eq!(session.last_typed_at(), None);

    // Actual user-typed input sets last_typed_at.
    session.write_user_input(b"\r".to_vec()).unwrap();
    let typed_before_shutdown = session.last_typed_at().expect("typed timestamp set");
    let input_before_shutdown = session.last_input_at().expect("input timestamp set");

    let _ = session.shutdown();

    // Failed writes after shutdown must leave timestamps completely untouched.
    std::thread::sleep(Duration::from_millis(5));
    assert!(session.write_user_input(b"late\r".to_vec()).is_err());
    assert!(session.write_program_input(b"late\r".to_vec()).is_err());
    assert_eq!(session.last_typed_at(), Some(typed_before_shutdown));
    assert_eq!(session.last_input_at(), Some(input_before_shutdown));
}

#[cfg(windows)]
#[tokio::test]
async fn dropping_last_session_handle_shuts_down_child_without_explicit_shutdown() {
    let spec = SpawnSpec::new("cmd.exe").unwrap().with_args(["/Q", "/K"]);
    let session = PtySession::spawn(PtyId::parse("pty_drop_raii").unwrap(), &spec).unwrap();
    let child_pid = session.child_pid().unwrap();
    let mut exit_rx = session.watch_exit();

    // Dropping the only external Arc<PtySession> must trigger PtySession::drop because the
    // waiter thread does not hold a strong Arc<PtySession>.
    drop(session);

    tokio::time::timeout(Duration::from_secs(5), async {
        while exit_rx.borrow().is_none() {
            exit_rx.changed().await.unwrap();
        }
    })
    .await
    .expect("Dropping PtySession should terminate the child and notify exit watchers");

    assert_eq!(
        exit_rx.borrow().as_ref().unwrap().reason,
        PtyExitReason::ShutdownRequested
    );

    let probe_job = JobObject::create_kill_on_close().unwrap();
    assert!(
        matches!(probe_job.is_process_assigned(child_pid), Err(_) | Ok(false)),
        "child process {child_pid} must not linger after PtySession drop"
    );
}

#[cfg(windows)]
#[tokio::test]
async fn dropping_registry_shuts_down_all_registered_sessions() {
    let spec = SpawnSpec::new("cmd.exe").unwrap().with_args(["/Q", "/K"]);
    let (child_pid, mut exit_rx) = {
        let registry = PtyRegistry::new();
        let session = registry.spawn_session(&spec).unwrap();
        (session.child_pid().unwrap(), session.watch_exit())
    };

    tokio::time::timeout(Duration::from_secs(5), async {
        while exit_rx.borrow().is_none() {
            exit_rx.changed().await.unwrap();
        }
    })
    .await
    .expect("Dropping PtyRegistry should shut down live sessions");

    assert_eq!(
        exit_rx.borrow().as_ref().unwrap().reason,
        PtyExitReason::ShutdownRequested
    );

    let probe_job = JobObject::create_kill_on_close().unwrap();
    assert!(
        matches!(probe_job.is_process_assigned(child_pid), Err(_) | Ok(false)),
        "child process {child_pid} must not linger after PtyRegistry drop"
    );
}

#[cfg(windows)]
#[tokio::test]
async fn concurrent_resizes_serialize_cleanly() {
    let spec = SpawnSpec::new("cmd.exe").unwrap().with_args(["/Q", "/K"]);
    let session = PtySession::spawn(PtyId::parse("pty_resize_race").unwrap(), &spec).unwrap();

    let targets = [
        PtyDimensions::clamped(80, 24),
        PtyDimensions::clamped(100, 30),
        PtyDimensions::clamped(132, 42),
        PtyDimensions::clamped(90, 28),
    ];

    let mut handles = Vec::new();
    for target in targets {
        let s = Arc::clone(&session);
        handles.push(std::thread::spawn(move || {
            for _ in 0..5 {
                s.resize(target).unwrap();
            }
        }));
    }
    for handle in handles {
        handle.join().unwrap();
    }

    assert!(targets.contains(&session.dimensions()));
    let _ = session.shutdown();
}

#[cfg(windows)]
#[tokio::test]
async fn real_conpty_streams_ordered_lossless_osc7501_status_across_ring_wrap() {
    // Small ring buffer (128 bytes) guarantees intermediate output rotates OSC 7501 out of the
    // replay buffer while the lossless reader-thread status channel retains every transition.
    let ps_script = concat!(
        "[Console]::Write(",
        "[char]27 + ']7501;state=working:app=antigravity' + [char]7",
        " + [char]27 + ']7501;state=blocked:kind=permission' + [char]27 + '\\'",
        " + ('X' * 512)",
        " + [char]27 + ']7501;state=done' + [char]7",
        " + [char]27 + ']7501;state=clear' + [char]7",
        " + ('Y' * 512)",
        ")"
    );
    let spec = SpawnSpec::new("powershell.exe")
        .unwrap()
        .with_args(["-NoProfile", "-Command", ps_script])
        .with_ring_capacity(NonZeroUsize::new(128).unwrap());

    let session = PtySession::spawn(PtyId::parse("pty_osc7501_live").unwrap(), &spec).unwrap();
    let mut status_sub = session.subscribe_program_status();
    let mut exit_rx = session.watch_exit();

    let exit = wait_for_exit(
        &mut exit_rx,
        Duration::from_secs(10),
        "PowerShell OSC 7501 emitter should exit within timeout",
    )
    .await;
    assert_eq!(exit.reason, PtyExitReason::ProcessExited);

    // Collect every status event from initial state + ordered broadcast stream.
    let mut events = Vec::new();
    match status_sub.initial {
        ProgramStatus::Unreported => {}
        ProgramStatus::Reported(state) => events.push(ProgramStatusEvent::Reported(state)),
        ProgramStatus::Cleared => events.push(ProgramStatusEvent::Cleared),
    }
    while let Ok(ev) = status_sub.events.try_recv() {
        events.push(ev.event);
    }

    assert_eq!(
        events,
        vec![
            ProgramStatusEvent::Reported(ProgramState::Working),
            ProgramStatusEvent::Reported(ProgramState::Blocked),
            ProgramStatusEvent::Reported(ProgramState::Done),
            ProgramStatusEvent::Cleared,
        ]
    );
    assert_eq!(session.program_status(), ProgramStatus::Cleared);
    assert_eq!(
        *session.watch_program_status().borrow(),
        ProgramStatus::Cleared
    );
    assert!(session.replay_snapshot().truncated);
}
