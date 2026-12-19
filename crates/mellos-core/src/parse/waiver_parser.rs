use std::collections::BTreeSet;

use serde::Deserialize;
use thiserror::Error;

use crate::data::node::{NodeId, NodeIdError};
use crate::data::paths::{PathError, RelFilePath};
use crate::data::project::SchemaVersion;
use crate::data::text::NonEmptyText;
use crate::data::timestamp::{TimestampError, TimestampMs};
use crate::data::waiver::{PersistedWaiverParams, Waiver, WaiverError, WaiverId};

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum WaiverParseError {
    #[error("invalid TOML syntax in waivers.toml: {detail}")]
    TomlSyntax { detail: String },
    #[error("unsupported waivers.toml schema_version: {version}")]
    UnsupportedSchemaVersion { version: u32 },
    #[error("invalid waiver id at entry {index}")]
    InvalidWaiverId { index: usize },
    #[error("duplicate waiver id '{id}'")]
    DuplicateWaiverId { id: WaiverId },
    #[error("invalid node_id at waiver '{id}': {source}")]
    InvalidNodeId { id: WaiverId, source: NodeIdError },
    #[error("empty rule at waiver '{id}'")]
    EmptyRule { id: WaiverId },
    #[error("empty reason at waiver '{id}'")]
    EmptyReason { id: WaiverId },
    #[error("empty approval_rationale at waiver '{id}'")]
    EmptyApprovalRationale { id: WaiverId },
    #[error("invalid timestamp in field '{field}' at waiver '{id}': {source}")]
    InvalidTimestamp {
        id: WaiverId,
        field: &'static str,
        source: TimestampError,
    },
    #[error("invalid scope_files entry '{value}' at waiver '{id}': {source}")]
    InvalidScopeFile {
        id: WaiverId,
        value: String,
        source: PathError,
    },
    #[error("waiver '{id}' violates domain invariant: {source}")]
    WaiverInvariant { id: WaiverId, source: WaiverError },
}

#[derive(Deserialize)]
#[serde(untagged)]
enum RawTimestamp {
    Rfc3339(String),
    EpochMs(u64),
}

impl RawTimestamp {
    fn parse(self) -> Result<TimestampMs, TimestampError> {
        match self {
            Self::Rfc3339(s) => TimestampMs::parse_rfc3339(&s),
            Self::EpochMs(ms) => Ok(TimestampMs::from_epoch_ms(ms)),
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawWaiversFile {
    schema_version: u32,
    #[serde(default)]
    waivers: Vec<RawWaiverEntry>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawWaiverEntry {
    id: String,
    node_id: String,
    rule: String,
    reason: String,
    scope_files: Vec<String>,
    approved_by_boss: bool,
    approved_at: RawTimestamp,
    approval_rationale: String,
    expires_at: RawTimestamp,
}

/// Parses `.mellos/waivers.toml` once at the boundary into verified `Waiver` records.
pub fn parse_waivers_toml(text: &str) -> Result<Vec<Waiver>, WaiverParseError> {
    let raw: RawWaiversFile = toml::from_str(text).map_err(|err| WaiverParseError::TomlSyntax {
        detail: err.to_string(),
    })?;

    let _schema = SchemaVersion::parse(raw.schema_version).ok_or(
        WaiverParseError::UnsupportedSchemaVersion {
            version: raw.schema_version,
        },
    )?;

    let mut seen_ids = BTreeSet::new();
    let mut waivers = Vec::with_capacity(raw.waivers.len());

    for (index, entry) in raw.waivers.into_iter().enumerate() {
        let id =
            WaiverId::parse(&entry.id).map_err(|_| WaiverParseError::InvalidWaiverId { index })?;
        if !seen_ids.insert(id.clone()) {
            return Err(WaiverParseError::DuplicateWaiverId { id });
        }

        let node_id =
            NodeId::parse(&entry.node_id).map_err(|source| WaiverParseError::InvalidNodeId {
                id: id.clone(),
                source,
            })?;
        let rule = NonEmptyText::parse(&entry.rule)
            .map_err(|_| WaiverParseError::EmptyRule { id: id.clone() })?;
        let reason = NonEmptyText::parse(&entry.reason)
            .map_err(|_| WaiverParseError::EmptyReason { id: id.clone() })?;
        let approval_rationale = NonEmptyText::parse(&entry.approval_rationale)
            .map_err(|_| WaiverParseError::EmptyApprovalRationale { id: id.clone() })?;

        let approved_at =
            entry
                .approved_at
                .parse()
                .map_err(|source| WaiverParseError::InvalidTimestamp {
                    id: id.clone(),
                    field: "approved_at",
                    source,
                })?;
        let expires_at =
            entry
                .expires_at
                .parse()
                .map_err(|source| WaiverParseError::InvalidTimestamp {
                    id: id.clone(),
                    field: "expires_at",
                    source,
                })?;

        let mut scope_files = Vec::with_capacity(entry.scope_files.len());
        for raw_file in entry.scope_files {
            let parsed = RelFilePath::parse(&raw_file).map_err(|source| {
                WaiverParseError::InvalidScopeFile {
                    id: id.clone(),
                    value: raw_file,
                    source,
                }
            })?;
            scope_files.push(parsed);
        }

        if !entry.approved_by_boss {
            return Err(WaiverParseError::WaiverInvariant {
                id,
                source: WaiverError::BossAuthorityRequired,
            });
        }

        let waiver = Waiver::from_verified_toml_record(PersistedWaiverParams {
            id: id.clone(),
            node_id,
            rule,
            reason,
            scope_files,
            approved_at,
            approval_rationale,
            expires_at,
        })
        .map_err(|source| WaiverParseError::WaiverInvariant { id, source })?;

        waivers.push(waiver);
    }

    Ok(waivers)
}
