use std::collections::BTreeMap;
use std::fmt;
use std::path::PathBuf;

use mellos_core::data::node::{AgentKind, NodeId};
use mellos_core::data::paths::RelFilePath;
use mellos_core::data::text::NonEmptyText;
use serde::Serialize;
use thiserror::Error;

use crate::agy::AgyAdapter;
use crate::capabilities::AdapterCapabilities;
use crate::claude::ClaudeAdapter;
use crate::codex::CodexAdapter;
use crate::generic::{CustomAgentRegistry, GenericAdapter};

/// Structured failure returned by adapter planning, launch preparation, or boundary parsing.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum AdapterError {
    #[error("adapter '{agent}' does not support headless read-only review execution")]
    HeadlessUnsupported { agent: AgentKind },
    #[error("custom agent '{agent}' is not registered in agents.toml")]
    UnknownCustomAgent { agent: AgentKind },
    #[error("invalid daemon url '{url}': must start with http://127.0.0.1:")]
    InvalidDaemonUrl { url: String },
    #[error("invalid runtime path: {reason}")]
    InvalidRuntimePath { reason: String },
    #[error("session token cannot be empty or contain whitespace/control characters")]
    InvalidSessionToken,
    #[error("io failure while preparing runtime files at '{path}': {detail}")]
    Io { path: String, detail: String },
    #[error("agent '{agent}' has no sandbox mode; turn the node's sandbox off or pick another agent")]
    SandboxUnsupported { agent: AgentKind },
    #[error("agent '{agent}' cannot continue its last session; start it fresh")]
    ContinueUnsupported { agent: AgentKind },
}

/// Validated loopback-only daemon base URL (enforcing security baseline `127.0.0.1`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(transparent)]
pub struct LoopbackDaemonUrl(String);

impl LoopbackDaemonUrl {
    pub fn parse(raw: &str) -> Result<Self, AdapterError> {
        let trimmed = raw.trim().trim_end_matches('/');
        if let Some(rest) = trimmed.strip_prefix("http://127.0.0.1:") {
            let port_part = rest.split('/').next().unwrap_or("");
            if !port_part.is_empty() && port_part.parse::<u16>().is_ok_and(|p| p > 0) {
                return Ok(Self(trimmed.to_owned()));
            }
        }
        Err(AdapterError::InvalidDaemonUrl {
            url: raw.to_owned(),
        })
    }

    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// Sensitive environment variable pair whose value is redacted in `Debug` output,
/// scrubbed to zero bytes on `Drop`, and never implements `Display` or `Serialize`.
///
/// ```compile_fail
/// use mellos_adapters::adapter::SecretEnvVar;
/// let secret = SecretEnvVar::new("MELLOS_TOKEN", "tok_0123456789abcdef").unwrap();
/// let _ = format!("{secret}");
/// ```
///
/// ```compile_fail
/// use mellos_adapters::adapter::SecretEnvVar;
/// let secret = SecretEnvVar::new("MELLOS_TOKEN", "tok_0123456789abcdef").unwrap();
/// let _ = serde_json::to_string(&secret);
/// ```
pub struct SecretEnvVar {
    key: &'static str,
    bytes: Vec<u8>,
}

impl SecretEnvVar {
    pub fn new(key: &'static str, raw: &str) -> Result<Self, AdapterError> {
        if raw.is_empty() || raw.chars().any(|c| c.is_whitespace() || c.is_control()) {
            return Err(AdapterError::InvalidSessionToken);
        }
        Ok(Self {
            key,
            bytes: raw.as_bytes().to_vec(),
        })
    }

    #[must_use]
    pub const fn key(&self) -> &'static str {
        self.key
    }

    /// Boundary-only accessor used solely when applying env vars to `std::process::Command` / ConPTY.
    #[must_use]
    pub fn expose_for_process_spawn(&self) -> &str {
        std::str::from_utf8(&self.bytes).expect("SecretEnvVar is always constructed from valid UTF-8")
    }
}

impl fmt::Debug for SecretEnvVar {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "SecretEnvVar({}=[REDACTED])", self.key)
    }
}

impl Drop for SecretEnvVar {
    fn drop(&mut self) {
        self.bytes.fill(0);
        std::hint::black_box(&mut self.bytes);
        self.bytes.clear();
    }
}

/// Ephemeral file to be written under `%LOCALAPPDATA%\mellos\runtime\<session_id>\` before spawning.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EphemeralFile {
    pub rel_path: RelFilePath,
    pub content: String,
}

/// How an interactive agent session starts. Every node runs in its own directory, and each
/// supported CLI resumes "the most recent conversation in this directory", so Mellos never
/// needs the agent's own session id.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SessionStartMode {
    Fresh,
    ContinueLastInDir,
}

