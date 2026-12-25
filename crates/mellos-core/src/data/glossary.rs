//! Pure domain model for translation glossaries (built-in defaults + user-level overrides).

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

use serde::Serialize;
use thiserror::Error;

use crate::data::language::{BossLanguage, TranslationDirection};
use crate::data::sha256::Sha256Hasher;

pub const MAX_GLOSSARY_TERM_CHARS: usize = 128;
pub const MAX_GLOSSARY_KEEP_ENTRIES: usize = 512;
pub const MAX_GLOSSARY_TERMS_PER_LANGUAGE: usize = 1024;

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum GlossaryError {
    #[error("glossary term cannot be empty or whitespace-only")]
    EmptyTerm,
    #[error("glossary term cannot contain newlines or control characters: '{raw}'")]
    ControlCharInTerm { raw: String },
    #[error(
        "glossary term exceeds maximum length of {max_chars} characters (got {actual_chars}): '{raw}'"
    )]
    TermTooLong {
        raw: String,
        max_chars: usize,
        actual_chars: usize,
    },
    #[error("glossary keep list exceeds maximum of {max} entries (got {actual})")]
    TooManyKeepEntries { max: usize, actual: usize },
    #[error("glossary terms for '{language}' exceed maximum of {max} entries (got {actual})")]
    TooManyTermsForLanguage {
        language: &'static str,
        max: usize,
        actual: usize,
    },
    #[error("glossary contains duplicate keep term differing only in case: '{term}'")]
    DuplicateKeepTerm { term: String },
    #[error(
        "glossary for '{language}' contains duplicate source term differing only in case: '{term}'"
    )]
    DuplicateSourceTerm {
        language: &'static str,
        term: String,
    },
    #[error("glossary term '{term}' cannot appear in both keep and terms.{language}")]
    KeepAndTermConflict {
        language: &'static str,
        term: String,
    },
    #[error("glossary cannot define translation targets for English ('en')")]
    EnglishTargetNotAllowed,
}

/// Validated single-line glossary term: trimmed, non-empty, bounded length, no control chars
/// (preventing prompt injection across lines).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
#[serde(transparent)]
pub struct GlossaryTerm(String);

impl GlossaryTerm {
    pub fn parse(raw: &str) -> Result<Self, GlossaryError> {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return Err(GlossaryError::EmptyTerm);
        }
        if trimmed.chars().any(char::is_control) {
            return Err(GlossaryError::ControlCharInTerm {
                raw: trimmed.to_owned(),
            });
        }
        let actual_chars = trimmed.chars().count();
        if actual_chars > MAX_GLOSSARY_TERM_CHARS {
            return Err(GlossaryError::TermTooLong {
                raw: trimmed.to_owned(),
                max_chars: MAX_GLOSSARY_TERM_CHARS,
                actual_chars,
            });
        }
        Ok(Self(trimmed.to_owned()))
    }

    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for GlossaryTerm {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// Canonical translation glossary holding keep-verbatim terms and per-language English-to-target
/// mappings (reversed automatically for `TranslationDirection::ToEnglish`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Glossary {
    keep: BTreeSet<GlossaryTerm>,
    terms: BTreeMap<BossLanguage, BTreeMap<GlossaryTerm, GlossaryTerm>>,
}

/// The subset of a [`Glossary`] whose entries appear in a specific source text, together with a
/// deterministic SHA-256 fingerprint for translation cache keying.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RelevantGlossary {
    keep: Vec<GlossaryTerm>,
    pairs: Vec<(GlossaryTerm, GlossaryTerm)>,
    fingerprint: String,
}

impl RelevantGlossary {
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.keep.is_empty() && self.pairs.is_empty()
    }

    #[must_use]
    pub fn keep(&self) -> &[GlossaryTerm] {
        &self.keep
    }

    /// `(source_term, target_term)` pairs ordered in the active translation direction.
    #[must_use]
    pub fn pairs(&self) -> &[(GlossaryTerm, GlossaryTerm)] {
        &self.pairs
    }

    #[must_use]
    pub fn fingerprint(&self) -> &str {
        &self.fingerprint
    }
}

const BUILTIN_KEEP: &[&str] = &[
    "BOSS",
    "Mellos",
    "Mellos Workstation",
    "mellosd",
    "agy",
    "Codex",
    "Claude",
    "Claude Code",
    "ConPTY",
    "PTY",
    "HTTP",
    "WebSocket",
    "SQLite",
    "TOML",
    "JSON",
    "RFC 3339",
    "OSC 7501",
    "Mellos Coding",
    "Mellos Mapping",
];

