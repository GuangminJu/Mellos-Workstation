use std::collections::BTreeMap;
use std::fmt;
use std::path::PathBuf;

use mellos_core::data::node::{AgentKind, NodeId};
use mellos_core::data::paths::RelFilePath;
use mellos_core::data::text::NonEmptyText;
use serde::Serialize;
use thiserror::Error;

use crate::agy::AgyAdapter;
use crate::capabilities::{AdapterCapabilities, HookDecisionFormat};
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

/// Strategy for starting or resuming an agent session.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SessionStartMode {
    Fresh,
    ResumeById(NonEmptyText),
    ResumeLast,
}

/// Request passed to an `AgentAdapter` to construct an interactive ConPTY launch specification.
#[derive(Debug)]
pub struct LaunchRequest {
    pub node_id: NodeId,
    pub mellos_session_id: NonEmptyText,
    pub working_dir: PathBuf,
    pub runtime_dir: PathBuf,
    pub mellos_bin: PathBuf,
    pub daemon_url: LoopbackDaemonUrl,
    pub start_mode: SessionStartMode,
    pub initial_prompt: Option<String>,
    pub system_prompt_appendix: Option<String>,
    pub additional_dirs: Vec<PathBuf>,
    pub image_attachments: Vec<PathBuf>,
    pub model_override: Option<NonEmptyText>,
    pub use_native_sandbox: bool,
    pub bypass_hook_trust: bool,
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
    pub ephemeral_files: Vec<EphemeralFile>,
    pub image_attachments_via_envelope: Vec<PathBuf>,
}

impl LaunchSpec {
    /// Attaches the mandatory Mellos control-plane environment variables (`MELLOS_MODULE_ID`,
    /// `MELLOS_SESSION_ID`, `MELLOS_DAEMON_URL`, and redacted `MELLOS_TOKEN`).
    #[must_use]
    pub fn with_mellos_env(
        mut self,
        node_id: &NodeId,
        session_id: &NonEmptyText,
        daemon_url: &LoopbackDaemonUrl,
        session_token: SecretEnvVar,
    ) -> Self {
        self.env
            .insert("MELLOS_MODULE_ID".to_owned(), node_id.as_str().to_owned());
        self.env.insert(
            "MELLOS_SESSION_ID".to_owned(),
            session_id.as_str().to_owned(),
        );
        self.env.insert(
            "MELLOS_DAEMON_URL".to_owned(),
            daemon_url.as_str().to_owned(),
        );
        self.secret_env.push(session_token);
        self
    }
}

/// Outcome returned by `mellosd`'s hook evaluation endpoint, translated per adapter's `HookDecisionFormat`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HookVerdict {
    Allow {
        prompt_prefix: Option<String>,
    },
    Deny {
        reason: NonEmptyText,
        suggested_tool: Option<NonEmptyText>,
        suggested_to_node: Option<NodeId>,
    },
}

/// Exact exit code and stdout/stderr payload `mellos.exe hook` must emit for a given adapter CLI.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RenderedHookOutput {
    pub exit_code: i32,
    pub stdout: String,
    pub stderr: String,
}

/// Formats an allow/deny hook verdict according to the target CLI's verified hook protocol.
#[must_use]
pub fn render_hook_output(
    format: HookDecisionFormat,
    verdict: &HookVerdict,
) -> RenderedHookOutput {
    match verdict {
        HookVerdict::Allow { prompt_prefix } => {
            if let Some(prefix) = prompt_prefix {
                let payload = serde_json::json!({
                    "decision": "allow",
                    "prompt_prefix": prefix,
                });
                RenderedHookOutput {
                    exit_code: 0,
                    stdout: payload.to_string(),
                    stderr: String::new(),
                }
            } else {
                RenderedHookOutput {
                    exit_code: 0,
                    stdout: String::new(),
                    stderr: String::new(),
                }
            }
        }
        HookVerdict::Deny {
            reason,
            suggested_tool,
            suggested_to_node,
        } => {
            let mut body = serde_json::Map::new();
            body.insert(
                "decision".to_owned(),
                serde_json::Value::String("deny".to_owned()),
            );
            body.insert(
                "reason".to_owned(),
                serde_json::Value::String(reason.as_str().to_owned()),
            );
            if let Some(tool) = suggested_tool {
                let mut action = serde_json::Map::new();
                action.insert(
                    "tool".to_owned(),
                    serde_json::Value::String(tool.as_str().to_owned()),
                );
                if let Some(target) = suggested_to_node {
                    action.insert(
                        "to_node".to_owned(),
                        serde_json::Value::String(target.as_str().to_owned()),
                    );
                }
                body.insert(
                    "suggested_action".to_owned(),
                    serde_json::Value::Object(action),
                );
            }
            let rendered = serde_json::Value::Object(body).to_string();

            match format {
                // Verified: agy 1.6.0 PreToolUse is fail-open; non-zero exit does NOT block.
                HookDecisionFormat::AgyExit0Json => RenderedHookOutput {
                    exit_code: 0,
                    stdout: rendered,
                    stderr: String::new(),
                },
                HookDecisionFormat::Exit2OrJson => RenderedHookOutput {
                    exit_code: 2,
                    stdout: rendered,
                    stderr: reason.as_str().to_owned(),
                },
                HookDecisionFormat::Unsupported => RenderedHookOutput {
                    exit_code: 0,
                    stdout: String::new(),
                    stderr: String::new(),
                },
            }
        }
    }
}

/// Zero-pollution bare-run pass-through: if `MELLOS_TOKEN` is absent in the environment,
/// `mellos hook` MUST immediately allow without contacting `mellosd`.
#[must_use]
pub fn evaluate_bare_run_passthrough(mellos_token_env: Option<&str>) -> Option<RenderedHookOutput> {
    match mellos_token_env {
        None => Some(RenderedHookOutput {
            exit_code: 0,
            stdout: String::new(),
            stderr: String::new(),
        }),
        Some(raw) if raw.trim().is_empty() => Some(RenderedHookOutput {
            exit_code: 0,
            stdout: String::new(),
            stderr: String::new(),
        }),
        Some(_) => None,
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
