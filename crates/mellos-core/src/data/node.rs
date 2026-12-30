use serde::Serialize;
use thiserror::Error;

use crate::data::paths::RelDirPath;
use crate::data::text::NonEmptyText;

pub const MAX_NODE_ID_LEN: usize = 128;
pub const MAX_AGENT_NAME_LEN: usize = 48;
pub const MAX_MODEL_NAME_LEN: usize = 128;

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum NodeIdError {
    #[error("node id cannot be empty")]
    Empty,
    #[error("node id exceeds maximum length of {max_len}")]
    TooLong { max_len: usize },
    #[error("node id contains invalid segment '{segment}'")]
    InvalidSegment { segment: String },
    #[error("node id contains invalid character '{ch}' (allowed: a-z, 0-9, '-', '_', '/')")]
    InvalidChar { ch: char },
}

/// Validated canonical node identifier (e.g. `"root"`, `"source/game-core"`).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
#[serde(transparent)]
pub struct NodeId(String);

impl NodeId {
    pub fn parse(raw: &str) -> Result<Self, NodeIdError> {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return Err(NodeIdError::Empty);
        }
        if trimmed.len() > MAX_NODE_ID_LEN {
            return Err(NodeIdError::TooLong {
                max_len: MAX_NODE_ID_LEN,
            });
        }
        if trimmed.starts_with('/') || trimmed.ends_with('/') {
            return Err(NodeIdError::InvalidSegment {
                segment: trimmed.to_owned(),
            });
        }
        for segment in trimmed.split('/') {
            if segment.is_empty() || segment == "." || segment == ".." {
                return Err(NodeIdError::InvalidSegment {
                    segment: segment.to_owned(),
                });
            }
            for ch in segment.chars() {
                if !matches!(ch, 'a'..='z' | '0'..='9' | '-' | '_') {
                    return Err(NodeIdError::InvalidChar { ch });
                }
            }
        }
        Ok(Self(trimmed.to_owned()))
    }

    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Display for NodeId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum AgentKindError {
    #[error("agent name cannot be empty")]
    Empty,
    #[error("agent name exceeds maximum length of {max_len}")]
    TooLong { max_len: usize },
    #[error("agent name contains invalid character '{ch}' (allowed: a-z, 0-9, '-', '_')")]
    InvalidChar { ch: char },
    #[error("'{name}' is a built-in agent kind, not a custom agent name")]
    ReservedBuiltInName { name: String },
}

/// Validated custom agent identifier (guaranteed not to collide with built-in agent names).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
#[serde(transparent)]
pub struct CustomAgentName(String);

impl CustomAgentName {
    pub fn parse(raw: &str) -> Result<Self, AgentKindError> {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return Err(AgentKindError::Empty);
        }
        if trimmed.len() > MAX_AGENT_NAME_LEN {
            return Err(AgentKindError::TooLong {
                max_len: MAX_AGENT_NAME_LEN,
            });
        }
        for ch in trimmed.chars() {
            if !matches!(ch, 'a'..='z' | '0'..='9' | '-' | '_') {
                return Err(AgentKindError::InvalidChar { ch });
            }
        }
        if matches!(trimmed, "agy" | "codex" | "claude") {
            return Err(AgentKindError::ReservedBuiltInName {
                name: trimmed.to_owned(),
            });
        }
        Ok(Self(trimmed.to_owned()))
    }

    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Display for CustomAgentName {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum AgentKind {
    Agy,
    Codex,
    Claude,
    Custom(CustomAgentName),
}

impl AgentKind {
    pub fn parse(raw: &str) -> Result<Self, AgentKindError> {
        let trimmed = raw.trim();
        match trimmed {
            "agy" => Ok(Self::Agy),
            "codex" => Ok(Self::Codex),
            "claude" => Ok(Self::Claude),
            other => Ok(Self::Custom(CustomAgentName::parse(other)?)),
        }
    }

    #[must_use]
    pub fn as_str(&self) -> &str {
        match self {
            Self::Agy => "agy",
            Self::Codex => "codex",
            Self::Claude => "claude",
            Self::Custom(name) => name.as_str(),
        }
    }
}

impl Serialize for AgentKind {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.as_str())
    }
}

