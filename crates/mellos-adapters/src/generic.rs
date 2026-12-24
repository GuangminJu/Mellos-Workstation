use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use mellos_core::data::node::{AgentKind, CustomAgentName};
use serde::Deserialize;
use thiserror::Error;

use crate::adapter::{
    AdapterError, AgentAdapter, CallPath, InputReadiness, LaunchPlan, LaunchRequest, LaunchSpec,
    MidTurnDelivery, SecretEnvVar, SessionStartMode, TerminalLaunch,
};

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
    pub extra_env: BTreeMap<String, String>,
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
                extra_env,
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
    #[serde(default)]
    env: BTreeMap<String, String>,
}

/// Adapter for any custom CLI registered in `agents.toml`.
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

fn expand_template(args: &[String], working_dir: &std::path::Path) -> Vec<String> {
    let dir_str = working_dir.display().to_string();
    args.iter()
        .map(|raw| raw.replace("{dir}", &dir_str))
        .collect()
}

impl AgentAdapter for GenericAdapter {
    fn kind(&self) -> AgentKind {
        AgentKind::Custom(self.spec.name.clone())
    }

    fn has_conversation_to_continue(
        &self,
        _working_dir: &Path,
        launched_here_before: bool,
    ) -> bool {
        launched_here_before && self.spec.continue_args.is_some()
    }

    fn plan_launch(
        &self,
        request: &LaunchRequest,
        session_token: SecretEnvVar,
    ) -> Result<LaunchPlan, AdapterError> {
        let template = match request.start_mode {
            SessionStartMode::Fresh => &self.spec.start_args,
            SessionStartMode::ContinueLastInDir => self
                .spec
                .continue_args
                .as_ref()
                .ok_or_else(|| AdapterError::ContinueUnsupported { agent: self.kind() })?,
        };
        let args = expand_template(template, &request.working_dir);

        let spec = LaunchSpec {
            agent: self.kind(),
            program: self.spec.program.clone(),
            args,
            working_dir: request.working_dir.clone(),
            env: self.spec.extra_env.clone(),
            secret_env: Vec::new(),
        };
        Ok(LaunchPlan::Terminal(TerminalLaunch {
            spec: spec.with_mellos_env(
                &request.node_id,
                &request.launch_id,
                &request.daemon_url,
                session_token,
            ),
            starts_at_prompt: request.start_mode == SessionStartMode::ContinueLastInDir,
            call_path: CallPath::Typed {
                readiness: InputReadiness::Immediate,
                mid_turn: MidTurnDelivery::Typed,
            },
            starts_alone: false,
        }))
    }
}
