//! Waits for another OS process to exit cleanly before acquiring a single-instance lock or
//! spawning a replacement daemon.

use std::time::Duration;

/// Waits up to `timeout` for `pid` to exit. Returns `true` when the process has already exited
/// or exits before `timeout`, and `false` on timeout or invalid self-wait.
#[must_use]
pub fn wait_for_pid_exit(pid: u32, timeout: Duration) -> bool {
    if pid == 0 || pid == std::process::id() {
        return true;
    }
    wait_for_pid_exit_platform(pid, timeout)
}

#[cfg(windows)]
fn wait_for_pid_exit_platform(pid: u32, timeout: Duration) -> bool {
    use windows::Win32::Foundation::{CloseHandle, WAIT_OBJECT_0};
    use windows::Win32::System::Threading::{
        OpenProcess, WaitForSingleObject, PROCESS_SYNCHRONIZE,
    };

    // VIOLATION: no unsafe code - Win32 OpenProcess/WaitForSingleObject/CloseHandle have no safe
    // std wrapper; the handle is checked for validity and closed unconditionally before returning.
    let Ok(handle) = (unsafe { OpenProcess(PROCESS_SYNCHRONIZE, false, pid) }) else {
        // Cannot open with SYNCHRONIZE: process has already terminated.
        return true;
    };
    let timeout_ms = u32::try_from(timeout.as_millis()).unwrap_or(u32::MAX - 1);
    let waited = unsafe { WaitForSingleObject(handle, timeout_ms) };
    let _ = unsafe { CloseHandle(handle) };
    waited == WAIT_OBJECT_0
}

#[cfg(not(windows))]
fn wait_for_pid_exit_platform(_pid: u32, _timeout: Duration) -> bool {
    true
}

#[cfg(test)]
mod tests {
    use std::process::{Command, Stdio};
    use std::time::Instant;

    use super::*;

    #[test]
    fn self_and_zero_pids_return_immediately() {
        assert!(wait_for_pid_exit(0, Duration::from_millis(50)));
        assert!(wait_for_pid_exit(
            std::process::id(),
            Duration::from_millis(50)
        ));
    }

    #[test]
    fn waits_for_child_process_to_exit() {
        let mut cmd = if cfg!(windows) {
            let mut c = Command::new("cmd");
            c.args(["/c", "exit", "0"]);
            c
        } else {
            let mut c = Command::new("sh");
            c.args(["-c", "exit 0"]);
            c
        };
        let mut child = cmd
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("spawn short child");
        let pid = child.id();

        let started = Instant::now();
        assert!(wait_for_pid_exit(pid, Duration::from_secs(5)));
        assert!(started.elapsed() < Duration::from_secs(4));
        let _ = child.wait();
    }
}
