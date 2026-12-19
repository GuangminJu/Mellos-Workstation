use serde::Serialize;

/// What an agent CLI can do for Mellos without any change to the CLI's own configuration.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
// VIOLATION: more than three bools - each is an independent fact about one CLI and any
// combination occurs, so there is no state machine or enum these would collapse into.
#[allow(clippy::struct_excessive_bools)]
pub struct AdapterCapabilities {
    pub continue_last_in_dir: bool,
    /// A session with no conversation to continue opens at the input prompt, with no choice
    /// screen (folder trust, first-run notice) in front of it.
    pub fresh_session_starts_at_prompt: bool,
    pub headless: bool,
    pub sandbox: bool,
}
