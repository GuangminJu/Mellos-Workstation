//! Where the current user's daemon is found. The daemon, the `mellos` command and the desktop
//! shell each locate it on their own, so they share this one answer.

use std::path::PathBuf;

use thiserror::Error;

pub const DEFAULT_DAEMON_PORT: u16 = 47890;
pub const PORT_ENV: &str = "MELLOS_PORT";
pub const RUNTIME_DIR_ENV: &str = "MELLOS_RUNTIME_DIR";
pub const LOCAL_APP_DATA_ENV: &str = "LOCALAPPDATA";

#[derive(Debug, Clone, PartialEq, Eq, Error)]
#[error(
    "cannot locate the Mellos data directory: neither MELLOS_RUNTIME_DIR nor LOCALAPPDATA is set"
)]
pub struct RuntimeDirUnknown;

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

fn named(value: Option<&str>) -> Option<&str> {
    value.map(str::trim).filter(|value| !value.is_empty())
}
