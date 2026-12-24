/// The longest report the protocol allows.
const LONGEST_REPORT: usize = 4096;
const REPORT_START: &[u8] = b"\x1b]7501;";

/// What a program says it is doing, in a Program Status report (`OSC 7501 ; key=value : … ST`).
/// Antigravity's `agy` sends them when `AGY_CLI_OSC7501=on` is in its environment.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProgramState {
    /// At its input line with nothing running.
    Idle,
    Working,
    /// Stopped on a question only a person at the terminal can answer: a permission, a choice,
    /// a sign-in.
    Blocked,
    /// Finished a turn; at its input line.
    Done,
    /// Failed and stopped.
    Error,
}

/// One status transition emitted by a program via `OSC 7501`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProgramStatusEvent {
    /// The program reported a concrete state.
    Reported(ProgramState),
    /// The program explicitly withdrew its previous status (`state=clear`).
    Cleared,
}

/// Current status of a program as observed from its `OSC 7501` reports.
///
/// Explicitly distinguishes a program that has never emitted a status report from one that
/// actively withdrew its previous state with `state=clear`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum ProgramStatus {
    /// No `OSC 7501` status report has been observed yet.
    #[default]
    Unreported,
    /// The latest observed report carried a concrete state.
    Reported(ProgramState),
    /// The latest observed report withdrew the prior state via `state=clear`.
    Cleared,
}

impl ProgramStatus {
    /// The reported `ProgramState`, or `None` when unreported or explicitly cleared.
    #[must_use]
    pub const fn state(self) -> Option<ProgramState> {
        match self {
            Self::Reported(state) => Some(state),
            Self::Unreported | Self::Cleared => None,
        }
    }

    /// Whether the program currently reports itself stopped on a question for a person.
    #[must_use]
    pub const fn is_blocked(self) -> bool {
        matches!(self, Self::Reported(ProgramState::Blocked))
    }
}

impl ProgramStatusEvent {
    fn parse(value: &[u8]) -> Option<Self> {
        match value {
            b"idle" => Some(Self::Reported(ProgramState::Idle)),
            b"working" => Some(Self::Reported(ProgramState::Working)),
            b"blocked" => Some(Self::Reported(ProgramState::Blocked)),
            b"done" => Some(Self::Reported(ProgramState::Done)),
            b"error" => Some(Self::Reported(ProgramState::Error)),
            b"clear" => Some(Self::Cleared),
            _ => None,
        }
    }

    const fn into_status(self) -> ProgramStatus {
        match self {
            Self::Reported(state) => ProgramStatus::Reported(state),
            Self::Cleared => ProgramStatus::Cleared,
        }
    }
}

/// Streaming parser following a program's `OSC 7501` status reports through its output.
#[derive(Debug, Clone, Default)]
pub struct ProgramStatusReader {
    status: ProgramStatus,
    /// The end of the output seen so far when it may be the start of a report.
    unfinished: Vec<u8>,
}

impl ProgramStatusReader {
    /// Current status, distinguishing `Unreported` from explicit `Cleared`.
    #[must_use]
    pub const fn status(&self) -> ProgramStatus {
        self.status
    }

    /// What the program last reported as a concrete state; `None` when unreported or cleared.
    #[must_use]
    pub const fn latest(&self) -> Option<ProgramState> {
        self.status.state()
    }

    /// Discards any partial escape sequence held across a stream discontinuity (such as replay
    /// after lag) without altering the last observed `status`.
    pub fn reset_unfinished(&mut self) {
        self.unfinished.clear();
    }

    /// Consumes the next contiguous slice of terminal output, updates `self.status`, and
    /// returns every parsed status transition in exact chronological order.
    pub fn observe(&mut self, output: &[u8]) -> Vec<ProgramStatusEvent> {
        let mut events = Vec::new();
        let mut scan = std::mem::take(&mut self.unfinished);
        scan.extend_from_slice(output);

        let mut rest = scan.as_slice();
        while let Some(start) = find(rest, REPORT_START) {
            let body = &rest[start + REPORT_START.len()..];
            let Some(terminator) = find_terminator(body) else {
                if body.len() <= LONGEST_REPORT {
                    self.unfinished = rest[start..].to_vec();
                }
                return events;
            };
            if let Some(event) = report_of(&body[..terminator.body_end]) {
                self.status = event.into_status();
                events.push(event);
            }
            rest = &body[terminator.next_offset..];
        }
        // The output may end inside the opening of a report.
        let keep = rest.len().min(REPORT_START.len() - 1);
        self.unfinished = rest[rest.len() - keep..].to_vec();
        events
    }
}

struct Terminator {
    body_end: usize,
    next_offset: usize,
}

