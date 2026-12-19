//! The language the BOSS reads and writes. One person runs every workspace on this machine, so
//! it belongs to that person, not to a project.

use serde::Serialize;
use thiserror::Error;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
pub enum BossLanguage {
    #[serde(rename = "en")]
    English,
    #[serde(rename = "zh-CN")]
    SimplifiedChinese,
}

#[derive(Debug, Clone, PartialEq, Eq, Error)]
#[error("'{raw}' is not a supported language: expected 'en' or 'zh-CN'")]
pub struct UnsupportedLanguage {
    pub raw: String,
}

impl BossLanguage {
    pub fn parse(raw: &str) -> Result<Self, UnsupportedLanguage> {
        match raw.trim() {
            "en" => Ok(Self::English),
            "zh-CN" => Ok(Self::SimplifiedChinese),
            other => Err(UnsupportedLanguage {
                raw: other.to_owned(),
            }),
        }
    }

    #[must_use]
    pub const fn tag(self) -> &'static str {
        match self {
            Self::English => "en",
            Self::SimplifiedChinese => "zh-CN",
        }
    }

    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::English => "English",
            Self::SimplifiedChinese => "Simplified Chinese (简体中文)",
        }
    }

    /// What every agent is told about the language, whatever language its own prompt is in.
    #[must_use]
    pub fn agent_instruction(self) -> String {
        format!(
            "The BOSS's language is {name}. Write everything a person reads in {name}: your \
             replies in this terminal, thoughts, work orders and their replies, handoff notes \
             and charters. Code, identifiers, file names and commit messages stay as the \
             project already writes them.",
            name = self.name()
        )
    }
}
