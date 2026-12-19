use serde::Serialize;

/// What an agent CLI can do for Mellos without any change to the CLI's own configuration.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[allow(clippy::struct_excessive_bools)]
pub struct AdapterCapabilities {
    pub continue_last_in_dir: bool,
    pub headless: bool,
    pub sandbox: bool,
    /// Whether the CLI supports injecting `mellos mcp` via per-launch flags/ephemeral config
    /// without mutating global user configuration or breaking existing auth.
    pub mcp_via_launch_flag: bool,
    /// Whether the CLI enables terminal bracketed-paste mode (`ESC[?2004h`).
    pub supports_bracketed_paste: bool,
}