const BUILTIN_ZH_CN_TERMS: &[(&str, &str)] = &[
    ("charter", "章程"),
    ("emergency stop", "急停"),
    ("inbox", "收件箱"),
    ("instructions", "指令"),
    ("peer", "同级"),
    ("root unit", "根单元"),
    ("session brief", "会话简报"),
    ("status summary", "状态摘要"),
    ("subordinate", "下级"),
    ("superior", "上级"),
    ("unit", "单元"),
    ("workspace", "工作区"),
];

impl Glossary {
    #[must_use]
    pub const fn empty() -> Self {
        Self {
            keep: BTreeSet::new(),
            terms: BTreeMap::new(),
        }
    }

    /// Built-in default glossary for Mellos Workstation domain terminology.
    #[must_use]
    pub fn builtin() -> Self {
        let keep = BUILTIN_KEEP
            .iter()
            .map(|term| GlossaryTerm::parse(term).expect("built-in keep term is valid"))
            .collect();
        let zh_terms = BUILTIN_ZH_CN_TERMS
            .iter()
            .map(|(en, zh)| {
                (
                    GlossaryTerm::parse(en).expect("built-in English term is valid"),
                    GlossaryTerm::parse(zh).expect("built-in zh-CN term is valid"),
                )
            })
            .collect();
        let mut terms = BTreeMap::new();
        terms.insert(BossLanguage::SimplifiedChinese, zh_terms);
        Self::from_parts(keep, terms).expect("built-in glossary satisfies all invariants")
    }

    pub fn from_parts(
        keep: BTreeSet<GlossaryTerm>,
        terms: BTreeMap<BossLanguage, BTreeMap<GlossaryTerm, GlossaryTerm>>,
    ) -> Result<Self, GlossaryError> {
        if keep.len() > MAX_GLOSSARY_KEEP_ENTRIES {
            return Err(GlossaryError::TooManyKeepEntries {
                max: MAX_GLOSSARY_KEEP_ENTRIES,
                actual: keep.len(),
            });
        }

        let mut keep_folded = BTreeSet::new();
        for term in &keep {
            let folded = fold_case(term.as_str());
            if !keep_folded.insert(folded) {
                return Err(GlossaryError::DuplicateKeepTerm {
                    term: term.as_str().to_owned(),
                });
            }
        }

        for (&lang, lang_terms) in &terms {
            if !lang.is_translation_active() {
                return Err(GlossaryError::EnglishTargetNotAllowed);
            }
            if lang_terms.len() > MAX_GLOSSARY_TERMS_PER_LANGUAGE {
                return Err(GlossaryError::TooManyTermsForLanguage {
                    language: lang.tag(),
                    max: MAX_GLOSSARY_TERMS_PER_LANGUAGE,
                    actual: lang_terms.len(),
                });
            }
            let mut seen_sources = BTreeSet::new();
            for source in lang_terms.keys() {
                let folded = fold_case(source.as_str());
                if keep_folded.contains(&folded) {
                    return Err(GlossaryError::KeepAndTermConflict {
                        language: lang.tag(),
                        term: source.as_str().to_owned(),
                    });
                }
                if !seen_sources.insert(folded) {
                    return Err(GlossaryError::DuplicateSourceTerm {
                        language: lang.tag(),
                        term: source.as_str().to_owned(),
                    });
                }
            }
        }

        Ok(Self { keep, terms })
    }

    /// Merges `overlay` onto `self`, with `overlay` winning on conflicts:
    /// - an overlay `keep` entry overrides any case-matching `terms` entry from `self`;
    /// - an overlay `terms[lang]` entry overrides any case-matching `keep` or `terms[lang]` entry
    ///   from `self`.
    pub fn merge(&self, overlay: &Self) -> Result<Self, GlossaryError> {
        let mut keep = self.keep.clone();
        let mut terms = self.terms.clone();

        for overlay_keep in &overlay.keep {
            let folded = fold_case(overlay_keep.as_str());
            keep.retain(|existing| fold_case(existing.as_str()) != folded);
            for lang_terms in terms.values_mut() {
                lang_terms.retain(|source, _| fold_case(source.as_str()) != folded);
            }
            keep.insert(overlay_keep.clone());
        }

        for (&lang, overlay_terms) in &overlay.terms {
            let entry = terms.entry(lang).or_default();
            for (source, target) in overlay_terms {
                let folded = fold_case(source.as_str());
                keep.retain(|existing| fold_case(existing.as_str()) != folded);
                entry.retain(|existing_src, _| fold_case(existing_src.as_str()) != folded);
                entry.insert(source.clone(), target.clone());
            }
        }

        terms.retain(|_, map| !map.is_empty());
        Self::from_parts(keep, terms)
    }