/// Zero-pollution MCP stdio bridge configuration passed on interactive launches.
///
/// Adapters with `capabilities().mcp_via_launch_flag == true` wire `mellos mcp` cleanly per
/// launch (ephemeral `--mcp-config` JSON for Claude, `-c mcp_servers.mellos.*` for Codex)
/// without touching global user configs, hooks, or `CODEX_HOME` login state.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct McpBridgeConfig {
    pub mellos_bin: PathBuf,
    pub runtime_dir: PathBuf,
}

/// Request passed to an `AgentAdapter` to construct an interactive ConPTY launch.
/// Mellos talks to the agent through its terminal (plus optional zero-pollution MCP bridge);
/// the launch adds no hooks and never mutates the user's global agent config.
#[derive(Debug)]
pub struct LaunchRequest {
    pub node_id: NodeId,
    pub launch_id: NonEmptyText,
    pub working_dir: PathBuf,
    pub daemon_url: LoopbackDaemonUrl,
    pub start_mode: SessionStartMode,
    pub additional_dirs: Vec<PathBuf>,
    pub model_override: Option<NonEmptyText>,
    /// Run inside the agent's own OS sandbox. Off by default: agents run without permission
    /// prompts, so Mellos can type into an idle terminal without answering a prompt.
    pub sandbox: bool,
    /// Optional per-launch `mellos mcp` stdio bridge configuration.
    pub mcp_bridge: Option<McpBridgeConfig>,
}

/// Request passed to an `AgentAdapter` for headless, strictly read-only review execution (e.g. Track-B Anti-Demo).
#[derive(Debug, Clone)]
pub struct HeadlessReviewRequest {
    pub working_dir: PathBuf,
    pub runtime_dir: PathBuf,
    pub prompt: NonEmptyText,
    pub json_schema: NonEmptyText,
    pub model_override: Option<NonEmptyText>,
}

/// Fully resolved command, arguments, environment, and ephemeral runtime files ready for ConPTY or process spawn.
#[derive(Debug)]
pub struct LaunchSpec {
    pub agent: AgentKind,
    pub program: PathBuf,
    pub args: Vec<String>,
    pub working_dir: PathBuf,
    pub env: BTreeMap<String, String>,
    pub secret_env: Vec<SecretEnvVar>,
    /// Files written under the runtime directory before spawning (ephemeral MCP config or
    /// headless review schemas; never inside the managed Git repository).
    pub ephemeral_files: Vec<EphemeralFile>,
}

impl LaunchSpec {
    /// Attaches the environment `mellos tool` reads when the agent reports back:
    /// `MELLOS_MODULE_ID`, `MELLOS_LAUNCH_ID`, `MELLOS_DAEMON_URL` and the redacted `MELLOS_TOKEN`.
    #[must_use]
    pub fn with_mellos_env(
        mut self,
        node_id: &NodeId,
        launch_id: &NonEmptyText,
        daemon_url: &LoopbackDaemonUrl,
        session_token: SecretEnvVar,
    ) -> Self {
        self.env
            .insert("MELLOS_MODULE_ID".to_owned(), node_id.as_str().to_owned());
        self.env.insert(
            "MELLOS_LAUNCH_ID".to_owned(),
            launch_id.as_str().to_owned(),
        );
        self.env.insert(
            "MELLOS_DAEMON_URL".to_owned(),
            daemon_url.as_str().to_owned(),
        );
        self.secret_env.push(session_token);
        self
    }
}

/// Capability-driven contract implemented by every Agent CLI adapter.
pub trait AgentAdapter: fmt::Debug + Send + Sync {
    fn kind(&self) -> AgentKind;
    fn capabilities(&self) -> AdapterCapabilities;
    fn build_interactive_launch(
        &self,
        request: &LaunchRequest,
        session_token: SecretEnvVar,
    ) -> Result<LaunchSpec, AdapterError>;
    fn build_headless_review(
        &self,
        request: &HeadlessReviewRequest,
    ) -> Result<LaunchSpec, AdapterError>;
}

/// Resolves an `AgentKind` to its concrete adapter using explicit injected binary overrides and custom registry.
pub fn resolve_adapter(
    kind: &AgentKind,
    custom_registry: &CustomAgentRegistry,
) -> Result<Box<dyn AgentAdapter>, AdapterError> {
    match kind {
        AgentKind::Agy => Ok(Box::new(AgyAdapter::default())),
        AgentKind::Codex => Ok(Box::new(CodexAdapter::default())),
        AgentKind::Claude => Ok(Box::new(ClaudeAdapter::default())),
        AgentKind::Custom(name) => {
            let spec = custom_registry
                .get(name)
                .ok_or_else(|| AdapterError::UnknownCustomAgent {
                    agent: kind.clone(),
                })?;
            Ok(Box::new(GenericAdapter::new(spec.clone())))
        }
    }
}
