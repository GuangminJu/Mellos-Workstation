use serde::Serialize;
use thiserror::Error;

use crate::data::paths::{RelDirPath, RelGlob};
use crate::data::text::NonEmptyText;
use crate::data::timestamp::TimestampMs;

pub const MAX_NODE_ID_LEN: usize = 128;
pub const MAX_AGENT_NAME_LEN: usize = 48;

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

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum GitMode {
    Inherit,
    SingleWorktree,
    PerNodeWorktree,
}

impl GitMode {
    #[must_use]
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim() {
            "inherit" => Some(Self::Inherit),
            "single_worktree" => Some(Self::SingleWorktree),
            "per_node_worktree" => Some(Self::PerNodeWorktree),
            _ => None,
        }
    }

    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Inherit => "inherit",
            Self::SingleWorktree => "single_worktree",
            Self::PerNodeWorktree => "per_node_worktree",
        }
    }
}

/// How a node's writes are kept inside its directory. The Scope Gate audits every level;
/// the levels differ in what stops a write before the gate sees it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum BoundaryLevel {
    /// The node works in its own worktree; other nodes' files are not there to write.
    Strict,
    /// Shared worktree, but the agent's OS sandbox confines writes to its working directory.
    Guarded,
    /// Shared worktree, unconfined agent: only the Scope Gate catches a stray write.
    Audited,
}

impl BoundaryLevel {
    #[must_use]
    pub const fn of(effective_git_mode: GitMode, agent_sandbox: bool) -> Self {
        match (effective_git_mode, agent_sandbox) {
            (GitMode::PerNodeWorktree, _) => Self::Strict,
            (GitMode::SingleWorktree | GitMode::Inherit, true) => Self::Guarded,
            (GitMode::SingleWorktree | GitMode::Inherit, false) => Self::Audited,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ContractApprover {
    Parent,
    Boss,
}

impl ContractApprover {
    #[must_use]
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim() {
            "parent" | "parent_manager" => Some(Self::Parent),
            "boss" => Some(Self::Boss),
            _ => None,
        }
    }

    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Parent => "parent",
            Self::Boss => "boss",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "mode", rename_all = "snake_case")]
pub enum DirectoryMode {
    /// An ordinary directory unit. Whether it leads child units is read from the tree, never
    /// stored: a unit with child units is what people call a manager, one without a leaf.
    Unit {
        allowed_deps: Vec<NodeId>,
        public_api_globs: Vec<RelGlob>,
    },
    Contract {
        allowed_readers: Vec<NodeId>,
        approver: ContractApprover,
        public_api_globs: Vec<RelGlob>,
    },
    Frozen,
    Sandbox {
        expires_at: Option<TimestampMs>,
    },
}

impl DirectoryMode {
    #[must_use]
    pub const fn kind_name(&self) -> &'static str {
        match self {
            Self::Unit { .. } => "unit",
            Self::Contract { .. } => "contract",
            Self::Frozen => "frozen",
            Self::Sandbox { .. } => "sandbox",
        }
    }

    /// A unit that depends on nothing and publishes no restricted API.
    #[must_use]
    pub const fn plain_unit() -> Self {
        Self::Unit {
            allowed_deps: Vec::new(),
            public_api_globs: Vec::new(),
        }
    }

    #[must_use]
    pub const fn is_unit(&self) -> bool {
        matches!(self, Self::Unit { .. })
    }

    #[must_use]
    pub const fn is_sandbox(&self) -> bool {
        matches!(self, Self::Sandbox { .. })
    }