    #[must_use]
    pub const fn keep(&self) -> &BTreeSet<GlossaryTerm> {
        &self.keep
    }

    #[must_use]
    pub fn terms_for(
        &self,
        language: BossLanguage,
    ) -> Option<&BTreeMap<GlossaryTerm, GlossaryTerm>> {
        self.terms.get(&language)
    }

    #[must_use]
    pub const fn terms(&self) -> &BTreeMap<BossLanguage, BTreeMap<GlossaryTerm, GlossaryTerm>> {
        &self.terms
    }

    /// Extracts only the glossary entries that appear in `text` for `direction`, along with a
    /// deterministic SHA-256 fingerprint of that subset.
    #[must_use]
    pub fn relevant_for(&self, text: &str, direction: TranslationDirection) -> RelevantGlossary {
        let mut keep: Vec<GlossaryTerm> = self
            .keep
            .iter()
            .filter(|term| text_contains_term(text, term.as_str()))
            .cloned()
            .collect();
        keep.sort();

        let mut pairs: Vec<(GlossaryTerm, GlossaryTerm)> = match direction {
            TranslationDirection::ToBoss(lang) => self
                .terms
                .get(&lang)
                .map(|lang_terms| {
                    lang_terms
                        .iter()
                        .filter(|(en, _)| text_contains_term(text, en.as_str()))
                        .map(|(en, target)| (en.clone(), target.clone()))
                        .collect()
                })
                .unwrap_or_default(),
            TranslationDirection::ToEnglish => {
                let mut matched = Vec::new();
                for lang_terms in self.terms.values() {
                    for (en, target) in lang_terms {
                        if text_contains_term(text, target.as_str()) {
                            matched.push((target.clone(), en.clone()));
                        }
                    }
                }
                matched
            }
        };
        pairs.sort();
        pairs.dedup();

        let fingerprint = fingerprint_relevant(direction, &keep, &pairs);
        RelevantGlossary {
            keep,
            pairs,
            fingerprint,
        }
    }
}

fn fingerprint_relevant(
    direction: TranslationDirection,
    keep: &[GlossaryTerm],
    pairs: &[(GlossaryTerm, GlossaryTerm)],
) -> String {
    let mut hasher = Sha256Hasher::new();
    hasher.update_len_prefixed(b"mellos.glossary.subset.v1");
    hasher.update_len_prefixed(direction.as_str().as_bytes());
    hasher.update_len_prefixed(direction.target_language().tag().as_bytes());
    hasher.update(&(keep.len() as u64).to_be_bytes());
    for term in keep {
        hasher.update_len_prefixed(term.as_str().as_bytes());
    }
    hasher.update(&(pairs.len() as u64).to_be_bytes());
    for (src, dst) in pairs {
        hasher.update_len_prefixed(src.as_str().as_bytes());
        hasher.update_len_prefixed(dst.as_str().as_bytes());
    }
    hasher.finalize_hex()
}

fn fold_case(text: &str) -> String {
    text.chars().flat_map(char::to_lowercase).collect()
}

/// Matches `needle` inside `haystack`:
/// - Non-ASCII terms (e.g. CJK) use case-insensitive substring matching (no spaces between words).
/// - ASCII terms use case-insensitive matching with ASCII word boundaries on both sides, allowing
///   simple English plural `s` when the term ends in an ASCII letter.
fn text_contains_term(haystack: &str, needle: &str) -> bool {
    if needle.is_empty() || haystack.is_empty() {
        return false;
    }
    if !needle.is_ascii() {
        return fold_case(haystack).contains(&fold_case(needle));
    }

    let hay = haystack.as_bytes();
    let ned = needle.as_bytes();
    if ned.len() > hay.len() {
        return false;
    }
    let starts_word = ned[0].is_ascii_alphanumeric();
    let ends_word = ned[ned.len() - 1].is_ascii_alphanumeric();
    let ends_letter = ned[ned.len() - 1].is_ascii_alphabetic();

    for start in 0..=hay.len() - ned.len() {
        if !hay[start..start + ned.len()].eq_ignore_ascii_case(ned) {
            continue;
        }
        let left_ok = !starts_word || start == 0 || !hay[start - 1].is_ascii_alphanumeric();
        if !left_ok {
            continue;
        }
        let end = start + ned.len();
        if !ends_word || end == hay.len() || !hay[end].is_ascii_alphanumeric() {
            return true;
        }
        // Allow simple English plural suffix 's' (e.g. "unit" matching "units").
        if ends_letter
            && hay[end].eq_ignore_ascii_case(&b's')
            && (end + 1 == hay.len() || !hay[end + 1].is_ascii_alphanumeric())
        {
            return true;
        }
    }
    false
}
