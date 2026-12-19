use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::data::node::{AgentKind, AgentKindError, ManagedNode, NodeId, NodeIdError};
use crate::data::paths::RelDirPath;
use crate::data::project::SchemaVersion;
use crate::data::text::NonEmptyText;

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum NodeParseError {
    #[error("node.toml does not parse: {detail}")]
    Toml { detail: String },
    #[error("unsupported node.toml schema_version: {version}")]
    UnsupportedSchemaVersion { version: u32 },
    #[error("invalid node id: {source}")]
    InvalidNodeId { source: NodeIdError },
    #[error("display_name cannot be empty")]
    EmptyDisplayName,
    #[error("invalid agent '{value}': {source}")]
    InvalidAgent {
        value: String,
        source: AgentKindError,
    },
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct RawNodeFile {
    schema_version: u32,
    id: String,
    display_name: String,
    agent: String,
}

/// `dir` is where the file was found; the file itself does not say where it is.
pub fn parse_node_toml(dir: RelDirPath, text: &str) -> Result<ManagedNode, NodeParseError> {
    let raw: RawNodeFile = toml::from_str(text).map_err(|err| NodeParseError::Toml {
        detail: err.message().to_owned(),
    })?;

    SchemaVersion::parse(raw.schema_version).ok_or(NodeParseError::UnsupportedSchemaVersion {
        version: raw.schema_version,
    })?;
    let id = NodeId::parse(&raw.id).map_err(|source| NodeParseError::InvalidNodeId { source })?;
    let display_name =
        NonEmptyText::parse(&raw.display_name).map_err(|_| NodeParseError::EmptyDisplayName)?;
    let agent = AgentKind::parse(&raw.agent).map_err(|source| NodeParseError::InvalidAgent {
        value: raw.agent.clone(),
        source,
    })?;

    Ok(ManagedNode::new(id, display_name, dir, agent))
}

#[must_use]
pub fn render_node_toml(node: &ManagedNode) -> String {
    toml::to_string(&RawNodeFile {
        schema_version: SchemaVersion::V1.as_u32(),
        id: node.id().as_str().to_owned(),
        display_name: node.display_name().as_str().to_owned(),
        agent: node.agent().as_str().to_owned(),
    })
    .expect("a table of strings and integers always serializes")
}
