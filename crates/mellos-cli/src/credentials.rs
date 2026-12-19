use std::fmt;
use std::hint::black_box;
use std::path::{Path, PathBuf};

use mellos_core::data::secret::{DaemonKey, SecretError};
use reqwest::header::HeaderValue;
use thiserror::Error;

pub const DAEMON_KEY_HEADER: &str = "X-Mellos-Key";
pub const DAEMON_JSON_FILENAME: &str = "daemon.json";
pub const DAEMON_KEY_FILENAME: &str = "daemon.key";

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum CredentialError {
    #[error("invalid daemon.key: {0}")]
    InvalidDaemonKey(#[from] SecretError),
    #[error("MELLOS_TOKEN cannot be empty or contain whitespace/control characters")]
    InvalidSessionToken,
    #[error("ws-ticket cannot be empty or contain whitespace/control characters")]
    InvalidWsTicket,
    #[error("credential cannot be encoded into an HTTP header")]
    InvalidHeaderEncoding,
    #[error("cannot locate local runtime directory (LOCALAPPDATA / HOME unset)")]
    RuntimeDirUnavailable,
    #[error("failed to read credential file '{path}': {detail}")]
    ReadFailed { path: PathBuf, detail: String },
}

/// Redacted per-user daemon management key (`%LOCALAPPDATA%\mellos\daemon.key`).
///
/// Validated against `mellos_core::data::secret::DaemonKey` at the boundary, zeroed on `Drop`,
/// and intentionally omits `Display`, `Serialize`, and plaintext getters.
///
/// ```compile_fail
/// use mellos_cli::credentials::RedactedDaemonKey;
/// let key = RedactedDaemonKey::parse("key_0123456789abcdef").unwrap();
/// let _ = format!("{key}");
/// ```
///
/// ```compile_fail
/// use mellos_cli::credentials::RedactedDaemonKey;
/// let key = RedactedDaemonKey::parse("key_0123456789abcdef").unwrap();
/// let _ = serde_json::to_string(&key);
/// ```
#[derive(Clone)]
pub struct RedactedDaemonKey {
    bytes: Vec<u8>,
}

impl RedactedDaemonKey {
    pub fn parse(raw: &str) -> Result<Self, CredentialError> {
        let trimmed = raw.trim();
        // Enforce core DaemonKey invariants (min length, no whitespace/control chars).
        let _verified = DaemonKey::parse(trimmed)?;
        let key = Self {
            bytes: trimmed.as_bytes().to_vec(),
        };
        let _ = key.header_value()?;
        Ok(key)
    }

    pub fn load_from_file(path: &Path) -> Result<Self, CredentialError> {
        let raw = std::fs::read_to_string(path).map_err(|err| CredentialError::ReadFailed {
            path: path.to_path_buf(),
            detail: err.to_string(),
        })?;
        Self::parse(&raw)
    }

    pub(crate) fn header_value(&self) -> Result<HeaderValue, CredentialError> {
        let mut header = HeaderValue::from_bytes(&self.bytes)
            .map_err(|_| CredentialError::InvalidHeaderEncoding)?;
        header.set_sensitive(true);
        Ok(header)
    }
}

impl fmt::Debug for RedactedDaemonKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("RedactedDaemonKey([REDACTED])")
    }
}

impl Drop for RedactedDaemonKey {
    fn drop(&mut self) {
        self.bytes.fill(0);
        black_box(&mut self.bytes);
    }
}

/// Redacted per-agent process token (`MELLOS_TOKEN`).
///
/// Zeroed on `Drop` and intentionally omits `Display`, `Serialize`, and plaintext getters.
///
/// ```compile_fail
/// use mellos_cli::credentials::RedactedSessionToken;
/// let tok = RedactedSessionToken::parse("tok_0123456789abcdef").unwrap();
/// let _ = format!("{tok}");
/// ```
///
/// ```compile_fail
/// use mellos_cli::credentials::RedactedSessionToken;
/// let tok = RedactedSessionToken::parse("tok_0123456789abcdef").unwrap();
/// let _ = serde_json::to_string(&tok);
/// ```
#[derive(Clone)]
pub struct RedactedSessionToken {
    bytes: Vec<u8>,
}

impl RedactedSessionToken {
    pub fn parse(raw: &str) -> Result<Self, CredentialError> {
        let trimmed = raw.trim();
        if trimmed.is_empty()
            || trimmed
                .chars()
                .any(|ch| ch.is_whitespace() || ch.is_control())
        {
            return Err(CredentialError::InvalidSessionToken);
        }
        let token = Self {
            bytes: trimmed.as_bytes().to_vec(),
        };
        let _ = token.bearer_header_value()?;
        Ok(token)
    }

