use std::fmt;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use serde::{Deserialize, Serialize};
use thiserror::Error;

pub const MIN_PTY_COLS: u16 = 20;
pub const MAX_PTY_COLS: u16 = 500;
pub const MIN_PTY_ROWS: u16 = 5;
pub const MAX_PTY_ROWS: u16 = 200;
pub const DEFAULT_PTY_COLS: u16 = 120;
pub const DEFAULT_PTY_ROWS: u16 = 36;
pub const MAX_PTY_ID_LEN: usize = 96;

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum PtyIdError {
    #[error("pty id cannot be empty")]
    Empty,
    #[error("pty id exceeds maximum length of {max_len}")]
    TooLong { max_len: usize },
    #[error("pty id contains invalid character '{ch}' (allowed: a-z, A-Z, 0-9, '-', '_')")]
    InvalidChar { ch: char },
}

/// Validated PTY session identifier (e.g. `"pty_000001"`).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct PtyId(String);

impl PtyId {
    pub fn parse(raw: &str) -> Result<Self, PtyIdError> {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return Err(PtyIdError::Empty);
        }
        if trimmed.len() > MAX_PTY_ID_LEN {
            return Err(PtyIdError::TooLong {
                max_len: MAX_PTY_ID_LEN,
            });
        }
        for ch in trimmed.chars() {
            if !matches!(ch, 'a'..='z' | 'A'..='Z' | '0'..='9' | '-' | '_') {
                return Err(PtyIdError::InvalidChar { ch });
            }
        }
        Ok(Self(trimmed.to_owned()))
    }

    /// Generates a monotonically unique process-local `PtyId`.
    pub fn next_generated() -> Self {
        static NEXT_SEQ: AtomicU64 = AtomicU64::new(1);
        let seq = NEXT_SEQ.fetch_add(1, Ordering::Relaxed);
        Self(format!("pty_{seq:06}"))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl TryFrom<String> for PtyId {
    type Error = PtyIdError;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        Self::parse(&value)
    }
}

impl From<PtyId> for String {
    fn from(value: PtyId) -> Self {
        value.0
    }
}

impl fmt::Display for PtyId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
pub enum PtyDimensionsError {
    #[error("columns {cols} out of allowed range [{min}..={max}]")]
    ColsOutOfRange { cols: u16, min: u16, max: u16 },
    #[error("rows {rows} out of allowed range [{min}..={max}]")]
    RowsOutOfRange { rows: u16, min: u16, max: u16 },
}

/// Terminal grid dimensions guaranteed within the wire protocol range `[20..=500] x [5..=200]`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
pub struct PtyDimensions {
    cols: u16,
    rows: u16,
}

impl PtyDimensions {
    pub fn parse(cols: u16, rows: u16) -> Result<Self, PtyDimensionsError> {
        if !(MIN_PTY_COLS..=MAX_PTY_COLS).contains(&cols) {
            return Err(PtyDimensionsError::ColsOutOfRange {
                cols,
                min: MIN_PTY_COLS,
                max: MAX_PTY_COLS,
            });
        }
        if !(MIN_PTY_ROWS..=MAX_PTY_ROWS).contains(&rows) {
            return Err(PtyDimensionsError::RowsOutOfRange {
                rows,
                min: MIN_PTY_ROWS,
                max: MAX_PTY_ROWS,
            });
        }
        Ok(Self { cols, rows })
    }

    /// Clamps raw client dimensions into the wire-protocol bounds `[20..=500] x [5..=200]`.
    pub const fn clamped(cols: u16, rows: u16) -> Self {
        let clamped_cols = if cols < MIN_PTY_COLS {
            MIN_PTY_COLS
        } else if cols > MAX_PTY_COLS {
            MAX_PTY_COLS
        } else {
            cols
        };
        let clamped_rows = if rows < MIN_PTY_ROWS {
            MIN_PTY_ROWS
        } else if rows > MAX_PTY_ROWS {
            MAX_PTY_ROWS
        } else {
            rows
        };
        Self {
            cols: clamped_cols,
            rows: clamped_rows,
        }
    }

    pub const fn cols(self) -> u16 {
        self.cols
    }

    pub const fn rows(self) -> u16 {
        self.rows
    }

    pub const fn to_portable(self) -> portable_pty::PtySize {
        portable_pty::PtySize {
            rows: self.rows,
            cols: self.cols,
            pixel_width: 0,
            pixel_height: 0,
        }
    }
}

impl Default for PtyDimensions {
    fn default() -> Self {
        Self {
            cols: DEFAULT_PTY_COLS,
            rows: DEFAULT_PTY_ROWS,
        }
    }
}

/// Sequenced immutable terminal output chunk fan-out to all live subscribers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PtyChunk {
    pub seq: u64,
    pub bytes: Arc<[u8]>,
}

/// Reason a PTY process stopped.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PtyExitReason {
    ProcessExited,
    ShutdownRequested,
    WaitError,
}

impl PtyExitReason {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::ProcessExited => "process_exited",
            Self::ShutdownRequested => "shutdown_requested",
            Self::WaitError => "wait_error",
        }
    }
}

/// Final exit notification published when a hosted PTY process terminates.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PtyExitInfo {
    pub exit_code: Option<i32>,
    pub reason: PtyExitReason,
    pub signal: Option<String>,
}

impl PtyExitInfo {
    pub fn to_control_frame(&self) -> PtyServerControlFrame {
        PtyServerControlFrame::PtyExited {
            exit_code: self.exit_code,
            reason: self.reason.as_str().to_owned(),
        }
    }
}

/// Server-to-client JSON text control frames on `GET /ws/pty/:pty_id` (wire-protocol §4.2).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type")]
pub enum PtyServerControlFrame {
    ReplayBegin {
        bytes: usize,
        truncated: bool,
    },
    ReplayEnd {
        cols: u16,
        rows: u16,
        live: bool,
    },
    PtyExited {
        exit_code: Option<i32>,
        reason: String,
    },
    PtyError {
        code: String,
        message: String,
    },
    Pong {
        ts: u64,
    },
}

/// Client-to-server JSON text control frames on `GET /ws/pty/:pty_id` (wire-protocol §4.2).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type")]
pub enum PtyClientControlFrame {
    Resize { cols: u16, rows: u16 },
    RequestReplay,
    Ping { ts: u64 },
}

impl PtyClientControlFrame {
    pub fn parse_json(raw: &str) -> Result<Self, serde_json::Error> {
        serde_json::from_str(raw)
    }
}
