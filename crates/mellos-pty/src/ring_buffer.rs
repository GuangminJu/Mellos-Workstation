use std::num::NonZeroUsize;

/// Fixed 512 KB replay ring capacity per PTY session (architecture spec §2, §6, §9).
pub const DEFAULT_RING_CAPACITY_BYTES: usize = 512 * 1024;

/// Chronological snapshot of buffered terminal bytes captured for instant replay.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReplaySnapshot {
    pub bytes: Vec<u8>,
    pub truncated: bool,
    pub total_bytes_written: u64,
}

impl ReplaySnapshot {
    /// The last `max_lines` non-empty lines a person would have read, without the terminal's
    /// control sequences.
    #[must_use]
    pub fn last_text_lines(&self, max_lines: usize) -> Vec<String> {
        let text = String::from_utf8_lossy(self.utf8_aligned_bytes());
        let mut plain = String::with_capacity(text.len());
        let mut chars = text.chars();
        while let Some(ch) = chars.next() {
            if ch != '\u{1b}' {
                plain.push(ch);
                continue;
            }
            match chars.next() {
                // CSI ends at its final byte, OSC at BEL; either one moved or restyled text.
                Some('[') => {
                    let _ = chars.find(|c| ('\u{40}'..='\u{7e}').contains(c));
                    plain.push('\n');
                }
                Some(']') => {
                    let _ = chars.find(|c| *c == '\u{7}');
                }
                _ => {}
            }
        }
        let lines: Vec<String> = plain
            .split(['\n', '\r'])
            .map(str::trim)
            .filter(|line| !line.is_empty())
            .map(str::to_owned)
            .collect();
        lines[lines.len().saturating_sub(max_lines)..].to_vec()
    }

    /// Returns a slice aligned to the first UTF-8 code-point boundary when the ring wrapped
    /// mid-sequence (trims at most 3 orphaned leading UTF-8 continuation bytes `0x80..=0xBF`).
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

    pub fn clear(&mut self) {
        self.write_pos = 0;
        self.len = 0;
        self.truncated = false;
        self.total_bytes_written = 0;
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
