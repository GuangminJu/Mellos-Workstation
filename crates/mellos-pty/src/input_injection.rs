//! Typing a message into a hosted terminal the way a person pastes one.
//!
//! The terminal program announces bracketed-paste support by printing `ESC[?2004h` (alone or
//! inside a compound DEC private mode sequence such as `ESC[?1000;2004h`) and withdraws it
//! with `ESC[?2004l`. Inside a bracketed paste, line breaks stay part of the text instead of
//! submitting it, so a multi-line message arrives whole. Without that mode a message would be
//! cut into one submission per line, so injection waits until the program has enabled it.
//!
//! Enter is written separately, by the caller, once the program has taken the paste in: a
//! person also presses Enter after the paste has landed.

use std::time::{Duration, Instant};

use crate::private_modes::{BRACKETED_PASTE_MODE, PrivateModeScanner};
use crate::program_status::ProgramStatus;

const PASTE_BEGIN: &[u8] = b"\x1b[200~";
const PASTE_END: &[u8] = b"\x1b[201~";

/// Enter, which submits what is in the program's input box.
pub const SUBMIT: &[u8] = b"\r";

/// What the injector has learned about a terminal's paste mode and input/output activity.
///
/// Program status (`OSC 7501`) is tracked losslessly by `PtySession` and passed in explicitly
/// to [`Self::takes_typed_message`] rather than re-parsed from potentially lagged output chunks.
#[derive(Debug, Clone)]
pub struct TerminalInputState {
    bracketed_paste: bool,
    last_activity: Instant,
    last_output: Option<Instant>,
    modes: PrivateModeScanner,
}

impl TerminalInputState {
    #[must_use]
    pub fn new(now: Instant) -> Self {
        Self {
            bracketed_paste: false,
            last_activity: now,
            last_output: None,
            modes: PrivateModeScanner::default(),
        }
    }

    /// Discards any partial DEC private mode sequence held across a stream discontinuity
    /// (such as re-subscribing after broadcast lag).
    pub fn reset_stream_boundary(&mut self) {
        self.modes.reset_unfinished();
    }

    /// Records terminal output: the program is active, and may have switched paste mode.
    pub fn observe_output(&mut self, bytes: &[u8], now: Instant) {
        self.last_activity = now;
        self.last_output = Some(now);
        self.modes.scan(bytes, |switch| {
            if switch.mode == BRACKETED_PASTE_MODE {
                self.bracketed_paste = switch.on;
            }
        });
    }

    /// Whether what is typed now reaches the program's input box whole: it has enabled
    /// bracketed paste and the lossless `program_status` does not say it is stopped on a
    /// question, where the typed text would be taken as the answer.
    #[must_use]
    pub const fn takes_typed_message(&self, program_status: ProgramStatus) -> bool {
        self.bracketed_paste && !program_status.is_blocked()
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
    use std::time::{Duration, Instant};

    use super::{
        PASTE_BEGIN, PASTE_END, TerminalInputState, encode_pasted_message, is_typed_input,
    };
    use crate::program_status::{ProgramState, ProgramStatus};

    #[test]
    fn pasted_text_cannot_end_its_own_paste() {
        let encoded = encode_pasted_message("a\x1b[20\x1b[201~1~\rb\nc");
        let body = &encoded[PASTE_BEGIN.len()..encoded.len() - PASTE_END.len()];
        assert_eq!(body, b"a[20[201~1~\rb\rc");
    }

    #[test]
    fn compound_and_split_private_modes_toggle_bracketed_paste() {
        let t0 = Instant::now();
        let mut state = TerminalInputState::new(t0);
        assert!(!state.bracketed_paste());
        assert!(!state.takes_typed_message(ProgramStatus::Unreported));

        state.observe_output(b"ready\x1b[?1000;20", t0);
        assert!(!state.bracketed_paste());
        state.observe_output(b"04;1006h", t0 + Duration::from_millis(10));
        assert!(state.bracketed_paste());
        assert!(state.takes_typed_message(ProgramStatus::Unreported));

        state.observe_output(b"\x1b[?1000;2004l", t0 + Duration::from_millis(20));
        assert!(!state.bracketed_paste());
        assert!(!state.takes_typed_message(ProgramStatus::Unreported));
    }

    #[test]
    fn reset_stream_boundary_prevents_partial_mode_splice_across_lag() {
        let t0 = Instant::now();
        let mut state = TerminalInputState::new(t0);
        state.observe_output(b"noise\x1b[?20", t0);
        state.reset_stream_boundary();
        state.observe_output(b"04h", t0 + Duration::from_millis(10));
        assert!(!state.bracketed_paste());
    }

    #[test]
    fn takes_typed_message_gates_on_explicit_program_status() {
        let t0 = Instant::now();
        let mut state = TerminalInputState::new(t0);
        state.observe_output(b"\x1b[?2004h", t0);

        assert!(state.takes_typed_message(ProgramStatus::Unreported));
        assert!(state.takes_typed_message(ProgramStatus::Cleared));
        assert!(state.takes_typed_message(ProgramStatus::Reported(ProgramState::Idle)));
        assert!(state.takes_typed_message(ProgramStatus::Reported(ProgramState::Working)));
        assert!(!state.takes_typed_message(ProgramStatus::Reported(ProgramState::Blocked)));
    }

    #[test]
    fn quiet_window_and_draw_tracking_respect_output_and_input_activity() {
        let t0 = Instant::now();
        let mut state = TerminalInputState::new(t0);
        state.observe_output(b"\x1b[?2004h", t0);
        assert!(!state.drew_after(t0));
        assert!(
            !state.accepts_message(t0 + Duration::from_millis(400), Duration::from_millis(500))
        );
        assert!(state.accepts_message(t0 + Duration::from_millis(500), Duration::from_millis(500)));

        state.observe_input(t0 + Duration::from_millis(450));
        assert!(
            !state.accepts_message(t0 + Duration::from_millis(900), Duration::from_millis(500))
        );
        assert!(state.accepts_message(t0 + Duration::from_millis(950), Duration::from_millis(500)));

        state.observe_output(b"echo", t0 + Duration::from_millis(500));
        assert!(state.drew_after(t0 + Duration::from_millis(450)));
    }

    #[test]
    fn typed_input_distinguishes_user_text_and_paste_from_terminal_replies() {
        assert!(is_typed_input(b"a"));
        assert!(is_typed_input(b"\r"));
        assert!(is_typed_input(b"\x1b[200~hello\x1b[201~"));
        assert!(!is_typed_input(b"\x1b[1;1R"));
        assert!(!is_typed_input(b"\x1b[A"));
        assert!(!is_typed_input(b""));
    }
}