impl std::fmt::Display for AgentKind {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum ModelNameError {
    #[error("model name cannot be empty")]
    Empty,
    #[error("model name exceeds maximum length of {max_len}")]
    TooLong { max_len: usize },
    #[error("model name cannot start with '-'")]
    StartsWithDash,
    #[error("model name cannot contain control characters")]
    ControlChar,
}

/// Validated per-unit model identifier or display name passed directly to the unit's agent CLI
/// (e.g. `gemini-4-carbon-medium`, `sonnet`, `o3`).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
#[serde(transparent)]
pub struct ModelName(String);

impl ModelName {
    pub fn parse(raw: &str) -> Result<Self, ModelNameError> {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return Err(ModelNameError::Empty);
        }
        if trimmed.len() > MAX_MODEL_NAME_LEN {
            return Err(ModelNameError::TooLong {
                max_len: MAX_MODEL_NAME_LEN,
            });
        }
        if trimmed.starts_with('-') {
            return Err(ModelNameError::StartsWithDash);
        }
        if trimmed.chars().any(char::is_control) {
            return Err(ModelNameError::ControlChar);
        }
        Ok(Self(trimmed.to_owned()))
    }

    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Display for ModelName {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

/// Whether a unit's Codex conversation is in the list the user's own Codex app shows, which
/// the app also carries to the user's other devices.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum CodexAppListing {
    Listed,
    Unlisted,
}

impl CodexAppListing {
    /// The root is the unit the BOSS talks to, so only its conversation is listed unless the
    /// BOSS asks for another.
    #[must_use]
    pub fn default_in(dir: &RelDirPath) -> Self {
        if dir.is_root() {
            Self::Listed
        } else {
            Self::Unlisted
        }
    }
}

/// Whether a unit participates in normal directory hierarchy or is the independent auditor.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum UnitRole {
    #[default]
    Standard,
    /// Lives at `.mellos/auditor`: independent of directory hierarchy, receives messages only
    /// from the BOSS, reads all unit conversations/screens/messages, and can message any unit.
    Auditor,
}

impl UnitRole {
    #[must_use]
    pub fn from_dir(dir: &RelDirPath) -> Self {
        if dir.is_auditor() {
            Self::Auditor
        } else {
            Self::Standard
        }
    }
}

/// One unit of the organisation: a directory with one agent.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ManagedNode {
    id: NodeId,
    display_name: NonEmptyText,
    dir: RelDirPath,
    role: UnitRole,
    agent: AgentKind,
    model: Option<ModelName>,
    codex_app_listing: CodexAppListing,
}

impl ManagedNode {
    #[must_use]
    pub fn new(id: NodeId, display_name: NonEmptyText, dir: RelDirPath, agent: AgentKind) -> Self {
        let codex_app_listing = CodexAppListing::default_in(&dir);
        let role = UnitRole::from_dir(&dir);
        Self {
            id,
            display_name,
            dir,
            role,
            agent,
            model: None,
            codex_app_listing,
        }
    }

    #[must_use]
    pub fn with_agent(self, agent: AgentKind) -> Self {
        Self { agent, ..self }
    }

    #[must_use]
    pub fn with_model(self, model: Option<ModelName>) -> Self {
        Self { model, ..self }
    }

    #[must_use]
    pub fn with_codex_app_listing(self, codex_app_listing: CodexAppListing) -> Self {
        Self {
            codex_app_listing,
            ..self
        }
    }

    #[must_use]
    pub const fn id(&self) -> &NodeId {
        &self.id
    }

    #[must_use]
    pub const fn display_name(&self) -> &NonEmptyText {
        &self.display_name
    }

    #[must_use]
    pub const fn dir(&self) -> &RelDirPath {
        &self.dir
    }

    #[must_use]
    pub const fn role(&self) -> UnitRole {
        self.role
    }

    #[must_use]
    pub const fn is_auditor(&self) -> bool {
        matches!(self.role, UnitRole::Auditor)
    }

    #[must_use]
    pub const fn agent(&self) -> &AgentKind {
        &self.agent
    }

    #[must_use]
    pub const fn model(&self) -> Option<&ModelName> {
        self.model.as_ref()
    }

    #[must_use]
    pub const fn codex_app_listing(&self) -> CodexAppListing {
        self.codex_app_listing
    }
}
