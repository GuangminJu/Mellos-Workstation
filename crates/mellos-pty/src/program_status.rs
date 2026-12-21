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

/// What one report says.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Report {
    State(ProgramState),
    /// The program withdraws what it reported.
    Clear,
}

impl Report {
    fn parse(value: &[u8]) -> Option<Self> {
        match value {
            b"idle" => Some(Self::State(ProgramState::Idle)),
            b"working" => Some(Self::State(ProgramState::Working)),
            b"blocked" => Some(Self::State(ProgramState::Blocked)),
            b"done" => Some(Self::State(ProgramState::Done)),
            b"error" => Some(Self::State(ProgramState::Error)),
            b"clear" => Some(Self::Clear),
            _ => None,
        }
    }
}

/// Follows a program's status reports through its output.
#[derive(Debug, Clone, Default)]
pub struct ProgramStatusReader {
    latest: Option<ProgramState>,
    /// The end of the output seen so far when it may be the start of a report.
    unfinished: Vec<u8>,
}

impl ProgramStatusReader {
    /// What the program last said; `None` when it never reported or withdrew its report.
    #[must_use]
    pub fn latest(&self) -> Option<ProgramState> {
        self.latest
    }

    pub fn observe(&mut self, output: &[u8]) {
        let mut scan = std::mem::take(&mut self.unfinished);
        scan.extend_from_slice(output);

        let mut rest = scan.as_slice();
        while let Some(start) = find(rest, REPORT_START) {
            let body = &rest[start + REPORT_START.len()..];
            let Some(end) = body.iter().position(|byte| matches!(byte, 0x07 | 0x1b)) else {
                if body.len() <= LONGEST_REPORT {
                    self.unfinished = rest[start..].to_vec();
                }
                return;
            };
            match report_of(&body[..end]) {
                Some(Report::State(state)) => self.latest = Some(state),
                Some(Report::Clear) => self.latest = None,
                None => {}
            }
            rest = &body[end..];
        }
        // The output may end inside the opening of a report.
        let keep = rest.len().min(REPORT_START.len() - 1);
        self.unfinished = rest[rest.len() - keep..].to_vec();
    }
}

/// The `state` of a report's `key=value` pairs; the last one counts.
fn report_of(pairs: &[u8]) -> Option<Report> {
    pairs
        .split(|byte| *byte == b':')
        .filter_map(|pair| pair.strip_prefix(b"state="))
        .filter_map(Report::parse)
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
    fn the_last_report_is_what_the_program_is_doing() {
        let mut reader = ProgramStatusReader::default();
        assert_eq!(reader.latest(), None);

        reader.observe(b"\x1b]7501;state=idle:app=antigravity\x07 text");
        assert_eq!(reader.latest(), Some(ProgramState::Idle));

        reader.observe(b"\x1b]7501;state=working:app=antigravity:title=VGl0bGU\x07");
        reader.observe(b"\x1b]7501;state=blocked:kind=permission:msg=cm0\x1b\\");
        assert_eq!(reader.latest(), Some(ProgramState::Blocked));

        reader.observe(b"\x1b]7501;state=clear\x07");
        assert_eq!(reader.latest(), None);
    }

    #[test]
    fn a_report_split_between_two_pieces_of_output_is_read() {
        let mut reader = ProgramStatusReader::default();
        reader.observe(b"line\x1b]75");
        reader.observe(b"01;state=do");
        assert_eq!(reader.latest(), None);
        reader.observe(b"ne:app=antigravity\x07");
        assert_eq!(reader.latest(), Some(ProgramState::Done));
    }
}
