use std::num::{NonZeroU8, NonZeroU16};

use serde::Deserialize;
use thiserror::Error;

use crate::data::node::{AgentKind, AgentKindError, GitMode};
use crate::data::paths::{PathError, RelFilePath};
use crate::data::project::{
    AsrHttpConfig, AsrProvider, BuildConfig, ConcurrencyPolicy, GitConfig, GovernanceConfig,
    LanguageKind, MetricsConfig, ProjectConfig, SchemaVersion, TtsHttpConfig, TtsProvider,
    VoiceAnnouncePolicy, VoiceConfig, WakePolicy,
};
use crate::data::text::NonEmptyText;
use crate::data::thought::ParticipationMode;

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum ProjectParseError {
    #[error("invalid TOML syntax in project.toml: {detail}")]
    TomlSyntax { detail: String },
    #[error("unsupported project.toml schema_version: {version}")]
    UnsupportedSchemaVersion { version: u32 },
    #[error("project name cannot be empty")]
    EmptyProjectName,
    #[error("invalid git.default_mode '{value}' (expected 'single_worktree' or 'per_node_worktree')")]
    InvalidDefaultGitMode { value: String },
    #[error("git.auto_push = true is forbidden by architecture policy")]
    AutoPushForbidden,
    #[error("governance.max_order_rounds must be >= 1")]
    InvalidMaxOrderRounds,
    #[error("governance.max_recommended_depth must be >= 1")]
    InvalidMaxRecommendedDepth,
    #[error("invalid governance.default_participation '{value}'")]
    InvalidParticipationMode { value: String },
    #[error("concurrency.max_active_agents must be >= 1")]
    InvalidMaxActiveAgents,
    #[error("invalid concurrency.wake_policy '{value}'")]
    InvalidWakePolicy { value: String },
    #[error("build.build_cmd cannot be empty when specified")]
    EmptyBuildCmd,
    #[error("build.test_cmd cannot be empty when specified")]
    EmptyTestCmd,
    #[error("invalid voice.announce_policy '{value}'")]
    InvalidVoiceAnnouncePolicy { value: String },
    #[error("invalid voice.tts_provider '{value}' (expected 'winrt' or 'http')")]
    InvalidTtsProvider { value: String },
    #[error("voice.tts_provider = 'http' requires [voice.tts_http] with a non-empty endpoint_url")]
    MissingOrInvalidTtsHttpConfig,
    #[error("invalid voice.asr_provider '{value}' (expected 'none' or 'http')")]
    InvalidAsrProvider { value: String },
    #[error("voice.asr_provider = 'http' requires [voice.asr_http] with a non-empty endpoint_url")]
    MissingOrInvalidAsrHttpConfig,
    #[error("voice.ptt_hotkey cannot be empty")]
    EmptyPttHotkey,
    #[error("unknown language '{value}' in metrics.languages")]
    UnknownLanguage { value: String },
    #[error("invalid metrics.cpp_compile_commands path: {source}")]
    InvalidCompileCommandsPath { source: PathError },
    #[error("invalid metrics.anti_demo_reviewer_agent: {source}")]
    InvalidReviewerAgent { source: AgentKindError },
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawProjectFile {
    schema_version: u32,
    name: String,
    #[serde(default)]
    git: RawGitSection,
    #[serde(default)]
    governance: RawGovernanceSection,
    #[serde(default)]
    concurrency: RawConcurrencySection,
    #[serde(default)]
    build: RawBuildSection,
    #[serde(default)]
    voice: RawVoiceSection,
    #[serde(default)]
    metrics: RawMetricsSection,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawGitSection {
    #[serde(default = "default_git_mode")]
    default_mode: String,
    #[serde(default = "default_true")]
    sparse_worktree: bool,
    #[serde(default)]
    auto_push: bool,
}

impl Default for RawGitSection {
    fn default() -> Self {
        Self {
            default_mode: default_git_mode(),
            sparse_worktree: true,
            auto_push: false,
        }
    }
}

fn default_git_mode() -> String {
    "single_worktree".to_owned()
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawGovernanceSection {
    #[serde(default = "default_max_order_rounds")]
    max_order_rounds: u8,
    #[serde(default = "default_true")]
    soft_pause_on_red: bool,
    #[serde(default = "default_max_recommended_depth")]
    max_recommended_depth: u8,
    #[serde(default = "default_participation")]
    default_participation: String,
}

impl Default for RawGovernanceSection {
    fn default() -> Self {
        Self {
            max_order_rounds: default_max_order_rounds(),
            soft_pause_on_red: true,
            max_recommended_depth: default_max_recommended_depth(),
            default_participation: default_participation(),
        }
    }
}

const fn default_max_order_rounds() -> u8 {
    3
}

const fn default_max_recommended_depth() -> u8 {
    3
}

const fn default_true() -> bool {
    true
}

fn default_participation() -> String {
    "lead".to_owned()
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawConcurrencySection {
    #[serde(default = "default_max_active_agents")]
    max_active_agents: u16,
    #[serde(default = "default_wake_policy")]
    wake_policy: String,
    #[serde(default = "default_idle_sleep_minutes")]
    idle_sleep_minutes: u16,
}

impl Default for RawConcurrencySection {
    fn default() -> Self {
        Self {
            max_active_agents: default_max_active_agents(),
            wake_policy: default_wake_policy(),
            idle_sleep_minutes: default_idle_sleep_minutes(),
        }
    }
}

const fn default_max_active_agents() -> u16 {
    4
}

fn default_wake_policy() -> String {
    "lru_evict".to_owned()
}

const fn default_idle_sleep_minutes() -> u16 {
    30
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawBuildSection {
    build_cmd: Option<String>,
    test_cmd: Option<String>,
    #[serde(default = "default_true")]
    singleflight: bool,
}

impl Default for RawBuildSection {
    fn default() -> Self {
        Self {
            build_cmd: None,
            test_cmd: None,
            singleflight: true,
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawTtsHttpSection {
    endpoint_url: String,
    voice_id: Option<String>,
    api_key_env: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawAsrHttpSection {
    endpoint_url: String,
    model: Option<String>,
    api_key_env: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawVoiceSection {
    #[serde(default = "default_true")]
    enabled: bool,
    #[serde(default = "default_announce_policy")]
    announce_policy: String,
    #[serde(default = "default_tts_provider")]
    tts_provider: String,
    tts_http: Option<RawTtsHttpSection>,
    #[serde(default = "default_asr_provider")]
    asr_provider: String,
    asr_http: Option<RawAsrHttpSection>,
    #[serde(default = "default_ptt_hotkey")]
    ptt_hotkey: String,
}

impl Default for RawVoiceSection {
    fn default() -> Self {
        Self {
            enabled: true,
            announce_policy: default_announce_policy(),
            tts_provider: default_tts_provider(),
            tts_http: None,
            asr_provider: default_asr_provider(),
            asr_http: None,
            ptt_hotkey: default_ptt_hotkey(),
        }
    }
}

fn default_announce_policy() -> String {
    "red_and_watched".to_owned()
}

fn default_tts_provider() -> String {
    "winrt".to_owned()
}

fn default_asr_provider() -> String {
    "none".to_owned()
}

fn default_ptt_hotkey() -> String {
    "Alt+Space".to_owned()
}

#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawMetricsSection {
    #[serde(default)]
    languages: Vec<String>,
    cpp_compile_commands: Option<String>,
    anti_demo_reviewer_agent: Option<String>,
}

fn parse_optional_non_empty(
    raw: Option<String>,
    err: ProjectParseError,
) -> Result<Option<NonEmptyText>, ProjectParseError> {
    match raw {
        Some(text) => NonEmptyText::parse(&text).map(Some).map_err(|_| err),
        None => Ok(None),
    }
}

fn parse_voice_section(raw: RawVoiceSection) -> Result<VoiceConfig, ProjectParseError> {
    let announce_policy =
        VoiceAnnouncePolicy::parse(&raw.announce_policy).ok_or_else(|| {
            ProjectParseError::InvalidVoiceAnnouncePolicy {
                value: raw.announce_policy.clone(),
            }
        })?;
    let tts_provider = TtsProvider::parse(&raw.tts_provider).ok_or_else(|| {
        ProjectParseError::InvalidTtsProvider {
            value: raw.tts_provider.clone(),
        }
    })?;
    let tts_http = match raw.tts_http {
        Some(cfg) => {
            let endpoint_url = NonEmptyText::parse(&cfg.endpoint_url)
                .map_err(|_| ProjectParseError::MissingOrInvalidTtsHttpConfig)?;
            let voice_id = parse_optional_non_empty(
                cfg.voice_id,
                ProjectParseError::MissingOrInvalidTtsHttpConfig,
            )?;
            let api_key_env = parse_optional_non_empty(
                cfg.api_key_env,
                ProjectParseError::MissingOrInvalidTtsHttpConfig,
            )?;
            Some(TtsHttpConfig {
                endpoint_url,
                voice_id,
                api_key_env,
            })
        }
        None => None,
    };
    if tts_provider == TtsProvider::Http && tts_http.is_none() {
        return Err(ProjectParseError::MissingOrInvalidTtsHttpConfig);
    }

    let asr_provider = AsrProvider::parse(&raw.asr_provider).ok_or_else(|| {
        ProjectParseError::InvalidAsrProvider {
            value: raw.asr_provider.clone(),
        }
    })?;
    let asr_http = match raw.asr_http {
        Some(cfg) => {
            let endpoint_url = NonEmptyText::parse(&cfg.endpoint_url)
                .map_err(|_| ProjectParseError::MissingOrInvalidAsrHttpConfig)?;
            let model = parse_optional_non_empty(
                cfg.model,
                ProjectParseError::MissingOrInvalidAsrHttpConfig,
            )?;
            let api_key_env = parse_optional_non_empty(
                cfg.api_key_env,
                ProjectParseError::MissingOrInvalidAsrHttpConfig,
            )?;
            Some(AsrHttpConfig {
                endpoint_url,
                model,
                api_key_env,
            })
        }
        None => None,
    };
    if asr_provider == AsrProvider::Http && asr_http.is_none() {
        return Err(ProjectParseError::MissingOrInvalidAsrHttpConfig);
    }

    let ptt_hotkey = NonEmptyText::parse(&raw.ptt_hotkey)
        .map_err(|_| ProjectParseError::EmptyPttHotkey)?;

    Ok(VoiceConfig {
        enabled: raw.enabled,
        announce_policy,
        tts_provider,
        tts_http,
        asr_provider,
        asr_http,
        ptt_hotkey,
    })
}

fn parse_metrics_section(raw: &RawMetricsSection) -> Result<MetricsConfig, ProjectParseError> {
    let mut languages = Vec::with_capacity(raw.languages.len());
    for lang in &raw.languages {
        let parsed = LanguageKind::parse(lang).ok_or_else(|| ProjectParseError::UnknownLanguage {
            value: lang.clone(),
        })?;
        if !languages.contains(&parsed) {
            languages.push(parsed);
        }
    }

    let cpp_compile_commands = match &raw.cpp_compile_commands {
        Some(path) => Some(
            RelFilePath::parse(path)
                .map_err(|source| ProjectParseError::InvalidCompileCommandsPath { source })?,
        ),
        None => None,
    };

    let anti_demo_reviewer_agent = match &raw.anti_demo_reviewer_agent {
        Some(agent) => Some(
            AgentKind::parse(agent)
                .map_err(|source| ProjectParseError::InvalidReviewerAgent { source })?,
        ),
        None => None,
    };

    Ok(MetricsConfig {
        languages,
        cpp_compile_commands,
        anti_demo_reviewer_agent,
    })
}

/// Parses `.mellos/project.toml` once at the boundary into a valid-by-construction `ProjectConfig`.
pub fn parse_project_toml(text: &str) -> Result<ProjectConfig, ProjectParseError> {
    let raw: RawProjectFile = toml::from_str(text).map_err(|err| ProjectParseError::TomlSyntax {
        detail: err.to_string(),
    })?;

    let schema_version = SchemaVersion::parse(raw.schema_version).ok_or(
        ProjectParseError::UnsupportedSchemaVersion {
            version: raw.schema_version,
        },
    )?;

    let name = NonEmptyText::parse(&raw.name).map_err(|_| ProjectParseError::EmptyProjectName)?;

    if raw.git.auto_push {
        return Err(ProjectParseError::AutoPushForbidden);
    }

    let parsed_git_mode = GitMode::parse(&raw.git.default_mode).ok_or_else(|| {
        ProjectParseError::InvalidDefaultGitMode {
            value: raw.git.default_mode.clone(),
        }
    })?;
    let git = GitConfig::with_sparse_worktree(parsed_git_mode, raw.git.sparse_worktree)
        .ok_or_else(|| ProjectParseError::InvalidDefaultGitMode {
            value: raw.git.default_mode.clone(),
        })?;

    let max_order_rounds = NonZeroU8::new(raw.governance.max_order_rounds)
        .ok_or(ProjectParseError::InvalidMaxOrderRounds)?;
    let max_recommended_depth = NonZeroU8::new(raw.governance.max_recommended_depth)
        .ok_or(ProjectParseError::InvalidMaxRecommendedDepth)?;
    let default_participation =
        ParticipationMode::parse(&raw.governance.default_participation).ok_or_else(|| {
            ProjectParseError::InvalidParticipationMode {
                value: raw.governance.default_participation.clone(),
            }
        })?;

    let max_active_agents = NonZeroU16::new(raw.concurrency.max_active_agents)
        .ok_or(ProjectParseError::InvalidMaxActiveAgents)?;
    let wake_policy = WakePolicy::parse(&raw.concurrency.wake_policy).ok_or_else(|| {
        ProjectParseError::InvalidWakePolicy {
            value: raw.concurrency.wake_policy.clone(),
        }
    })?;

    let build_cmd =
        parse_optional_non_empty(raw.build.build_cmd, ProjectParseError::EmptyBuildCmd)?;
    let test_cmd = parse_optional_non_empty(raw.build.test_cmd, ProjectParseError::EmptyTestCmd)?;
    let voice = parse_voice_section(raw.voice)?;
    let metrics = parse_metrics_section(&raw.metrics)?;

    Ok(ProjectConfig {
        schema_version,
        name,
        git,
        governance: GovernanceConfig {
            max_order_rounds,
            soft_pause_on_red: raw.governance.soft_pause_on_red,
            max_recommended_depth,
            default_participation,
        },
        concurrency: ConcurrencyPolicy {
            max_active_agents,
            wake_policy,
            idle_sleep_minutes: raw.concurrency.idle_sleep_minutes,
        },
        build: BuildConfig {
            build_cmd,
            test_cmd,
            singleflight: raw.build.singleflight,
        },
        voice,
        metrics,
    })
}
