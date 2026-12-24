pub(crate) const CONPTY_DSR_QUERY: &[u8] = b"\x1b[6n";
pub(crate) const CONPTY_DSR_REPLY: &[u8] = b"\x1b[1;1R";
const CONPTY_DSR_SCAN_LIMIT_BYTES: usize = 256;

/// Pure startup filter detecting ConPTY's initial `PSEUDOCONSOLE_INHERIT_CURSOR` DSR query
/// (`\x1b[6n`), even if split across consecutive pipe reads, so headless spawns unblock and
/// ring-buffer replays never emit phantom CPR input.
#[derive(Debug)]
pub struct InitialDsrFilter {
    active: bool,
    carry: Vec<u8>,
    scanned_bytes: usize,
}

impl InitialDsrFilter {
    #[must_use]
    pub const fn new(active: bool) -> Self {
        Self {
            active,
            carry: Vec::new(),
            scanned_bytes: 0,
        }
    }

    #[must_use]
    pub const fn is_active(&self) -> bool {
        self.active
    }

    /// Processes an incoming chunk, returning `(bytes_to_publish, should_send_cpr_reply)`.
    pub fn process(&mut self, incoming: &[u8]) -> (Vec<u8>, bool) {
        if !self.active {
            return (incoming.to_vec(), false);
        }

        let mut combined = Vec::with_capacity(self.carry.len() + incoming.len());
        combined.extend_from_slice(&self.carry);
        combined.extend_from_slice(incoming);
        self.carry.clear();

        if let Some(pos) = combined
            .windows(CONPTY_DSR_QUERY.len())
            .position(|w| w == CONPTY_DSR_QUERY)
        {
            self.active = false;
            let mut cleaned =
                Vec::with_capacity(combined.len().saturating_sub(CONPTY_DSR_QUERY.len()));
            cleaned.extend_from_slice(&combined[..pos]);
            cleaned.extend_from_slice(&combined[pos + CONPTY_DSR_QUERY.len()..]);
            return (cleaned, true);
        }

        self.scanned_bytes = self.scanned_bytes.saturating_add(incoming.len());
        if self.scanned_bytes >= CONPTY_DSR_SCAN_LIMIT_BYTES {
            self.active = false;
            return (combined, false);
        }

        // Hold back only a trailing prefix that could start `\x1b[6n` (up to 3 bytes).
        let suffix_len = longest_dsr_prefix_suffix(&combined);
        if suffix_len > 0 {
            let split = combined.len() - suffix_len;
            self.carry.extend_from_slice(&combined[split..]);
            combined.truncate(split);
        }
        (combined, false)
    }

    /// Flushes any held prefix bytes when the stream reaches EOF.
    pub fn finish(&mut self) -> Vec<u8> {
        self.active = false;
        std::mem::take(&mut self.carry)
    }
}

fn longest_dsr_prefix_suffix(buf: &[u8]) -> usize {
    let max_prefix = (CONPTY_DSR_QUERY.len() - 1).min(buf.len());
    for len in (1..=max_prefix).rev() {
        if buf.ends_with(&CONPTY_DSR_QUERY[..len]) {
            return len;
        }
    }
    0
}
