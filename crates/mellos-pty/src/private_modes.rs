use std::collections::VecDeque;

/// DEC private mode number for bracketed paste (`ESC [ ? 2004 h/l`).
pub const BRACKETED_PASTE_MODE: u16 = 2004;

/// A switch sequence longer than this is not one; nothing a terminal accepts comes near it.
const LONGEST_SWITCH: usize = 64;

/// One DEC private mode switch (`ESC [ ? n h` or `ESC [ ? n l`) parsed from terminal output.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ModeSwitch {
    /// Byte offset in the whole output stream where the sequence begins.
    pub at: u64,
    pub mode: u16,
    pub on: bool,
}

/// Streaming parser for DEC private mode switches (`ESC [ ? n ; m … h/l`) that handles
/// sequences split across consecutive output chunks.
#[derive(Debug, Clone, Default)]
pub struct PrivateModeScanner {
    /// The end of the output seen so far when it may be the start of a switch.
    unfinished: Vec<u8>,
    seen_bytes: u64,
}

impl PrivateModeScanner {
    /// Discards any partial escape sequence held across a stream discontinuity.
    pub fn reset_unfinished(&mut self) {
        self.unfinished.clear();
    }

    /// Scans the next output chunk and invokes `on_switch` for every parsed mode switch in order.
    pub fn scan(&mut self, output: &[u8], mut on_switch: impl FnMut(ModeSwitch)) {
        let mut scan = std::mem::take(&mut self.unfinished);
        let scan_begins_at = self.seen_bytes - scan.len() as u64;
        scan.extend_from_slice(output);
        self.seen_bytes = self.seen_bytes.saturating_add(output.len() as u64);

        let mut from = 0;
        while let Some(found) = scan[from..].iter().position(|byte| *byte == 0x1b) {
            let start = from + found;
            match read_switch(&scan[start..]) {
                Read::Switch { modes, on, len } => {
                    let at = scan_begins_at + start as u64;
                    for mode in modes {
                        on_switch(ModeSwitch { at, mode, on });
                    }
                    from = start + len;
                }
                Read::NotASwitch => from = start + 1,
                Read::Unfinished => {
                    self.unfinished = scan[start..].to_vec();
                    return;
                }
            }
        }
    }
}

/// The DEC private modes (`ESC [ ? n h` and `ESC [ ? n l`) a program switched, by where in its
/// output it did so. A terminal that is shown the output from some later point on needs the
/// modes as they stood at that point: the alternate screen, mouse reporting, bracketed paste.
#[derive(Debug, Clone, Default)]
pub struct PrivateModeHistory {
    /// Settled modes in chronological order of their most recent settled switch, each mode once.
    settled: Vec<(u16, bool)>,
    later: VecDeque<ModeSwitch>,
    scanner: PrivateModeScanner,
}

impl PrivateModeHistory {
    /// Takes the next piece of the program's output.
    pub fn observe(&mut self, output: &[u8]) {
        self.scanner
            .scan(output, |switch| self.later.push_back(switch));
    }

    /// Forgets where the switches before `offset` happened; their effect is kept in switch order.
    pub fn settle_before(&mut self, offset: u64) {
        while let Some(switch) = self.later.front().copied() {
            if switch.at >= offset {
                break;
            }
            if let Some(pos) = self.settled.iter().position(|(m, _)| *m == switch.mode) {
                self.settled.remove(pos);
            }
            self.settled.push((switch.mode, switch.on));
            self.later.pop_front();
        }
    }

    /// What puts a fresh terminal into the modes that stand before the first switch not yet
    /// settled, replayed in the chronological order the program last switched them.
    #[must_use]
    pub fn settled_sequence(&self) -> Vec<u8> {
        let mut sequence = Vec::new();
        for &(mode, on) in &self.settled {
            sequence.extend_from_slice(
                format!("\x1b[?{mode}{}", if on { 'h' } else { 'l' }).as_bytes(),
            );
        }
        sequence
    }
}

enum Read {
    Switch {
        modes: Vec<u16>,
        on: bool,
        len: usize,
    },
    NotASwitch,
    Unfinished,
}

/// Reads `bytes`, which begin with ESC, as `ESC [ ? n ; n … h` or `… l`.
fn read_switch(bytes: &[u8]) -> Read {
    for (index, expected) in [(1, b'['), (2, b'?')] {
        match bytes.get(index) {
            None => return Read::Unfinished,
            Some(byte) if *byte != expected => return Read::NotASwitch,
            Some(_) => {}
        }
    }
    let Some(end) = bytes[3..]
        .iter()
        .position(|byte| !byte.is_ascii_digit() && *byte != b';')
    else {
        return if bytes.len() > LONGEST_SWITCH {
            Read::NotASwitch
        } else {
            Read::Unfinished
        };
    };
    let on = match bytes[3 + end] {
        b'h' => true,
        b'l' => false,
        _ => return Read::NotASwitch,
    };
    let modes = bytes[3..3 + end]
        .split(|byte| *byte == b';')
        .filter_map(|digits| std::str::from_utf8(digits).ok()?.parse().ok())
        .collect();
    Read::Switch {
        modes,
        on,
        len: 3 + end + 1,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(history: &PrivateModeHistory) -> String {
        String::from_utf8(history.settled_sequence()).expect("ascii")
    }

    #[test]
    fn modes_stand_as_they_were_at_the_point_the_output_is_shown_from() {
        let mut history = PrivateModeHistory::default();
        history.observe(b"\x1b[?1049h\x1b[?1000;1006hhello\x1b[?1000l");

        history.settle_before(8);
        assert_eq!(text(&history), "\x1b[?1049h");

        history.settle_before(24);
        assert_eq!(text(&history), "\x1b[?1049h\x1b[?1000h\x1b[?1006h");

        history.settle_before(u64::MAX);
        assert_eq!(text(&history), "\x1b[?1049h\x1b[?1006h\x1b[?1000l");
    }

    #[test]
    fn mutually_exclusive_mouse_and_screen_modes_replay_in_switch_order() {
        let mut history = PrivateModeHistory::default();
        history.observe(b"\x1b[?1049h\x1b[?25l\x1b[?1003h\x1b[?1000h");
        history.settle_before(u64::MAX);
        assert_eq!(text(&history), "\x1b[?1049h\x1b[?25l\x1b[?1003h\x1b[?1000h");
    }

    #[test]
    fn a_switch_split_between_two_pieces_of_output_is_seen() {
        let mut history = PrivateModeHistory::default();
        history.observe(b"text\x1b[?20");
        history.observe(b"04h more \x1b[2J\x1b");
        history.observe(b"[31m");
        history.settle_before(u64::MAX);
        assert_eq!(text(&history), "\x1b[?2004h");
    }
}
