use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::data::glossary::{Glossary, GlossaryError, GlossaryTerm};
use crate::data::language::{BossLanguage, UnsupportedLanguage};
use crate::data::project::SchemaVersion;

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum GlossaryParseError {
    #[error("glossary.toml does not parse: {detail}")]
    Toml { detail: String },
    #[error("unsupported glossary.toml schema_version: {version}")]
    UnsupportedSchemaVersion { version: u32 },
    #[error("unsupported language in glossary.toml: {source}")]
    UnsupportedLanguage {
        #[from]
        source: UnsupportedLanguage,
    },
    #[error("invalid glossary entry: {source}")]
    InvalidGlossary {
        #[from]
        source: GlossaryError,
    },
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct RawGlossaryFile {
    schema_version: u32,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    keep: Vec<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    terms: BTreeMap<String, BTreeMap<String, String>>,
}

pub fn parse_glossary_toml(text: &str) -> Result<Glossary, GlossaryParseError> {
    let raw: RawGlossaryFile = toml::from_str(text).map_err(|err| GlossaryParseError::Toml {
        detail: err.message().to_owned(),
    })?;

    SchemaVersion::parse(raw.schema_version).ok_or(
        GlossaryParseError::UnsupportedSchemaVersion {
            version: raw.schema_version,
        },
    )?;

    let mut keep = BTreeSet::new();
    for raw_term in raw.keep {
        let term = GlossaryTerm::parse(&raw_term)?;
        if !keep.insert(term.clone()) {
            return Err(GlossaryError::DuplicateKeepTerm {
                term: term.as_str().to_owned(),
            }
            .into());
        }
    }

    let mut terms = BTreeMap::new();
    for (raw_lang, raw_pairs) in raw.terms {
        let lang = BossLanguage::parse(&raw_lang)?;
        let mut parsed_pairs = BTreeMap::new();
        for (raw_src, raw_dst) in raw_pairs {
            let src = GlossaryTerm::parse(&raw_src)?;
            let dst = GlossaryTerm::parse(&raw_dst)?;
            if parsed_pairs.insert(src.clone(), dst).is_some() {
                return Err(GlossaryError::DuplicateSourceTerm {
                    language: lang.tag(),
                    term: src.as_str().to_owned(),
                }
                .into());
            }
        }
        if !parsed_pairs.is_empty() {
            terms.insert(lang, parsed_pairs);
        }
    }

    Ok(Glossary::from_parts(keep, terms)?)
}

#[must_use]
pub fn render_glossary_toml(glossary: &Glossary) -> String {
    let keep = glossary
        .keep()
        .iter()
        .map(|term| term.as_str().to_owned())
        .collect();
    let terms = glossary
        .terms()
        .iter()
        .map(|(lang, pairs)| {
            let rendered_pairs = pairs
                .iter()
                .map(|(src, dst)| (src.as_str().to_owned(), dst.as_str().to_owned()))
                .collect();
            (lang.tag().to_owned(), rendered_pairs)
        })
        .collect();

    toml::to_string(&RawGlossaryFile {
        schema_version: SchemaVersion::V1.as_u32(),
        keep,
        terms,
    })
    .expect("a table of strings, arrays and integers always serializes")
}
