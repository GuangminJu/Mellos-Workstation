//! Typing a message into a hosted terminal the way a person pastes one.
//!
//! The terminal program announces bracketed-paste support by printing `ESC[?2004h` and
//! withdraws it with `ESC[?2004l`. Inside a bracketed paste, line breaks stay part of the
//! text instead of submitting it, so a multi-line message arrives whole. Without that mode a
//! message would be cut into one submission per line, so injection waits until the program
//! has enabled it.
//!
//! Enter is written separately, by the caller, once the program has taken the paste in: a
//! person also presses Enter after the paste has landed.

use std::time::{Duration, Instant};

use crate::program_status::{ProgramState, ProgramStatusReader};

const PASTE_ON: &[u8] = b"\x1b[?2004h";
const PASTE_OFF: &[u8] = b"\x1b[?2004l";
const PASTE_BEGIN: &[u8] = b"\x1b[200~";
const PASTE_END: &[u8] = b"\x1b[201~";

/// Enter, which submits what is in the program's input box.
pub const SUBMIT: &[u8] = b"\r";

/// What the injector has learned about a terminal from its output and its keyboard input.
#[derive(Debug, Clone)]
pub struct TerminalInputState {
    bracketed_paste: bool,
    last_activity: Instant,
    last_output: Option<Instant>,
    /// The end of the previous output chunk, so a mode switch split across chunks is seen.
    tail: Vec<u8>,
    status: ProgramStatusReader,
}

impl TerminalInputState {
    #[must_use]
    pub fn new(now: Instant) -> Self {
        Self {
            bracketed_paste: false,
            last_activity: now,
            last_output: None,
            tail: Vec::new(),
            status: ProgramStatusReader::default(),
        }
    }

    /// Records terminal output: the program is active, and may have switched paste mode.
    pub fn observe_output(&mut self, bytes: &[u8], now: Instant) {
        self.last_activity = now;
        self.last_output = Some(now);
        self.status.observe(bytes);
        let mut scan = std::mem::take(&mut self.tail);
        scan.extend_from_slice(bytes);
        if let Some(mode) = last_paste_mode_switch(&scan) {
            self.bracketed_paste = mode;
        }
        let keep = scan.len().saturating_sub(PASTE_ON.len() - 1);
        self.tail = scan.split_off(keep);
    }

    /// What the program last reported of itself; `None` for a program that reports nothing.
    #[must_use]
    pub fn program_state(&self) -> Option<ProgramState> {
        self.status.latest()
    }

    /// Whether what is typed now reaches the program's input box whole: it has enabled
    /// bracketed paste and does not say it is stopped on a question, where the typed text
    /// would be taken as the answer.
    #[must_use]
    pub fn takes_typed_message(&self) -> bool {
        self.bracketed_paste && self.status.latest() != Some(ProgramState::Blocked)
    }

    /// Records input written to the terminal at `at`; a message must not interleave with typing.
    pub fn observe_input(&mut self, at: Instant) {
        self.last_activity = self.last_activity.max(at);
    }

    /// The terminal accepts a whole message when it has enabled bracketed paste and neither
    /// the program nor the person has done anything for `quiet`.
    #[must_use]
    pub fn accepts_message(&self, now: Instant, quiet: Duration) -> bool {
        self.bracketed_paste && now.duration_since(self.last_activity) >= quiet
    }

    /// Whether the program has drawn anything after `at`.
    #[must_use]
    pub fn drew_after(&self, at: Instant) -> bool {
        self.last_output.is_some_and(|drawn| drawn > at)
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

/// Whether `bytes`, written to the terminal as input, is a person typing (text, Enter, a paste)
/// rather than the terminal emulator answering the program's queries (cursor position, device
/// attributes), which it writes as input starting with `ESC`. Arrow keys also start with `ESC`;
/// a choice made with them is confirmed by Enter, which counts.
#[must_use]
pub fn is_typed_input(bytes: &[u8]) -> bool {
    bytes.starts_with(PASTE_BEGIN) || bytes.first().is_some_and(|b| *b != 0x1b)
}

/// Encodes `text` as one bracketed paste. Line breaks become `\r`, as a
/// terminal sends them. Every other control character except tab is dropped: a paste
/// delimiter starts with `ESC`, so text without one cannot end the paste early.
#[must_use]
pub fn encode_pasted_message(text: &str) -> Vec<u8> {
    let cleaned: String = text
        .replace("\r\n", "\n")
        .chars()
        .filter_map(|ch| match ch {
            '\n' | '\r' => Some('\r'),
            '\t' => Some('\t'),
            other if other.is_control() => None,
            other => Some(other),
        })
        .collect();
    let mut out = Vec::with_capacity(cleaned.len() + PASTE_BEGIN.len() + PASTE_END.len());
    out.extend_from_slice(PASTE_BEGIN);
    out.extend_from_slice(cleaned.as_bytes());
    out.extend_from_slice(PASTE_END);
    out
}

#[cfg(test)]
mod tests {
    use super::{PASTE_BEGIN, PASTE_END, encode_pasted_message};

    #[test]
    fn pasted_text_cannot_end_its_own_paste() {
        let encoded = encode_pasted_message("a\x1b[20\x1b[201~1~\rb\nc");
        let body = &encoded[PASTE_BEGIN.len()..encoded.len() - PASTE_END.len()];
        assert_eq!(body, b"a[20[201~1~\rb\rc");
    }
}
