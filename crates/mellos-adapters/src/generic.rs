use std::collections::BTreeMap;
use std::path::PathBuf;

use mellos_core::data::node::{AgentKind, CustomAgentName};
use serde::Deserialize;
use thiserror::Error;

use crate::adapter::{
    AdapterError, AgentAdapter, HeadlessReviewRequest, LaunchRequest, LaunchSpec, SecretEnvVar,
    SessionStartMode,
};
use crate::capabilities::AdapterCapabilities;

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum AgentsConfigError {
    #[error("failed to parse agents.toml: {message}")]
    InvalidToml { message: String },
    #[error("unsupported agents.toml schema_version {version} (expected 1)")]
    UnsupportedSchemaVersion { version: u32 },
    #[error("invalid custom agent name '{raw}': {reason}")]
    InvalidAgentName { raw: String, reason: String },
    #[error("custom agent '{name}' has empty program executable")]
    EmptyProgram { name: String },
    #[error("custom agent '{name}' has invalid env key '{key}'")]
    InvalidEnvKey { name: String, key: String },
}

/// Validated custom CLI agent specification parsed from `%USERPROFILE%\.mellos\agents.toml`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CustomAgentSpec {
    pub name: CustomAgentName,
    pub program: PathBuf,
    /// Arguments for a fresh interactive session that never asks for permission.
    pub start_args: Vec<String>,
    /// Arguments that continue the most recent session of the working directory.
    pub continue_args: Option<Vec<String>>,
    /// Arguments appended when the node asks for the agent's sandbox.
    pub sandbox_args: Option<Vec<String>>,
    pub headless_args: Option<Vec<String>>,
    pub extra_env: BTreeMap<String, String>,
    /// Whether this custom CLI enables terminal bracketed paste (`ESC[?2004h`). Defaults `false`.
    pub supports_bracketed_paste: bool,
}

/// Registry of parsed custom CLI agents.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CustomAgentRegistry {
    agents: BTreeMap<CustomAgentName, CustomAgentSpec>,
}

impl CustomAgentRegistry {
    #[must_use]
    pub const fn empty() -> Self {
        Self {
            agents: BTreeMap::new(),
        }
    }

    pub fn insert(&mut self, spec: CustomAgentSpec) {
        self.agents.insert(spec.name.clone(), spec);
    }

    #[must_use]
    pub fn get(&self, name: &CustomAgentName) -> Option<&CustomAgentSpec> {
        self.agents.get(name)
    }

    #[must_use]
    pub fn len(&self) -> usize {
        self.agents.len()
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.agents.is_empty()
    }

