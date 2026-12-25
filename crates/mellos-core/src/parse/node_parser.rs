use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::data::node::{
    AgentKind, AgentKindError, CodexAppListing, ManagedNode, ModelName, ModelNameError, NodeId,
    NodeIdError,
};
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
    #[error("invalid model '{value}': {source}")]
    InvalidModel {
        value: String,
        source: ModelNameError,
    },
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct RawNodeFile {
    schema_version: u32,
    id: String,
    display_name: String,
    agent: String,
    /// Optional per-unit model override; omitted means the agent CLI's own default model.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    model: Option<String>,
    /// Left out, the unit's place decides: see `CodexAppListing::default_in`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    listed_in_codex_app: Option<bool>,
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
    let model = raw
        .model
        .as_deref()
        .map(|value| {
            ModelName::parse(value).map_err(|source| NodeParseError::InvalidModel {
                value: value.to_owned(),
                source,
            })
        })
        .transpose()?;

    let node = ManagedNode::new(id, display_name, dir, agent).with_model(model);
    Ok(match raw.listed_in_codex_app {
        Some(true) => node.with_codex_app_listing(CodexAppListing::Listed),
        Some(false) => node.with_codex_app_listing(CodexAppListing::Unlisted),
        None => node,
    })
}

#[must_use]
pub fn render_node_toml(node: &ManagedNode) -> String {
    toml::to_string(&RawNodeFile {
        schema_version: SchemaVersion::V1.as_u32(),
        id: node.id().as_str().to_owned(),
        display_name: node.display_name().as_str().to_owned(),
        agent: node.agent().as_str().to_owned(),
        model: node.model().map(|model| model.as_str().to_owned()),
        listed_in_codex_app: (node.codex_app_listing() != CodexAppListing::default_in(node.dir()))
            .then_some(node.codex_app_listing() == CodexAppListing::Listed),
    })
    .expect("a table of strings, integers and booleans always serializes")
}
