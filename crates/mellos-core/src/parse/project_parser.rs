use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::data::project::{ProjectConfig, SchemaVersion};
use crate::data::text::NonEmptyText;

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum ProjectParseError {
    #[error("project.toml does not parse: {detail}")]
    Toml { detail: String },
    #[error("unsupported project.toml schema_version: {version}")]
    UnsupportedSchemaVersion { version: u32 },
    #[error("project name cannot be empty")]
    EmptyProjectName,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct RawProjectFile {
    schema_version: u32,
    name: String,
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

    Ok(ProjectConfig {
        schema_version,
        name,
    })
}

#[must_use]
pub fn render_project_toml(project: &ProjectConfig) -> String {
    toml::to_string(&RawProjectFile {
        schema_version: project.schema_version.as_u32(),
        name: project.name.as_str().to_owned(),
    })
    .expect("a table of strings and integers always serializes")
}