    pub(crate) fn bearer_header_value(&self) -> Result<HeaderValue, CredentialError> {
        let mut raw = Vec::with_capacity("Bearer ".len() + self.bytes.len());
        raw.extend_from_slice(b"Bearer ");
        raw.extend_from_slice(&self.bytes);
        let mut header =
            HeaderValue::from_bytes(&raw).map_err(|_| CredentialError::InvalidHeaderEncoding)?;
        header.set_sensitive(true);
        raw.fill(0);
        black_box(&mut raw);
        Ok(header)
    }
}

impl fmt::Debug for RedactedSessionToken {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("RedactedSessionToken([REDACTED])")
    }
}

impl Drop for RedactedSessionToken {
    fn drop(&mut self) {
        self.bytes.fill(0);
        black_box(&mut self.bytes);
    }
}

/// Redacted single-use 30-second WebSocket authentication ticket (`POST /api/v1/auth/ws-ticket`).
///
/// Zeroed on `Drop` and intentionally omits `Display`, `Serialize`, and plaintext getters.
///
/// ```compile_fail
/// use mellos_cli::credentials::RedactedWsTicket;
/// let ticket = RedactedWsTicket::parse("wst_0123456789abcdef").unwrap();
/// let _ = format!("{ticket}");
/// ```
///
/// ```compile_fail
/// use mellos_cli::credentials::RedactedWsTicket;
/// let ticket = RedactedWsTicket::parse("wst_0123456789abcdef").unwrap();
/// let _ = serde_json::to_string(&ticket);
/// ```
#[derive(Clone)]
pub struct RedactedWsTicket {
    bytes: Vec<u8>,
}

impl RedactedWsTicket {
    pub fn parse(raw: &str) -> Result<Self, CredentialError> {
        let trimmed = raw.trim();
        if trimmed.is_empty()
            || trimmed
                .chars()
                .any(|ch| ch.is_whitespace() || ch.is_control())
        {
            return Err(CredentialError::InvalidWsTicket);
        }
        Ok(Self {
            bytes: trimmed.as_bytes().to_vec(),
        })
    }

    /// Percent-encodes the ticket exclusively for constructing a loopback WebSocket query parameter.
    pub(crate) fn percent_encoded(&self) -> String {
        use std::fmt::Write;

        let mut out = String::with_capacity(self.bytes.len());
        for &byte in &self.bytes {
            if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~') {
                out.push(byte as char);
            } else {
                let _ = write!(out, "%{byte:02X}");
            }
        }
        out
    }

    /// Replaces any raw or percent-encoded occurrence of this ticket in a diagnostic string.
    pub(crate) fn redact_in_text(&self, text: &str) -> String {
        let mut sanitized = text.to_owned();
        if let Ok(raw) = std::str::from_utf8(&self.bytes)
            && !raw.is_empty()
        {
            sanitized = sanitized.replace(raw, "[REDACTED]");
        }
        let encoded = self.percent_encoded();
        if !encoded.is_empty() {
            sanitized = sanitized.replace(&encoded, "[REDACTED]");
        }
        sanitized
    }
}

impl fmt::Debug for RedactedWsTicket {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("RedactedWsTicket([REDACTED])")
    }
}

impl Drop for RedactedWsTicket {
    fn drop(&mut self) {
        self.bytes.fill(0);
        black_box(&mut self.bytes);
    }
}

/// Resolved runtime directory holding `daemon.json` and `daemon.key`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DaemonRuntimePaths {
    root: PathBuf,
}

impl DaemonRuntimePaths {
    pub fn from_dir(dir: impl Into<PathBuf>) -> Self {
        Self { root: dir.into() }
    }

    pub fn default_for_current_user() -> Result<Self, CredentialError> {
        if let Ok(override_dir) = std::env::var("MELLOS_RUNTIME_DIR")
            && !override_dir.trim().is_empty()
        {
            return Ok(Self::from_dir(override_dir));
        }
        if let Ok(local_app_data) = std::env::var("LOCALAPPDATA")
            && !local_app_data.trim().is_empty()
        {
            return Ok(Self::from_dir(PathBuf::from(local_app_data).join("mellos")));
        }
        if let Ok(home) = std::env::var("HOME")
            && !home.trim().is_empty()
        {
            return Ok(Self::from_dir(
                PathBuf::from(home)
                    .join(".local")
                    .join("share")
                    .join("mellos"),
            ));
        }
        Err(CredentialError::RuntimeDirUnavailable)
    }

    pub fn root_dir(&self) -> &Path {
        &self.root
    }

    pub fn daemon_json_path(&self) -> PathBuf {
        self.root.join(DAEMON_JSON_FILENAME)
    }

    pub fn daemon_key_path(&self) -> PathBuf {
        self.root.join(DAEMON_KEY_FILENAME)
    }
}
