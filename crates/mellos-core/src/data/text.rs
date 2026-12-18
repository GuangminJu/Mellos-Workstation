use serde::Serialize;
use thiserror::Error;

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum TextError {
    #[error("text cannot be empty or whitespace-only")]
    Empty,
    #[error("text exceeds maximum length of {max_chars} characters (got {actual_chars})")]
    TooLong {
        max_chars: usize,
        actual_chars: usize,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
#[serde(transparent)]
pub struct NonEmptyText(String);

impl NonEmptyText {
    pub fn parse(raw: &str) -> Result<Self, TextError> {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return Err(TextError::Empty);
        }
        Ok(Self(trimmed.to_owned()))
    }

    pub fn parse_bounded(raw: &str, max_chars: usize) -> Result<Self, TextError> {
        let parsed = Self::parse(raw)?;
        let actual_chars = parsed.0.chars().count();
        if actual_chars > max_chars {
            return Err(TextError::TooLong {
                max_chars,
                actual_chars,
            });
        }
        Ok(parsed)
    }

    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Display for NonEmptyText {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}
