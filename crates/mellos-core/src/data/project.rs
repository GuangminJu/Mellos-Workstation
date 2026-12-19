use std::num::{NonZeroU8, NonZeroU16};

use serde::Serialize;

use crate::data::node::{AgentKind, GitMode};
use crate::data::paths::RelFilePath;
use crate::data::text::NonEmptyText;
use crate::data::thought::ParticipationMode;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
pub enum SchemaVersion {
    V1,
}

impl SchemaVersion {
    #[must_use]
    pub const fn parse(raw: u32) -> Option<Self> {
        match raw {
            1 => Some(Self::V1),
            _ => None,
        }
    }

    #[must_use]
    pub const fn as_u32(self) -> u32 {
        match self {
            Self::V1 => 1,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum VoiceAnnouncePolicy {
    Muted,
    RedOnly,
    RedAndWatched,
    StudioAll,
}

impl VoiceAnnouncePolicy {
    #[must_use]
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim() {
            "muted" => Some(Self::Muted),
            "red_only" => Some(Self::RedOnly),
            "red_and_watched" => Some(Self::RedAndWatched),
            "studio_all" => Some(Self::StudioAll),
            _ => None,
        }
    }

    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Muted => "muted",
            Self::RedOnly => "red_only",
            Self::RedAndWatched => "red_and_watched",
            Self::StudioAll => "studio_all",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum TtsProvider {
    #[serde(rename = "winrt")]
    WinRt,
    Http,
}

impl TtsProvider {
    #[must_use]
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim() {
            "winrt" => Some(Self::WinRt),
            "http" => Some(Self::Http),
            _ => None,
        }
    }

    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::WinRt => "winrt",
            Self::Http => "http",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct TtsHttpConfig {
    pub endpoint_url: NonEmptyText,
    pub voice_id: Option<NonEmptyText>,
    pub api_key_env: Option<NonEmptyText>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum AsrProvider {
    None,
    Http,
}

impl AsrProvider {
    #[must_use]
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim() {
            "none" => Some(Self::None),
            "http" => Some(Self::Http),
            _ => None,
        }
    }

    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::Http => "http",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct AsrHttpConfig {
    pub endpoint_url: NonEmptyText,
    pub model: Option<NonEmptyText>,
    pub api_key_env: Option<NonEmptyText>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct VoiceConfig {
    pub enabled: bool,
    pub announce_policy: VoiceAnnouncePolicy,
    pub tts_provider: TtsProvider,
    pub tts_http: Option<TtsHttpConfig>,
    pub asr_provider: AsrProvider,
    pub asr_http: Option<AsrHttpConfig>,
    pub ptt_hotkey: NonEmptyText,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum WakePolicy {
    OnDemand,
    LruEvict,
    Queue,
    RejectWhenFull,
}

impl WakePolicy {
    #[must_use]
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim() {
            "on_demand" => Some(Self::OnDemand),
            "lru_evict" => Some(Self::LruEvict),
            "queue" => Some(Self::Queue),
            "reject_when_full" => Some(Self::RejectWhenFull),
            _ => None,
        }
    }

    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::OnDemand => "on_demand",
            Self::LruEvict => "lru_evict",
            Self::Queue => "queue",
            Self::RejectWhenFull => "reject_when_full",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct ConcurrencyPolicy {
    pub max_active_agents: NonZeroU16,
    pub wake_policy: WakePolicy,
    pub idle_sleep_minutes: u16,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct BuildConfig {
    pub build_cmd: Option<NonEmptyText>,
    pub test_cmd: Option<NonEmptyText>,
    pub singleflight: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum LanguageKind {
    Cpp,
    Rust,
    TypeScript,
    Python,
}

impl LanguageKind {
    #[must_use]
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim() {
            "cpp" | "c++" => Some(Self::Cpp),
            "rust" => Some(Self::Rust),
            "ts" | "typescript" => Some(Self::TypeScript),
            "py" | "python" => Some(Self::Python),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct GitConfig {
    default_mode: GitMode,
    sparse_worktree: bool,
}

impl GitConfig {
    /// Creates a valid project-level git config (`default_mode` cannot be `Inherit`;
    /// `sparse_worktree` defaults to `true`; auto-push is always forbidden).
    #[must_use]
    pub const fn new(default_mode: GitMode) -> Option<Self> {
        Self::with_sparse_worktree(default_mode, true)
    }

    /// Creates a project-level git config with explicit sparse-checkout toggle for `per_node_worktree`.
    #[must_use]
    pub const fn with_sparse_worktree(
        default_mode: GitMode,
        sparse_worktree: bool,
    ) -> Option<Self> {
        match default_mode {
            GitMode::SingleWorktree | GitMode::PerNodeWorktree => Some(Self {
                default_mode,
                sparse_worktree,
            }),
            GitMode::Inherit => None,
        }
    }

    #[must_use]
    pub const fn default_mode(self) -> GitMode {
        self.default_mode
    }

    /// Whether `per_node_worktree` uses Git cone sparse-checkout (materializing only the node's
    /// subtree, its `allowed_deps`, `.mellos/`, and root build files instead of copying huge
    /// unrelated directories such as UE `Content/` or `ThirdParty/`).
    #[must_use]
    pub const fn sparse_worktree(self) -> bool {
        self.sparse_worktree
    }

    /// Hard architectural invariant: Mellos Workstation never auto-pushes.
    #[must_use]
    pub const fn auto_push(self) -> bool {
        false
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct GovernanceConfig {
    pub max_order_rounds: NonZeroU8,
    pub soft_pause_on_red: bool,
    pub max_recommended_depth: NonZeroU8,
    pub default_participation: ParticipationMode,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct MetricsConfig {
    pub languages: Vec<LanguageKind>,
    pub cpp_compile_commands: Option<RelFilePath>,
    pub anti_demo_reviewer_agent: Option<AgentKind>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ProjectConfig {
    pub schema_version: SchemaVersion,
    pub name: NonEmptyText,
    pub git: GitConfig,
    pub governance: GovernanceConfig,
    pub concurrency: ConcurrencyPolicy,
    pub build: BuildConfig,
    pub voice: VoiceConfig,
    pub metrics: MetricsConfig,
}
