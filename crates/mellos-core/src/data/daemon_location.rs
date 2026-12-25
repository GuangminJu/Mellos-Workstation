//! Where the current user's daemon is found and the environment variables shared between the
//! daemon, adapters, the `mellos` command and the desktop shell.

use std::fmt;
use std::path::{Path, PathBuf};

use serde::Serialize;
use thiserror::Error;

pub const DEFAULT_DAEMON_PORT: u16 = 47890;
pub const PORT_ENV: &str = "MELLOS_PORT";
pub const RUNTIME_DIR_ENV: &str = "MELLOS_RUNTIME_DIR";
pub const LOCAL_APP_DATA_ENV: &str = "LOCALAPPDATA";
/// Tells the `mellos` command in a unit's session which directory is the unit's.
pub const UNIT_DIR_ENV: &str = "MELLOS_UNIT_DIR";
pub const USER_GLOSSARY_FILE_NAME: &str = "glossary.toml";
pub const TRANSLATOR_DIR_NAME: &str = "translator";

#[derive(Debug, Clone, PartialEq, Eq, Error)]
#[error(
    "cannot locate the Mellos data directory: neither MELLOS_RUNTIME_DIR nor LOCALAPPDATA is set"
)]
pub struct RuntimeDirUnknown;

#[derive(Debug, Clone, PartialEq, Eq, Error)]
#[error("invalid daemon url '{url}': must start with http://127.0.0.1:")]
pub struct InvalidDaemonUrl {
    pub url: String,
}

/// Validated loopback-only daemon base URL (enforcing security baseline `127.0.0.1`).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
#[serde(transparent)]
pub struct LoopbackDaemonUrl(String);

impl LoopbackDaemonUrl {
    pub fn parse(raw: &str) -> Result<Self, InvalidDaemonUrl> {
        let trimmed = raw.trim().trim_end_matches('/');
        if let Some(rest) = trimmed.strip_prefix("http://127.0.0.1:")
            && !rest.chars().any(|c| c.is_whitespace() || c.is_control())
        {
            let port_part = rest.split('/').next().unwrap_or("");
            if !port_part.is_empty() && port_part.parse::<u16>().is_ok_and(|p| p > 0) {
                return Ok(Self(trimmed.to_owned()));
            }
        }
        Err(InvalidDaemonUrl {
            url: raw.to_owned(),
        })
    }

    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for LoopbackDaemonUrl {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// The directory holding the daemon's key, discovery file and database: the one
/// `MELLOS_RUNTIME_DIR` names, otherwise `mellos` under the user's local application data.
pub fn runtime_dir_from(
    runtime_dir: Option<&str>,
    local_app_data: Option<&str>,
) -> Result<PathBuf, RuntimeDirUnknown> {
    if let Some(dir) = named(runtime_dir) {
        return Ok(PathBuf::from(dir));
    }
    named(local_app_data)
        .map(|local| PathBuf::from(local).join("mellos"))
        .ok_or(RuntimeDirUnknown)
}

/// The user-level translation glossary file (`<runtime_dir>/glossary.toml`).
#[must_use]
pub fn user_glossary_path(runtime_dir: &Path) -> PathBuf {
    runtime_dir.join(USER_GLOSSARY_FILE_NAME)
}

/// The working/runtime directory reserved for the local translator (`<runtime_dir>/translator`).
#[must_use]
pub fn translator_dir(runtime_dir: &Path) -> PathBuf {
    runtime_dir.join(TRANSLATOR_DIR_NAME)
}

fn named(value: Option<&str>) -> Option<&str> {
    value.map(str::trim).filter(|value| !value.is_empty())
}
