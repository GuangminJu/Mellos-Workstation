use mellos_core::data::node::{BoundaryLevel, GitMode};
use serde::Serialize;

/// Wire/exit format required by an agent CLI's hook runner.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum HookDecisionFormat {
    /// Fail-open hooks (e.g. `agy 1.6.0`): MUST exit 0 and write `{"decision":"deny","reason":"..."}` to stdout.
    AgyExit0Json,
    /// Strict exit-code/JSON hooks (e.g. `claude 2.1.312`, `codex 0.159.2`): exit 2 + JSON payload on deny, exit 0 on allow.
    Exit2OrJson,
    /// Agent has no native hook runner; enforcement relies on L2 FS Watcher + L3 Scope Gate.
    Unsupported,
}

/// How pasted `Ctrl+V` screenshot attachments are delivered to a specific agent CLI.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ImageDeliveryMode {
    /// Native CLI flag on startup/resume (verified: `codex -i <FILE>`).
    CliImageFlag,
    /// Saved to temp file and referenced by absolute path in the BOSS envelope (verified: `agy 1.6.0`, `claude 2.1.312` Read tool).
    EnvelopePathReference,
}

/// Declarative capability profile for an agent adapter.
/// Orchestrators branch on these capabilities rather than scattering `if agent == "..."` checks.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[allow(clippy::struct_excessive_bools)]
pub struct AdapterCapabilities {
    pub hooks: bool,
    pub mcp: bool,
    pub ephemeral_config: bool,
    pub resume: bool,
    pub headless: bool,
    pub image_flag: bool,
    pub native_sandbox: bool,
    pub hook_format: HookDecisionFormat,
}

impl AdapterCapabilities {
    /// Computes the truthful boundary defense badge displayed in the UI.
    ///
    /// - `Strict`: isolated `per_node_worktree` (or native OS sandbox + native hooks) + Scope Gate
    /// - `Guarded`: native L1 hooks + Scope Gate (single worktree)
    /// - `Audited`: L2 FS Watcher + L3 Scope Gate only (no hooks, shared worktree)
    #[must_use]
    pub const fn effective_boundary_level(&self, effective_git_mode: GitMode) -> BoundaryLevel {
        match effective_git_mode {
            GitMode::PerNodeWorktree => BoundaryLevel::Strict,
            GitMode::SingleWorktree | GitMode::Inherit => {
                if self.hooks && self.native_sandbox {
                    BoundaryLevel::Strict
                } else if self.hooks {
                    BoundaryLevel::Guarded
                } else {
                    BoundaryLevel::Audited
                }
            }
        }
    }

    #[must_use]
    pub const fn image_delivery_mode(&self) -> ImageDeliveryMode {
        if self.image_flag {
            ImageDeliveryMode::CliImageFlag
        } else {
            ImageDeliveryMode::EnvelopePathReference
        }
    }
}