/// Finds the OSC terminator: BEL (`0x07`), 7-bit ST (`ESC \`), an interrupting `ESC`,
/// 8-bit C1 ST (`0x9c` after ASCII), or UTF-8 encoded U+009C (`0xC2 0x9C`).
///
/// A raw `0x9c` byte inside a multi-byte UTF-8 character (e.g. `'在'` = `E5 9C A8`) is not
/// treated as C1 ST.
fn find_terminator(body: &[u8]) -> Option<Terminator> {
    for (idx, &byte) in body.iter().enumerate() {
        match byte {
            0x07 => {
                return Some(Terminator {
                    body_end: idx,
                    next_offset: idx + 1,
                });
            }
            0x1b => {
                let next_offset = if body.get(idx + 1) == Some(&b'\\') {
                    idx + 2
                } else {
                    // Preserve a lone trailing ESC (could open ST or the next OSC in the next
                    // chunk) and any ESC starting an immediately following escape sequence.
                    idx
                };
                return Some(Terminator {
                    body_end: idx,
                    next_offset,
                });
            }
            0x9c => {
                if idx > 0 && body[idx - 1] == 0xc2 {
                    return Some(Terminator {
                        body_end: idx - 1,
                        next_offset: idx + 1,
                    });
                }
                if idx == 0 || body[idx - 1] < 0x80 {
                    return Some(Terminator {
                        body_end: idx,
                        next_offset: idx + 1,
                    });
                }
            }
            _ => {}
        }
    }
    None
}

/// The `state` of a report's `key=value` pairs (`:` or `;` separated); the last one counts.
fn report_of(pairs: &[u8]) -> Option<ProgramStatusEvent> {
    pairs
        .split(|byte| matches!(byte, b':' | b';'))
        .filter_map(|pair| pair.strip_prefix(b"state="))
        .filter_map(ProgramStatusEvent::parse)
        .next_back()
}

fn find(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack
        .windows(needle.len())
        .position(|window| window == needle)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn single_chunk_emits_all_transitions_in_order_and_distinguishes_clear() {
        let mut reader = ProgramStatusReader::default();
        assert_eq!(reader.status(), ProgramStatus::Unreported);
        assert_eq!(reader.latest(), None);

        let events = reader.observe(
            concat!(
                "\x1b]7501;state=idle:app=antigravity\x07",
                "text",
                "\x1b]7501;state=working:app=antigravity:title=VGl0bGU\x07",
                "\x1b]7501;state=blocked:kind=permission:msg=cm0\x1b\\",
                "\x1b]7501;state=done\x07",
                "\x1b]7501;state=clear\x07",
            )
            .as_bytes(),
        );

        assert_eq!(
            events,
            vec![
                ProgramStatusEvent::Reported(ProgramState::Idle),
                ProgramStatusEvent::Reported(ProgramState::Working),
                ProgramStatusEvent::Reported(ProgramState::Blocked),
                ProgramStatusEvent::Reported(ProgramState::Done),
                ProgramStatusEvent::Cleared,
            ]
        );
        assert_eq!(reader.status(), ProgramStatus::Cleared);
        assert_eq!(reader.latest(), None);
    }

    #[test]
    fn supports_c1_st_utf8_st_semicolon_pairs_and_ignores_utf8_continuation_0x9c() {
        let mut reader = ProgramStatusReader::default();

        // 8-bit C1 ST (0x9c)
        let mut raw = b"\x1b]7501;state=working;app=agy".to_vec();
        raw.push(0x9c);
        // UTF-8 C1 ST (U+009C = 0xC2 0x9C)
        raw.extend_from_slice("\x1b]7501;state=blocked\u{9c}".as_bytes());
        // UTF-8 '在' (E5 9C A8) inside an earlier field must NOT prematurely end the report.
        raw.extend_from_slice("\x1b]7501;note=在:state=error\x07".as_bytes());

        let events = reader.observe(&raw);
        assert_eq!(
            events,
            vec![
                ProgramStatusEvent::Reported(ProgramState::Working),
                ProgramStatusEvent::Reported(ProgramState::Blocked),
                ProgramStatusEvent::Reported(ProgramState::Error),
            ]
        );
        assert_eq!(
            reader.status(),
            ProgramStatus::Reported(ProgramState::Error)
        );
    }

    #[test]
    fn a_report_split_between_two_pieces_of_output_is_read() {
        let mut reader = ProgramStatusReader::default();
        assert_eq!(reader.observe(b"line\x1b]75"), Vec::new());
        assert_eq!(reader.observe(b"01;state=do"), Vec::new());
        assert_eq!(reader.status(), ProgramStatus::Unreported);
        assert_eq!(
            reader.observe(b"ne:app=antigravity\x07"),
            vec![ProgramStatusEvent::Reported(ProgramState::Done)]
        );
        assert_eq!(reader.status(), ProgramStatus::Reported(ProgramState::Done));
    }

    #[test]
    fn split_esc_before_next_report_and_reset_unfinished_work_cleanly() {
        let mut reader = ProgramStatusReader::default();
        // First report ends on an interrupting ESC that starts the next report in the next chunk.
        assert_eq!(
            reader.observe(b"\x1b]7501;state=working\x1b"),
            vec![ProgramStatusEvent::Reported(ProgramState::Working)]
        );
        assert_eq!(
            reader.observe(b"]7501;state=idle\x07"),
            vec![ProgramStatusEvent::Reported(ProgramState::Idle)]
        );

        // Partial sequence discarded across a discontinuity cannot splice into later output.
        assert_eq!(reader.observe(b"\x1b]7501;state=erro"), Vec::new());
        reader.reset_unfinished();
        assert_eq!(reader.observe(b"r\x07"), Vec::new());
        assert_eq!(reader.status(), ProgramStatus::Reported(ProgramState::Idle));
    }
}
