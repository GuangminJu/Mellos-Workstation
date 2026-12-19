//! Typing a message into a hosted terminal the way a person pastes one.
//!
//! Modern TUI agent CLIs (`agy`, `claude`, `codex`) announce bracketed-paste support by printing
//! `ESC[?2004h` and withdraw it with `ESC[?2004l`. Inside a bracketed paste, line breaks stay part
//! of the text instead of submitting it, so a multi-line message arrives whole and the final `\r`
//! submits it.
//!
//! Custom (`generic`) CLIs that never enable bracketed paste use [`InputDeliveryMode::PlainLine`],
//! waiting for a startup grace window plus quiet time and sending one sanitized line followed by
//! `\r` so queued envelopes never starve forever.

use std::time::{Duration, Instant};

const PASTE_ON: &[u8] = b"\x1b[?2004h";
const PASTE_OFF: &[u8] = b"\x1b[?2004l";
const PASTE_BEGIN: &[u8] = b"\x1b[200~";
const PASTE_END: &[u8] = b"\x1b[201~";

/// How Mellos determines readiness and encodes injected messages for a hosted terminal.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InputDeliveryMode {
    /// Waits for `ESC[?2004h` + `quiet` and wraps payloads in `ESC[200~...ESC[201~\r`.
    BracketedPaste,
    /// For non-bracketed-paste CLIs (e.g. `generic`): waits for `startup_grace` since terminal
    /// creation plus `quiet`, then sends a single sanitized line + `\r` (unless the CLI actually
    /// enabled bracketed paste, in which case bracketed paste is used).
    PlainLine { startup_grace: Duration },
}

/// What the injector has learned about a terminal from its output and its keyboard input.
#[derive(Debug, Clone)]
pub struct TerminalInputState {
    started_at: Instant,
    bracketed_paste: bool,
    last_activity: Instant,
    /// The end of the previous output chunk, so a mode switch split across chunks is seen.
    tail: Vec<u8>,
}

impl TerminalInputState {
    #[must_use]
    pub fn new(now: Instant) -> Self {
        Self {
            started_at: now,
            bracketed_paste: false,
            last_activity: now,
            tail: Vec::new(),
        }
    }

    /// Records terminal output: the program is active, and may have switched paste mode.
    pub fn observe_output(&mut self, bytes: &[u8], now: Instant) {
        self.last_activity = now;
        let mut scan = std::mem::take(&mut self.tail);
        scan.extend_from_slice(bytes);
        if let Some(mode) = last_paste_mode_switch(&scan) {
            self.bracketed_paste = mode;
        }
        let keep = scan.len().saturating_sub(PASTE_ON.len() - 1);
        self.tail = scan.split_off(keep);
    }

    /// Records input written to the terminal at `at`; a message must not interleave with typing.
    pub fn observe_input(&mut self, at: Instant) {
        self.last_activity = self.last_activity.max(at);
    }

    /// The terminal accepts a whole message in `BracketedPaste` mode when it has enabled
    /// bracketed paste and neither the program nor the person has done anything for `quiet`.
    #[must_use]
    pub fn accepts_message(&self, now: Instant, quiet: Duration) -> bool {
        self.accepts_message_with_mode(now, quiet, InputDeliveryMode::BracketedPaste)
    }

    /// Readiness check parameterized by [`InputDeliveryMode`].
    #[must_use]
    pub fn accepts_message_with_mode(
        &self,
        now: Instant,
        quiet: Duration,
        mode: InputDeliveryMode,
    ) -> bool {
        let is_quiet = now.duration_since(self.last_activity) >= quiet;
        if !is_quiet {
            return false;
        }
        match mode {
            InputDeliveryMode::BracketedPaste => self.bracketed_paste,
            InputDeliveryMode::PlainLine { startup_grace } => {
                self.bracketed_paste || now.duration_since(self.started_at) >= startup_grace
            }
        }
    }

    /// Encodes `text` according to `mode` (preferring bracketed paste whenever the terminal
    /// actually enabled `ESC[?2004h`).
    #[must_use]
    pub fn encode_message(&self, text: &str, mode: InputDeliveryMode) -> Vec<u8> {
        if self.bracketed_paste || matches!(mode, InputDeliveryMode::BracketedPaste) {
            encode_pasted_message(text)
        } else {
            encode_plain_line_message(text)
        }
    }

    #[must_use]
    pub const fn bracketed_paste(&self) -> bool {
        self.bracketed_paste
    }
}

fn last_paste_mode_switch(bytes: &[u8]) -> Option<bool> {
    let on = rfind(bytes, PASTE_ON);
    let off = rfind(bytes, PASTE_OFF);
    match (on, off) {
        (Some(a), Some(b)) => Some(a > b),
        (Some(_), None) => Some(true),
        (None, Some(_)) => Some(false),
        (None, None) => None,
    }
}

fn rfind(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack.windows(needle.len()).rposition(|w| w == needle)
}

/// Encodes `text` as one bracketed paste followed by Enter. Line breaks become `\r`, as a
/// terminal sends them, and any paste delimiters inside the text are removed so the text
/// cannot end the paste early.
#[must_use]
pub fn encode_pasted_message(text: &str) -> Vec<u8> {
    let cleaned = text
        .replace("\x1b[200~", "")
        .replace("\x1b[201~", "")
        .replace("\r\n", "\n")
        .replace('\n', "\r");
    let mut out = Vec::with_capacity(cleaned.len() + PASTE_BEGIN.len() + PASTE_END.len() + 1);
    out.extend_from_slice(PASTE_BEGIN);
    out.extend_from_slice(cleaned.as_bytes());
    out.extend_from_slice(PASTE_END);
    out.push(b'\r');
    out
}

/// Encodes `text` for a plain line-oriented CLI that does not support bracketed paste.
/// Collapses CR/LF and strips raw control bytes / escape characters so multi-line envelopes
/// submit cleanly as a single line terminated by `\r`.
#[must_use]
pub fn encode_plain_line_message(text: &str) -> Vec<u8> {
    let stripped = text.replace("\x1b[200~", "").replace("\x1b[201~", "");
    let mut single_line = String::with_capacity(stripped.len() + 1);
    let mut last_was_space = false;
    for ch in stripped.chars() {
        if matches!(ch, '\r' | '\n' | '\t') {
            if !last_was_space && !single_line.is_empty() {
                single_line.push(' ');
                last_was_space = true;
            }
        } else if !ch.is_control() {
            single_line.push(ch);
            last_was_space = ch == ' ';
        }
    }
    let trimmed = single_line.trim_end();
    let mut out = Vec::with_capacity(trimmed.len() + 1);
    out.extend_from_slice(trimmed.as_bytes());
    out.push(b'\r');
    out
}

/// Encodes `text` strictly according to `mode` without inspecting live terminal state.
#[must_use]
pub fn encode_message_for_mode(text: &str, mode: InputDeliveryMode) -> Vec<u8> {
    match mode {
        InputDeliveryMode::BracketedPaste => encode_pasted_message(text),
        InputDeliveryMode::PlainLine { .. } => encode_plain_line_message(text),
    }
}
