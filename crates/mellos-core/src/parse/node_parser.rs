use serde::Deserialize;
use thiserror::Error;

use crate::data::node::{
    AgentKind, AgentKindError, ContractApprover, DirectoryMode, GitMode, ManagedNode,
    ManagedNodeParams, NodeError, NodeId, NodeIdError,
};
use crate::data::paths::{PathError, RelDirPath, RelGlob};
use crate::data::project::SchemaVersion;
use crate::data::text::NonEmptyText;
use crate::data::timestamp::{TimestampError, TimestampMs};

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum NodeParseError {
    #[error("invalid TOML syntax in node.toml: {detail}")]
    TomlSyntax { detail: String },
    #[error("unsupported node.toml schema_version: {version}")]
    UnsupportedSchemaVersion { version: u32 },
    #[error("invalid node id: {source}")]
    InvalidNodeId { source: NodeIdError },
    #[error("display_name cannot be empty")]
    EmptyDisplayName,
    #[error("invalid node mode '{value}'")]
    InvalidMode { value: String },
    #[error("invalid agent '{value}': {source}")]
    InvalidAgent {
        value: String,
        source: AgentKindError,
    },
    #[error("invalid fallback_agents entry '{value}': {source}")]
    InvalidFallbackAgent {
        value: String,
        source: AgentKindError,
    },
    #[error("invalid git_mode '{value}'")]
    InvalidGitMode { value: String },
    #[error("invalid allowed_deps entry '{value}': {source}")]
    InvalidAllowedDep { value: String, source: NodeIdError },
    #[error("invalid allowed_readers entry '{value}': {source}")]
    InvalidAllowedReader { value: String, source: NodeIdError },
    #[error("invalid contract approver '{value}' (expected 'parent' or 'boss')")]
    InvalidContractApprover { value: String },
    #[error("invalid glob '{value}' in field '{field}': {source}")]
    InvalidGlob {
        field: &'static str,
        value: String,
        source: PathError,
    },
    #[error("invalid sandbox expires_at timestamp: {source}")]
    InvalidSandboxExpiry { source: TimestampError },
    #[error("field '{field}' is not permitted for directory mode '{mode}'")]
    UnexpectedFieldForMode {
        mode: &'static str,
        field: &'static str,
    },
    #[error("node invariant violation: {source}")]
    NodeInvariant {
        #[from]
        source: NodeError,
    },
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
struct RawNodeFile {
    schema_version: u32,
    id: String,
    display_name: String,
    mode: String,
    agent: Option<String>,
    #[serde(default)]
    fallback_agents: Vec<String>,
    #[serde(default = "default_git_mode")]
    git_mode: String,
    #[serde(default)]
    watch_voice: bool,
    #[serde(default)]
    agent_sandbox: bool,
    own_writable_globs: Option<Vec<String>>,
    allowed_deps: Option<Vec<String>>,
    public_api_globs: Option<Vec<String>>,
    allowed_readers: Option<Vec<String>>,
    approver: Option<String>,
    expires_at: Option<RawTimestamp>,
}

fn default_git_mode() -> String {
    "inherit".to_owned()
}

fn reject_if_some<T>(
    opt: Option<&T>,
    mode: &'static str,
    field: &'static str,
) -> Result<(), NodeParseError> {
    if opt.is_some() {
        return Err(NodeParseError::UnexpectedFieldForMode { mode, field });
    }
    Ok(())
}

fn parse_globs(
    raw: Option<Vec<String>>,
    field: &'static str,
) -> Result<Vec<RelGlob>, NodeParseError> {
    let Some(list) = raw else {
        return Ok(Vec::new());
    };
    let mut out = Vec::with_capacity(list.len());
    for item in list {
        let glob = RelGlob::parse(&item).map_err(|source| NodeParseError::InvalidGlob {
            field,
            value: item,
            source,
        })?;
        out.push(glob);
    }
    Ok(out)
}

/// Parses the mode and its mode-specific fields, taking them out of `raw`.
fn parse_directory_mode(raw: &mut RawNodeFile) -> Result<DirectoryMode, NodeParseError> {
    let mode = match raw.mode.trim() {
        "manager" => {
            reject_if_some(raw.allowed_deps.as_ref(), "manager", "allowed_deps")?;
            reject_if_some(raw.public_api_globs.as_ref(), "manager", "public_api_globs")?;
            reject_if_some(raw.allowed_readers.as_ref(), "manager", "allowed_readers")?;
            reject_if_some(raw.approver.as_ref(), "manager", "approver")?;
            reject_if_some(raw.expires_at.as_ref(), "manager", "expires_at")?;
            let own_writable_globs =
                parse_globs(raw.own_writable_globs.take(), "own_writable_globs")?;
            DirectoryMode::Manager { own_writable_globs }
        }
        "leaf" => {
            reject_if_some(
                raw.own_writable_globs.as_ref(),
                "leaf",
                "own_writable_globs",
            )?;
            reject_if_some(raw.allowed_readers.as_ref(), "leaf", "allowed_readers")?;
            reject_if_some(raw.approver.as_ref(), "leaf", "approver")?;
            reject_if_some(raw.expires_at.as_ref(), "leaf", "expires_at")?;
            let mut allowed_deps = Vec::new();
            if let Some(raw_deps) = raw.allowed_deps.take() {
                for dep in raw_deps {
                    let dep_id = NodeId::parse(&dep).map_err(|source| {
                        NodeParseError::InvalidAllowedDep { value: dep, source }
                    })?;
                    allowed_deps.push(dep_id);
                }
            }
            let public_api_globs = parse_globs(raw.public_api_globs.take(), "public_api_globs")?;
            DirectoryMode::Leaf {
                allowed_deps,
                public_api_globs,
            }
        }
        "contract" => {
            reject_if_some(
                raw.own_writable_globs.as_ref(),
                "contract",
                "own_writable_globs",
            )?;
            reject_if_some(raw.allowed_deps.as_ref(), "contract", "allowed_deps")?;
            reject_if_some(raw.expires_at.as_ref(), "contract", "expires_at")?;
            let mut allowed_readers = Vec::new();
            if let Some(raw_readers) = raw.allowed_readers.take() {
                for reader in raw_readers {
                    let reader_id = NodeId::parse(&reader).map_err(|source| {
                        NodeParseError::InvalidAllowedReader {
                            value: reader,
                            source,
                        }
                    })?;
                    allowed_readers.push(reader_id);
                }
            }
            let approver = match raw.approver.take() {
                Some(value) => ContractApprover::parse(&value)
                    .ok_or(NodeParseError::InvalidContractApprover { value })?,
                None => ContractApprover::Parent,
            };
            let public_api_globs = parse_globs(raw.public_api_globs.take(), "public_api_globs")?;
            DirectoryMode::Contract {
                allowed_readers,
                approver,
                public_api_globs,
            }
        }
        "frozen" => {
            reject_if_some(
                raw.own_writable_globs.as_ref(),
                "frozen",
                "own_writable_globs",
            )?;
            reject_if_some(raw.allowed_deps.as_ref(), "frozen", "allowed_deps")?;
            reject_if_some(raw.public_api_globs.as_ref(), "frozen", "public_api_globs")?;
            reject_if_some(raw.allowed_readers.as_ref(), "frozen", "allowed_readers")?;
            reject_if_some(raw.approver.as_ref(), "frozen", "approver")?;
            reject_if_some(raw.expires_at.as_ref(), "frozen", "expires_at")?;
            DirectoryMode::Frozen
        }
        "sandbox" => {
            reject_if_some(
                raw.own_writable_globs.as_ref(),
                "sandbox",
                "own_writable_globs",
            )?;
            reject_if_some(raw.allowed_deps.as_ref(), "sandbox", "allowed_deps")?;
            reject_if_some(raw.public_api_globs.as_ref(), "sandbox", "public_api_globs")?;
            reject_if_some(raw.allowed_readers.as_ref(), "sandbox", "allowed_readers")?;
            reject_if_some(raw.approver.as_ref(), "sandbox", "approver")?;
            let expires_at = match raw.expires_at.take() {
                Some(ts) => Some(
                    ts.parse()
                        .map_err(|source| NodeParseError::InvalidSandboxExpiry { source })?,
                ),
                None => None,
            };
            DirectoryMode::Sandbox { expires_at }
        }
        other => {
            return Err(NodeParseError::InvalidMode {
                value: other.to_owned(),
            });
        }
    };

    Ok(mode)
}

/// Parses `<dir>/.mellos/node.toml` once at the boundary into a valid-by-construction `ManagedNode`.
pub fn parse_node_toml(dir: RelDirPath, text: &str) -> Result<ManagedNode, NodeParseError> {
    let raw: RawNodeFile = toml::from_str(text).map_err(|err| NodeParseError::TomlSyntax {
        detail: err.to_string(),
    })?;

    let _schema = SchemaVersion::parse(raw.schema_version).ok_or(
        NodeParseError::UnsupportedSchemaVersion {
            version: raw.schema_version,
        },
    )?;

    let mut raw = raw;
    let mode = parse_directory_mode(&mut raw)?;
    let core = raw;

    let id = NodeId::parse(&core.id).map_err(|source| NodeParseError::InvalidNodeId { source })?;
    let display_name =
        NonEmptyText::parse(&core.display_name).map_err(|_| NodeParseError::EmptyDisplayName)?;
    let git_mode =
        GitMode::parse(&core.git_mode).ok_or_else(|| NodeParseError::InvalidGitMode {
            value: core.git_mode.clone(),
        })?;

    let agent = match core.agent {
        Some(value) => Some(
            AgentKind::parse(&value)
                .map_err(|source| NodeParseError::InvalidAgent { value, source })?,
        ),
        None => None,
    };

    let mut fallback_agents = Vec::with_capacity(core.fallback_agents.len());
    for value in core.fallback_agents {
        let parsed = AgentKind::parse(&value)
            .map_err(|source| NodeParseError::InvalidFallbackAgent { value, source })?;
        fallback_agents.push(parsed);
    }

    let node = ManagedNode::new(ManagedNodeParams {
        id,
        display_name,
        dir,
        mode,
        agent,
        fallback_agents,
        git_mode,
        watch_voice: core.watch_voice,
        agent_sandbox: core.agent_sandbox,
    })?;

    Ok(node)
}
