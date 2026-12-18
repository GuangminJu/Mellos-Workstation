use std::collections::BTreeMap;
use std::path::PathBuf;

use mellos_core::data::node::{AgentKind, CustomAgentName};
use mellos_core::data::text::NonEmptyText;
use serde::Deserialize;
use thiserror::Error;

use crate::adapter::{
    AdapterError, AgentAdapter, HeadlessReviewRequest, LaunchRequest, LaunchSpec, SecretEnvVar,
    SessionStartMode,
};
use crate::capabilities::{AdapterCapabilities, HookDecisionFormat};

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
    #[error("custom agent '{name}' has invalid hook_format '{raw}' (expected 'unsupported', 'exit2_or_json', or 'agy_exit0_json')")]
    InvalidHookFormat { name: String, raw: String },
    #[error("custom agent '{name}' has invalid env key '{key}'")]
    InvalidEnvKey { name: String, key: String },
}

/// Validated custom CLI agent specification parsed from `%USERPROFILE%\.mellos\agents.toml`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CustomAgentSpec {
    pub name: CustomAgentName,
    pub program: PathBuf,
    pub start_args: Vec<String>,
    pub resume_args: Option<Vec<String>>,
    pub resume_last_args: Option<Vec<String>>,
    pub image_arg_flag: Option<NonEmptyText>,
    pub headless_args: Option<Vec<String>>,
    pub supports_hooks: bool,
    pub supports_mcp: bool,
    pub hook_format: HookDecisionFormat,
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

            let hook_format = match raw_entry.hook_format.as_deref() {
                None | Some("unsupported") => HookDecisionFormat::Unsupported,
                Some("exit2_or_json") => HookDecisionFormat::Exit2OrJson,
                Some("agy_exit0_json") => HookDecisionFormat::AgyExit0Json,
                Some(other) => {
                    return Err(AgentsConfigError::InvalidHookFormat {
                        name: name.as_str().to_owned(),
                        raw: other.to_owned(),
                    });
                }
            };

            let image_arg_flag = match raw_entry.image_arg_flag {
                Some(flag) => Some(NonEmptyText::parse(&flag).map_err(|err| {
                    AgentsConfigError::InvalidToml {
                        message: format!("agents.{name}.image_arg_flag: {err}"),
                    }
                })?),
                None => None,
            };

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
                resume_args: raw_entry.resume_args,
                resume_last_args: raw_entry.resume_last_args,
                image_arg_flag,
                headless_args: raw_entry.headless_args,
                supports_hooks: raw_entry.supports_hooks,
                supports_mcp: raw_entry.supports_mcp,
                hook_format,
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
    resume_args: Option<Vec<String>>,
    resume_last_args: Option<Vec<String>>,
    image_arg_flag: Option<String>,
    headless_args: Option<Vec<String>>,
    #[serde(default)]
    supports_hooks: bool,
    #[serde(default)]
    supports_mcp: bool,
    hook_format: Option<String>,
    #[serde(default)]
    env: BTreeMap<String, String>,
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

fn expand_template(
    args: &[String],
    working_dir: &std::path::Path,
    session_id: Option<&str>,
    prompt: Option<&str>,
    mellos_bin: Option<&std::path::Path>,
) -> Vec<String> {
    let dir_str = working_dir.display().to_string();
    let bin_str = mellos_bin
        .map(|p| p.display().to_string())
        .unwrap_or_default();
    let mut out = Vec::with_capacity(args.len());
    for raw in args {
        if raw == "{prompt}" && prompt.is_none() {
            continue;
        }
        let replaced = raw
            .replace("{dir}", &dir_str)
            .replace("{session_id}", session_id.unwrap_or(""))
            .replace("{prompt}", prompt.unwrap_or(""))
            .replace("{mellos_bin}", &bin_str);
        out.push(replaced);
    }
    out
}

impl AgentAdapter for GenericAdapter {
    fn kind(&self) -> AgentKind {
        AgentKind::Custom(self.spec.name.clone())
    }

    fn capabilities(&self) -> AdapterCapabilities {
        AdapterCapabilities {
            hooks: self.spec.supports_hooks,
            mcp: self.spec.supports_mcp,
            ephemeral_config: false,
            resume: self.spec.resume_args.is_some() || self.spec.resume_last_args.is_some(),
            headless: self.spec.headless_args.is_some(),
            image_flag: self.spec.image_arg_flag.is_some(),
            native_sandbox: false,
            hook_format: if self.spec.supports_hooks {
                self.spec.hook_format
            } else {
                HookDecisionFormat::Unsupported
            },
        }
    }

    fn build_interactive_launch(
        &self,
        request: &LaunchRequest,
        session_token: SecretEnvVar,
    ) -> Result<LaunchSpec, AdapterError> {
        let prompt = request
            .initial_prompt
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty());

        let mut args = match &request.start_mode {
            SessionStartMode::ResumeById(id) => {
                if let Some(tpl) = &self.spec.resume_args {
                    expand_template(
                        tpl,
                        &request.working_dir,
                        Some(id.as_str()),
                        prompt,
                        Some(&request.mellos_bin),
                    )
                } else {
                    expand_template(
                        &self.spec.start_args,
                        &request.working_dir,
                        None,
                        prompt,
                        Some(&request.mellos_bin),
                    )
                }
            }
            SessionStartMode::ResumeLast => {
                if let Some(tpl) = &self.spec.resume_last_args {
                    expand_template(
                        tpl,
                        &request.working_dir,
                        None,
                        prompt,
                        Some(&request.mellos_bin),
                    )
                } else {
                    expand_template(
                        &self.spec.start_args,
                        &request.working_dir,
                        None,
                        prompt,
                        Some(&request.mellos_bin),
                    )
                }
            }
            SessionStartMode::Fresh => expand_template(
                &self.spec.start_args,
                &request.working_dir,
                None,
                prompt,
                Some(&request.mellos_bin),
            ),
        };

        let image_attachments_via_envelope = if let Some(flag) = &self.spec.image_arg_flag {
            for image in &request.image_attachments {
                args.push(flag.as_str().to_owned());
                args.push(image.display().to_string());
            }
            Vec::new()
        } else {
            request.image_attachments.clone()
        };

        let mut env = self.spec.extra_env.clone();
        env.insert(
            "MELLOS_CLI_BIN".to_owned(),
            request.mellos_bin.display().to_string(),
        );

        let spec = LaunchSpec {
            agent: self.kind(),
            program: self.spec.program.clone(),
            args,
            working_dir: request.working_dir.clone(),
            env,
            secret_env: Vec::new(),
            ephemeral_files: Vec::new(),
            image_attachments_via_envelope,
        };

        Ok(spec.with_mellos_env(
            &request.node_id,
            &request.mellos_session_id,
            &request.daemon_url,
            session_token,
        ))
    }

    fn build_headless_review(
        &self,
        request: &HeadlessReviewRequest,
    ) -> Result<LaunchSpec, AdapterError> {
        let Some(tpl) = &self.spec.headless_args else {
            return Err(AdapterError::HeadlessUnsupported { agent: self.kind() });
        };

        let args = expand_template(
            tpl,
            &request.working_dir,
            None,
            Some(request.prompt.as_str()),
            None,
        );

        Ok(LaunchSpec {
            agent: self.kind(),
            program: self.spec.program.clone(),
            args,
            working_dir: request.working_dir.clone(),
            env: self.spec.extra_env.clone(),
            secret_env: Vec::new(),
            ephemeral_files: Vec::new(),
            image_attachments_via_envelope: Vec::new(),
        })
    }
}
