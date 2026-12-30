//! The language the BOSS reads and writes. One person runs every workspace on this machine, so
//! it belongs to that person, not to a project.
//!
//! Agents keep working communication and default internal documents in English. When
//! `BossLanguage` is not English (`is_translation_active`), Mellos Workstation translates
//! bidirectionally between English and the BOSS's language at the interface boundary, while
//! explicitly requested non-English deliverables (presentations, UI, localization, user-facing
//! documents) are written in the language requested.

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
    /// Agents keep their working communication and default internal documents in English; when
    /// `is_translation_active` is true, they are told not to translate replies or internal
    /// communication themselves because Mellos translates at the UI boundary. Both modes explicitly
    /// allow deliverables, documents, presentations, UI, or localizations requested in another
    /// language to be produced in the requested language.
    #[must_use]
    pub fn agent_instruction(self) -> String {
        if self.is_translation_active() {
            format!(
                "Keep your working communication in English: your replies in this terminal, \
                 messages to other units, status reports, tickets, charters, instructions, and \
                 internal project documents by default. Mellos automatically translates these \
                 between English and {name} for the BOSS at the interface boundary, so do not \
                 translate your replies or internal communication into {name} or drift out of \
                 English merely because an incoming message, pasted snippet, or existing file \
                 contains {name}. However, whenever the BOSS or a task explicitly asks for a \
                 deliverable, document, presentation, UI, or localization in {name} or another \
                 language (such as a PPT, localized UI, or user-facing guide in {name}), write \
                 that artifact in the requested language while keeping your terminal replies and \
                 inter-unit communication in English. Code, identifiers, file names and commit \
                 messages stay as the project already writes them.",
                name = self.name()
            )
        } else {
            "Keep your working communication in English: your replies in this terminal, messages \
             to other units, status reports, tickets, charters, instructions, and internal \
             project documents by default. Whenever the BOSS or a task explicitly asks for a \
             deliverable, document, presentation, UI, or localization in another language, write \
             that artifact in the requested language while keeping your terminal replies and \
             inter-unit communication in English. Code, identifiers, file names and commit \
             messages stay as the project already writes them."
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
