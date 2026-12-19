# Charter: Windows ConPTY & Fan-Out Engine (`crates/mellos-pty`)

## 1. Core Mission
Host live Windows ConPTY sessions via `portable-pty`, enforce Win32 Job Object process-tree cleanup (`JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE`), maintain a fixed 512 KB UTF-8-aligned `RingBuffer` for instant reconnect replay, guarantee idempotent shutdown (`Running -> Stopping -> Stopped`), and provide multi-client atomic snapshot + `tokio::sync::broadcast` fan-out.

## 2. Non-Goals & Hard Boundaries
- NEVER inject simulated keystrokes for agent-to-agent control traffic and NEVER scrape PTY bytes with regex to infer governance state.
- Any required Win32 `unsafe` FFI MUST remain strictly localized inside `src/job_object.rs` with explicit `SAFETY:` comments and zero raw pointers in public APIs.

## 3. External Contracts & Core Invariants
- Control frames (`ReplayBegin`, `ReplayEnd`, `PtyExited`, `PtyError`, `Resize`, `RequestReplay`, `Ping`, `Pong`) strictly match `docs/plans/wire-protocol.md` §4.2 (including `PtyExited.exit_code: Option<i32>` and single-source UTF-8-aligned replay byte count).
- `SecretEnvEntry` redacts `Debug`, exposes no `Display`/`Serialize`, and scrubs memory on `Drop`.
- Startup DSR (`\x1b[6n`) handshake prevents headless ConPTY stalls without leaking phantom responses.

## 4. Anti-Corruption & Red-Alert Lines
- Raise a Red thought (`share_thought(level="red")`) immediately if zombie child processes can leak, double-close races appear in shutdown, or `unsafe` spreads outside `job_object.rs`.
