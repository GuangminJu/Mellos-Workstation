use std::num::NonZeroU16;

use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::data::project::{ConcurrencyPolicy, ProjectConfig, SchemaVersion, WakePolicy};
use crate::data::text::NonEmptyText;

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum ProjectParseError {
    #[error("project.toml does not parse: {detail}")]
    Toml { detail: String },
    #[error("unsupported project.toml schema_version: {version}")]
    UnsupportedSchemaVersion { version: u32 },
    #[error("project name cannot be empty")]
    EmptyProjectName,
    #[error("concurrency.max_active_agents must be >= 1")]
    InvalidMaxActiveAgents,
    #[error(
        "invalid concurrency.wake_policy '{value}' (expected 'on_demand', 'lru_evict', 'queue' or 'reject_when_full')"
    )]
    InvalidWakePolicy { value: String },
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct RawProjectFile {
    schema_version: u32,
    name: String,
    concurrency: RawConcurrency,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct RawConcurrency {
    max_active_agents: u16,
    wake_policy: String,
}

pub fn parse_project_toml(text: &str) -> Result<ProjectConfig, ProjectParseError> {
    let raw: RawProjectFile = toml::from_str(text).map_err(|err| ProjectParseError::Toml {
        detail: err.message().to_owned(),
    })?;

    let schema_version = SchemaVersion::parse(raw.schema_version).ok_or(
        ProjectParseError::UnsupportedSchemaVersion {
            version: raw.schema_version,
        },
    )?;
    let name = NonEmptyText::parse(&raw.name).map_err(|_| ProjectParseError::EmptyProjectName)?;
    let max_active_agents = NonZeroU16::new(raw.concurrency.max_active_agents)
        .ok_or(ProjectParseError::InvalidMaxActiveAgents)?;
    let wake_policy = WakePolicy::parse(&raw.concurrency.wake_policy).ok_or_else(|| {
        ProjectParseError::InvalidWakePolicy {
            value: raw.concurrency.wake_policy.clone(),
        }
    })?;

    Ok(ProjectConfig {
        schema_version,
        name,
        concurrency: ConcurrencyPolicy {
            max_active_agents,
            wake_policy,
        },
    })
}

#[must_use]
pub fn render_project_toml(project: &ProjectConfig) -> String {
    toml::to_string(&RawProjectFile {
        schema_version: project.schema_version.as_u32(),
        name: project.name.as_str().to_owned(),
        concurrency: RawConcurrency {
            max_active_agents: project.concurrency.max_active_agents.get(),
            wake_policy: project.concurrency.wake_policy.as_str().to_owned(),
        },
    })
    .expect("a table of strings and integers always serializes")
}
