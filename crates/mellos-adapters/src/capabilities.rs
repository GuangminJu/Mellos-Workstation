use serde::Serialize;

/// What an agent CLI can do for Mellos without any change to the CLI's own configuration.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
pub struct AdapterCapabilities {
    pub continue_last_in_dir: bool,
    pub headless: bool,
    pub sandbox: bool,
}
