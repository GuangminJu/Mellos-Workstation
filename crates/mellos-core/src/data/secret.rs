use std::fmt;
use std::hint::black_box;

use thiserror::Error;

pub const MIN_SECRET_LEN: usize = 16;

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum SecretError {
    #[error("secret cannot be empty")]
    Empty,
    #[error("secret is shorter than minimum length of {min_len} bytes")]
    TooShort { min_len: usize },
    #[error("secret cannot contain whitespace or control characters")]
    ContainsWhitespaceOrControl,
}

fn validate_secret_bytes(raw: &str) -> Result<Vec<u8>, SecretError> {
    if raw.is_empty() {
        return Err(SecretError::Empty);
    }
    if raw.len() < MIN_SECRET_LEN {
        return Err(SecretError::TooShort {
            min_len: MIN_SECRET_LEN,
        });
    }
    if raw.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return Err(SecretError::ContainsWhitespaceOrControl);
    }
    Ok(raw.as_bytes().to_vec())
}

fn constant_time_eq(left: &[u8], right: &[u8]) -> bool {
    let max_len = left.len().max(right.len());
    let mut diff: u8 = u8::from(left.len() != right.len());
    for idx in 0..max_len {
        let a = left.get(idx).copied().unwrap_or(0);
        let b = right.get(idx).copied().unwrap_or(0);
        diff |= a ^ b;
    }
    black_box(diff) == 0
}

fn scrub_bytes(bytes: &mut [u8]) {
    for slot in bytes.iter_mut() {
        *slot = 0;
    }
    black_box(bytes);
}

/// Per-agent session authentication token (`MELLOS_TOKEN`).
///
/// Intentionally exposes NO `Display`, NO `Serialize`, NO `Deserialize`, and NO plaintext accessor.
///
/// ```compile_fail
/// use mellos_core::data::secret::SessionToken;
/// let token = SessionToken::parse("tok_0123456789abcdef").unwrap();
/// let _ = format!("{token}");
/// ```
///
/// ```compile_fail
/// use mellos_core::data::secret::SessionToken;
/// let token = SessionToken::parse("tok_0123456789abcdef").unwrap();
/// let _ = serde_json::to_string(&token);
/// ```
pub struct SessionToken {
    bytes: Vec<u8>,
}

impl SessionToken {
    pub fn parse(raw: &str) -> Result<Self, SecretError> {
        Ok(Self {
            bytes: validate_secret_bytes(raw)?,
        })
    }

    #[must_use]
    pub fn matches(&self, presented: &str) -> bool {
        constant_time_eq(&self.bytes, presented.as_bytes())
    }

    #[must_use]
    pub fn matches_token(&self, other: &Self) -> bool {
        constant_time_eq(&self.bytes, &other.bytes)
    }
}

impl fmt::Debug for SessionToken {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("SessionToken([REDACTED])")
    }
}

impl Drop for SessionToken {
    fn drop(&mut self) {
        scrub_bytes(&mut self.bytes);
    }
}

/// Per-user local daemon management key (`daemon.key` / `X-Mellos-Key`).
///
/// Intentionally exposes NO `Display`, NO `Serialize`, NO `Deserialize`, and NO plaintext accessor.
///
/// ```compile_fail
/// use mellos_core::data::secret::DaemonKey;
/// let key = DaemonKey::parse("key_0123456789abcdef").unwrap();
/// let _ = format!("{key}");
/// ```
///
/// ```compile_fail
/// use mellos_core::data::secret::DaemonKey;
/// let key = DaemonKey::parse("key_0123456789abcdef").unwrap();
/// let _ = serde_json::to_string(&key);
/// ```
pub struct DaemonKey {
    bytes: Vec<u8>,
}

impl DaemonKey {
    pub fn parse(raw: &str) -> Result<Self, SecretError> {
        Ok(Self {
            bytes: validate_secret_bytes(raw)?,
        })
    }

    #[must_use]
    pub fn matches(&self, presented: &str) -> bool {
        constant_time_eq(&self.bytes, presented.as_bytes())
    }

    #[must_use]
    pub fn matches_key(&self, other: &Self) -> bool {
        constant_time_eq(&self.bytes, &other.bytes)
    }
}

impl fmt::Debug for DaemonKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("DaemonKey([REDACTED])")
    }
}

impl Drop for DaemonKey {
    fn drop(&mut self) {
        scrub_bytes(&mut self.bytes);
    }
}
