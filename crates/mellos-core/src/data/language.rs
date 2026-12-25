//! The language the BOSS reads and writes. One person runs every workspace on this machine, so
//! it belongs to that person, not to a project.
//!
//! Agents always work in English. When `BossLanguage` is not English (`is_translation_active`),
//! Mellos Workstation translates bidirectionally between English and the BOSS's language at the
//! interface boundary.

use serde::Serialize;
use thiserror::Error;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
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

    /// Whether Mellos Workstation performs bidirectional translation at the interface boundary.
    /// English turns outer translation off; any non-English BOSS language activates it.
    #[must_use]
    pub const fn is_translation_active(self) -> bool {
        !matches!(self, Self::English)
    }

    /// What every agent is told about working language in its session brief.
    ///
    /// Agents always write in English so conversations, messages, charters, instructions and
    /// project documents stay English-first; when `is_translation_active` is true, agents are
    /// explicitly told not to translate or switch away from English themselves.
    #[must_use]
    pub fn agent_instruction(self) -> String {
        if self.is_translation_active() {
            format!(
                "Work strictly in English. Write everything in English: your replies in this \
                 terminal, messages to other units, status reports, charters, instructions and \
                 project documents. Mellos automatically translates between English and {name} for \
                 the BOSS at the interface boundary — never translate into {name} or switch away \
                 from English yourself, even if an incoming message, pasted snippet or existing \
                 document contains {name}. Code, identifiers, file names and commit messages stay \
                 as the project already writes them.",
                name = self.name()
            )
        } else {
            "Work in English. Write everything a person reads in English: your replies in this \
             terminal, messages to other units, status reports, charters, instructions and \
             project documents. Code, identifiers, file names and commit messages stay as the \
             project already writes them."
                .to_owned()
        }
    }
}

/// Direction of an outer bidirectional translation call.
///
/// Use [`TranslationDirection::to_boss`] or [`TranslationDirection::to_english_from`] so that
/// English-to-English no-op translations are ruled out at construction time.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum TranslationDirection {
    /// Translate non-English BOSS input into English.
    ToEnglish,
    /// Translate English agent/workspace text into the BOSS's non-English language.
    ToBoss(BossLanguage),
}

impl TranslationDirection {
    /// Returns `Some(ToEnglish)` when `source_language` uses outer translation, or `None` for
    /// English.
    #[must_use]
    pub const fn to_english_from(source_language: BossLanguage) -> Option<Self> {
        if source_language.is_translation_active() {
            Some(Self::ToEnglish)
        } else {
            None
        }
    }

    /// Returns `Some(ToBoss(target_language))` when `target_language` uses outer translation, or
    /// `None` for English.
    #[must_use]
    pub const fn to_boss(target_language: BossLanguage) -> Option<Self> {
        if target_language.is_translation_active() {
            Some(Self::ToBoss(target_language))
        } else {
            None
        }
    }

    #[must_use]
    pub const fn target_language(self) -> BossLanguage {
        match self {
            Self::ToEnglish => BossLanguage::English,
            Self::ToBoss(lang) => lang,
        }
    }

    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::ToEnglish => "to_english",
            Self::ToBoss(_) => "to_boss",
        }
    }
}