    /// Boundary parser for `%USERPROFILE%\.mellos\agents.toml`.
    pub fn parse_toml(raw: &str) -> Result<Self, AgentsConfigError> {
        let parsed: RawAgentsFile =
            toml::from_str(raw).map_err(|err| AgentsConfigError::InvalidToml {
                message: err.to_string(),
            })?;

        if parsed.schema_version != 1 {
            return Err(AgentsConfigError::UnsupportedSchemaVersion {
                version: parsed.schema_version,
            });
        }

        let mut registry = Self::empty();
        for (raw_name, raw_entry) in parsed.agents {
            let name = CustomAgentName::parse(&raw_name).map_err(|err| {
                AgentsConfigError::InvalidAgentName {
                    raw: raw_name.clone(),
                    reason: err.to_string(),
                }
            })?;

            let program_trimmed = raw_entry.program.trim();
            if program_trimmed.is_empty() {
                return Err(AgentsConfigError::EmptyProgram {
                    name: name.as_str().to_owned(),
                });
            }

            let mut extra_env = BTreeMap::new();
            for (k, v) in raw_entry.env {
                if k.trim().is_empty()
                    || k.contains('=')
                    || k.starts_with("MELLOS_")
                    || k.chars().any(char::is_whitespace)
                {
                    return Err(AgentsConfigError::InvalidEnvKey {
                        name: name.as_str().to_owned(),
                        key: k,
                    });
                }
                extra_env.insert(k, v);
            }

            registry.insert(CustomAgentSpec {
                name,
                program: PathBuf::from(program_trimmed),
                start_args: raw_entry.start_args,
                continue_args: raw_entry.continue_args,
                sandbox_args: raw_entry.sandbox_args,
                headless_args: raw_entry.headless_args,
                extra_env,
                supports_bracketed_paste: raw_entry.supports_bracketed_paste,
            });
        }

        Ok(registry)
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawAgentsFile {
    schema_version: u32,
    #[serde(default)]
    agents: BTreeMap<String, RawCustomAgentEntry>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawCustomAgentEntry {
    program: String,
    #[serde(default)]
    start_args: Vec<String>,
    continue_args: Option<Vec<String>>,
    sandbox_args: Option<Vec<String>>,
    headless_args: Option<Vec<String>>,
    #[serde(default)]
    env: BTreeMap<String, String>,
    #[serde(default)]
    supports_bracketed_paste: bool,
}

/// Configurable adapter for any custom CLI registered in `agents.toml`.
/// Participates in full governance via isomorphic `mellos tool <name>` CLI subcommands.
#[derive(Debug, Clone)]
pub struct GenericAdapter {
    spec: CustomAgentSpec,
}

impl GenericAdapter {
    #[must_use]
    pub const fn new(spec: CustomAgentSpec) -> Self {
        Self { spec }
    }
}

fn expand_template(args: &[String], working_dir: &std::path::Path, prompt: Option<&str>) -> Vec<String> {
    let dir_str = working_dir.display().to_string();
    let mut out = Vec::with_capacity(args.len());
    for raw in args {
        if raw == "{prompt}" && prompt.is_none() {
            continue;
        }
        out.push(raw.replace("{dir}", &dir_str).replace("{prompt}", prompt.unwrap_or("")));
    }
    out
}

impl AgentAdapter for GenericAdapter {
    fn kind(&self) -> AgentKind {
        AgentKind::Custom(self.spec.name.clone())
    }

    fn capabilities(&self) -> AdapterCapabilities {
        AdapterCapabilities {
            continue_last_in_dir: self.spec.continue_args.is_some(),
            headless: self.spec.headless_args.is_some(),
            sandbox: self.spec.sandbox_args.is_some(),
            mcp_via_launch_flag: false,
            supports_bracketed_paste: self.spec.supports_bracketed_paste,
        }
    }

    fn build_interactive_launch(
        &self,
        request: &LaunchRequest,
        session_token: SecretEnvVar,
    ) -> Result<LaunchSpec, AdapterError> {
        let template = match request.start_mode {
            SessionStartMode::Fresh => &self.spec.start_args,
            SessionStartMode::ContinueLastInDir => self
                .spec
                .continue_args
                .as_ref()
                .ok_or_else(|| AdapterError::ContinueUnsupported { agent: self.kind() })?,
        };
        let mut args = expand_template(template, &request.working_dir, None);
        if request.sandbox {
            let sandbox = self
                .spec
                .sandbox_args
                .as_ref()
                .ok_or_else(|| AdapterError::SandboxUnsupported { agent: self.kind() })?;
            args.extend(expand_template(sandbox, &request.working_dir, None));
        }

        let spec = LaunchSpec {
            agent: self.kind(),
            program: self.spec.program.clone(),
            args,
            working_dir: request.working_dir.clone(),
            env: self.spec.extra_env.clone(),
            secret_env: Vec::new(),
            ephemeral_files: Vec::new(),
        };
        Ok(spec.with_mellos_env(&request.node_id, &request.launch_id, &request.daemon_url, session_token))
    }

    fn build_headless_review(
        &self,
        request: &HeadlessReviewRequest,
    ) -> Result<LaunchSpec, AdapterError> {
        let Some(tpl) = &self.spec.headless_args else {
            return Err(AdapterError::HeadlessUnsupported { agent: self.kind() });
        };

        let args = expand_template(tpl, &request.working_dir, Some(request.prompt.as_str()));

        Ok(LaunchSpec {
            agent: self.kind(),
            program: self.spec.program.clone(),
            args,
            working_dir: request.working_dir.clone(),
            env: self.spec.extra_env.clone(),
            secret_env: Vec::new(),
            ephemeral_files: Vec::new(),
        })
    }
}