    #[must_use]
    pub const fn is_frozen(&self) -> bool {
        matches!(self, Self::Frozen)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum NodeError {
    #[error("frozen node '{node_id}' cannot bind an AI agent")]
    AgentForbiddenOnFrozen { node_id: NodeId },
    #[error("mode '{mode}' on node '{node_id}' requires an AI agent")]
    AgentRequiredForMode { node_id: NodeId, mode: &'static str },
    #[error("node '{node_id}' cannot define fallback agents without a primary agent")]
    FallbackAgentsRequirePrimaryAgent { node_id: NodeId },
    #[error("node '{node_id}' fallback agent cannot equal primary agent '{agent}'")]
    FallbackEqualsPrimaryAgent { node_id: NodeId, agent: AgentKind },
    #[error("node '{node_id}' declares duplicate fallback agent '{agent}'")]
    DuplicateFallbackAgent { node_id: NodeId, agent: AgentKind },
}

/// A single managed directory node, valid by construction.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ManagedNode {
    id: NodeId,
    display_name: NonEmptyText,
    dir: RelDirPath,
    mode: DirectoryMode,
    agent: Option<AgentKind>,
    fallback_agents: Vec<AgentKind>,
    git_mode: GitMode,
    watch_voice: bool,
    agent_sandbox: bool,
}

#[derive(Debug, Clone)]
pub struct ManagedNodeParams {
    pub id: NodeId,
    pub display_name: NonEmptyText,
    pub dir: RelDirPath,
    pub mode: DirectoryMode,
    pub agent: Option<AgentKind>,
    pub fallback_agents: Vec<AgentKind>,
    pub git_mode: GitMode,
    pub watch_voice: bool,
    /// Run the node's agent inside the agent's own OS sandbox.
    pub agent_sandbox: bool,
}

impl ManagedNode {
    pub fn new(params: ManagedNodeParams) -> Result<Self, NodeError> {
        match (&params.mode, &params.agent) {
            (DirectoryMode::Frozen, Some(_)) => {
                return Err(NodeError::AgentForbiddenOnFrozen { node_id: params.id });
            }
            (DirectoryMode::Unit { .. }, None) => {
                return Err(NodeError::AgentRequiredForMode {
                    node_id: params.id,
                    mode: params.mode.kind_name(),
                });
            }
            (
                DirectoryMode::Frozen
                | DirectoryMode::Contract { .. }
                | DirectoryMode::Sandbox { .. },
                None,
            ) => {
                if !params.fallback_agents.is_empty() {
                    return Err(NodeError::FallbackAgentsRequirePrimaryAgent {
                        node_id: params.id,
                    });
                }
            }
            (
                DirectoryMode::Unit { .. }
                | DirectoryMode::Contract { .. }
                | DirectoryMode::Sandbox { .. },
                Some(primary),
            ) => {
                let mut seen = Vec::with_capacity(params.fallback_agents.len());
                for fallback in &params.fallback_agents {
                    if fallback == primary {
                        return Err(NodeError::FallbackEqualsPrimaryAgent {
                            node_id: params.id,
                            agent: primary.clone(),
                        });
                    }
                    if seen.contains(fallback) {
                        return Err(NodeError::DuplicateFallbackAgent {
                            node_id: params.id,
                            agent: fallback.clone(),
                        });
                    }
                    seen.push(fallback.clone());
                }
            }
        }

        Ok(Self {
            id: params.id,
            display_name: params.display_name,
            dir: params.dir,
            mode: params.mode,
            agent: params.agent,
            fallback_agents: params.fallback_agents,
            git_mode: params.git_mode,
            watch_voice: params.watch_voice,
            agent_sandbox: params.agent_sandbox,
        })
    }

    #[must_use]
    pub fn id(&self) -> &NodeId {
        &self.id
    }

    #[must_use]
    pub fn display_name(&self) -> &NonEmptyText {
        &self.display_name
    }

    #[must_use]
    pub fn dir(&self) -> &RelDirPath {
        &self.dir
    }

    #[must_use]
    pub fn mode(&self) -> &DirectoryMode {
        &self.mode
    }

    #[must_use]
    pub fn agent(&self) -> Option<&AgentKind> {
        self.agent.as_ref()
    }

    #[must_use]
    pub fn fallback_agents(&self) -> &[AgentKind] {
        &self.fallback_agents
    }

    #[must_use]
    pub const fn git_mode(&self) -> GitMode {
        self.git_mode
    }

    #[must_use]
    pub const fn watch_voice(&self) -> bool {
        self.watch_voice
    }

    #[must_use]
    pub const fn agent_sandbox(&self) -> bool {
        self.agent_sandbox
    }
}
