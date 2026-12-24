use std::num::NonZeroUsize;

use crate::protocol::{DEFAULT_PTY_COLS, DEFAULT_PTY_ROWS};

/// Fixed 512 KB replay ring capacity per PTY session.
pub const DEFAULT_RING_CAPACITY_BYTES: usize = 512 * 1024;

/// Chronological snapshot of buffered terminal bytes captured for instant replay.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReplaySnapshot {
    pub bytes: Vec<u8>,
    pub truncated: bool,
    pub total_bytes_written: u64,
}

impl ReplaySnapshot {
    /// The last `max_lines` non-empty lines a person would have read, rendered through a
    /// VT100 terminal screen so styling, cursor moves, carriage-return overwrites, and
    /// BEL- or ST-terminated OSC reports do not corrupt or split lines.
    #[must_use]
    pub fn last_text_lines(&self, max_lines: usize) -> Vec<String> {
        if max_lines == 0 {
            return Vec::new();
        }
        let cols = DEFAULT_PTY_COLS;
        let rows = DEFAULT_PTY_ROWS;
        let scrollback_capacity = max_lines.saturating_mul(4).max(256);
        let mut parser = vt100::Parser::new(rows, cols, scrollback_capacity);
        parser.process(self.utf8_aligned_bytes());

        let mut lines = Vec::new();
        parser.screen_mut().set_scrollback(usize::MAX);
        let mut offset = parser.screen().scrollback();
        let visible_rows = usize::from(rows);
        while offset > 0 {
            parser.screen_mut().set_scrollback(offset);
            let take = offset.min(visible_rows);
            for row in parser.screen().rows(0, cols).take(take) {
                let trimmed = row.trim();
                if !trimmed.is_empty() {
                    lines.push(trimmed.to_owned());
                }
            }
            offset -= take;
        }
        parser.screen_mut().set_scrollback(0);
        for row in parser.screen().rows(0, cols) {
            let trimmed = row.trim();
            if !trimmed.is_empty() {
                lines.push(trimmed.to_owned());
            }
        }
        let start = lines.len().saturating_sub(max_lines);
        lines.split_off(start)
    }

    /// Returns a slice aligned to the first UTF-8 code-point boundary when the ring wrapped
    /// mid-sequence (trims at most 3 orphaned leading UTF-8 continuation bytes `0x80..=0xBF`).
    #[must_use]
    pub fn utf8_aligned_bytes(&self) -> &[u8] {
        if !self.truncated {
            return &self.bytes;
        }
        let mut skip = 0;
        while skip < 3 && skip < self.bytes.len() && (self.bytes[skip] & 0b1100_0000) == 0b1000_0000
        {
            skip += 1;
        }
        &self.bytes[skip..]
    }
}

/// Fixed-capacity circular byte buffer retaining the most recent PTY output without reallocation.
#[derive(Debug, Clone)]
pub struct RingBuffer {
    storage: Vec<u8>,
    capacity: usize,
    write_pos: usize,
    len: usize,
    truncated: bool,
    total_bytes_written: u64,
}

impl RingBuffer {
    pub fn new(capacity: NonZeroUsize) -> Self {
        let cap = capacity.get();
        Self {
            storage: vec![0; cap],
            capacity: cap,
            write_pos: 0,
            len: 0,
            truncated: false,
            total_bytes_written: 0,
        }
    }

    pub fn new_default() -> Self {
        Self::new(
            NonZeroUsize::new(DEFAULT_RING_CAPACITY_BYTES)
                .expect("DEFAULT_RING_CAPACITY_BYTES is non-zero"),
        )
    }

    pub const fn capacity(&self) -> usize {
        self.capacity
    }

    pub const fn len(&self) -> usize {
        self.len
    }

    pub const fn is_empty(&self) -> bool {
        self.len == 0
    }

    pub const fn is_truncated(&self) -> bool {
        self.truncated
    }

    pub const fn total_bytes_written(&self) -> u64 {
        self.total_bytes_written
    }

    /// Where in everything written the oldest retained byte lies.
    pub const fn retained_from(&self) -> u64 {
        self.total_bytes_written - self.len as u64
    }

    /// Appends raw terminal bytes, overwriting oldest bytes once capacity is reached.
    pub fn push(&mut self, data: &[u8]) {
        if data.is_empty() {
            return;
        }

        self.total_bytes_written = self.total_bytes_written.saturating_add(data.len() as u64);

        if data.len() >= self.capacity {
            let tail = &data[data.len() - self.capacity..];
            self.storage.copy_from_slice(tail);
            self.write_pos = 0;
            self.len = self.capacity;
            if data.len() > self.capacity || self.total_bytes_written > self.capacity as u64 {
                self.truncated = true;
            }
            return;
        }

        let first_chunk = (self.capacity - self.write_pos).min(data.len());
        self.storage[self.write_pos..self.write_pos + first_chunk]
            .copy_from_slice(&data[..first_chunk]);

        let remainder = data.len() - first_chunk;
        if remainder > 0 {
            self.storage[..remainder].copy_from_slice(&data[first_chunk..]);
        }

        self.write_pos = (self.write_pos + data.len()) % self.capacity;

        if self.len + data.len() > self.capacity {
            self.len = self.capacity;
            self.truncated = true;
        } else {
            self.len += data.len();
        }
    }

    /// Produces an ordered copy of all retained bytes from oldest to newest.
    pub fn snapshot(&self) -> ReplaySnapshot {
        let mut bytes = Vec::with_capacity(self.len);
        if self.len > 0 {
            let start = (self.write_pos + self.capacity - self.len) % self.capacity;
            let first_len = (self.capacity - start).min(self.len);
            bytes.extend_from_slice(&self.storage[start..start + first_len]);
            let second_len = self.len - first_len;
            if second_len > 0 {
                bytes.extend_from_slice(&self.storage[..second_len]);
            }
        }
        ReplaySnapshot {
            bytes,
            truncated: self.truncated,
            total_bytes_written: self.total_bytes_written,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn snapshot_of(bytes: &[u8]) -> ReplaySnapshot {
        ReplaySnapshot {
            bytes: bytes.to_vec(),
            truncated: false,
            total_bytes_written: bytes.len() as u64,
        }
    }

    #[test]
    fn last_text_lines_preserves_sgr_styled_lines_and_strips_st_and_bel_osc() {
        let output = concat!(
            "\x1b]0;Window Title\x07",
            "\x1b[31mERROR\x1b[0m: file not found\r\n",
            "\x1b]7501;state=error:app=antigravity\x1b\\fatal: exited with 1\r\n",
            "progress 10%\rprogress 100%\r\n",
        );
        assert_eq!(
            snapshot_of(output.as_bytes()).last_text_lines(10),
            vec![
                "ERROR: file not found",
                "fatal: exited with 1",
                "progress 100%",
            ]
        );
    }

    #[test]
    fn last_text_lines_reads_across_scrollback_and_respects_max_lines() {
        use std::fmt::Write;

        let mut raw = String::new();
        for i in 1..=60 {
            let _ = write!(raw, "line {i}\r\n");
        }
        let snap = snapshot_of(raw.as_bytes());
        assert_eq!(snap.last_text_lines(0), Vec::<String>::new());
        let last_45 = snap.last_text_lines(45);
        assert_eq!(last_45.len(), 45);
        assert_eq!(last_45.first().map(String::as_str), Some("line 16"));
        assert_eq!(last_45.last().map(String::as_str), Some("line 60"));
    }
}
