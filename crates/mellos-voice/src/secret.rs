use std::fmt;
use std::hint::black_box;

use reqwest::header::HeaderValue;
use thiserror::Error;

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum ApiSecretError {
    #[error("API secret key cannot be empty")]
    Empty,
    #[error("API secret key contains forbidden whitespace or control characters")]
    ContainsWhitespaceOrControl,
    #[error("API secret key cannot be encoded as an HTTP Authorization header")]
    InvalidHeaderEncoding,
}

/// Redacted external TTS/ASR provider API key.
///
/// Intentionally exposes NO `Display`, NO `Serialize`, NO `Deserialize`, and NO public plaintext
/// accessor so secrets cannot leak into logs, traces, or serialized configs.
///
/// ```compile_fail
/// use mellos_voice::secret::ApiSecretKey;
/// let key = ApiSecretKey::parse("sk-test-secret-key").unwrap();
/// let _ = format!("{key}");
/// ```
///
/// ```compile_fail
/// use mellos_voice::secret::ApiSecretKey;
/// let key = ApiSecretKey::parse("sk-test-secret-key").unwrap();
/// let _ = serde_json::to_string(&key);
/// ```
#[derive(Clone)]
pub struct ApiSecretKey {
    bytes: Vec<u8>,
}

impl ApiSecretKey {
    pub fn parse(raw: &str) -> Result<Self, ApiSecretError> {
        if raw.is_empty() {
            return Err(ApiSecretError::Empty);
        }
        if raw.chars().any(|ch| ch.is_whitespace() || ch.is_control()) {
            return Err(ApiSecretError::ContainsWhitespaceOrControl);
        }
        let key = Self {
            bytes: raw.as_bytes().to_vec(),
        };
        // Validate HTTP header encodability at the boundary so commit/use never fails on syntax.
        let _ = key.bearer_header_value()?;
        Ok(key)
    }

    /// Constant-time secret equality check (for tests and boundary verification).
    pub fn matches(&self, presented: &str) -> bool {
        let left = self.bytes.as_slice();
        let right = presented.as_bytes();
        let max_len = left.len().max(right.len());
        let mut diff: u8 = u8::from(left.len() != right.len());
        for idx in 0..max_len {
            let a = left.get(idx).copied().unwrap_or(0);
            let b = right.get(idx).copied().unwrap_or(0);
            diff |= a ^ b;
        }
        black_box(diff) == 0
    }

    pub(crate) fn bearer_header_value(&self) -> Result<HeaderValue, ApiSecretError> {
        let mut raw = Vec::with_capacity("Bearer ".len() + self.bytes.len());
        raw.extend_from_slice(b"Bearer ");
        raw.extend_from_slice(&self.bytes);
        let mut header =
            HeaderValue::from_bytes(&raw).map_err(|_| ApiSecretError::InvalidHeaderEncoding)?;
        header.set_sensitive(true);
        raw.fill(0);
        black_box(&mut raw);
        Ok(header)
    }
}

impl fmt::Debug for ApiSecretKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("ApiSecretKey([REDACTED])")
    }
}

impl Drop for ApiSecretKey {
    fn drop(&mut self) {
        self.bytes.fill(0);
        black_box(&mut self.bytes);
    }
}
