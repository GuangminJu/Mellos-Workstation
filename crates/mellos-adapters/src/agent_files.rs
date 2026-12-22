//! Reading what the agents' programs keep in the person's home directory.

use std::fs;
use std::path::Path;

pub(crate) fn read_json(path: &Path) -> Option<serde_json::Value> {
    serde_json::from_slice(&fs::read(path).ok()?).ok()
}

/// `path` in the one spelling to compare folders by: the programs differ in slashes and in the
/// case of the drive letter.
pub(crate) fn folder_key(path: &str) -> String {
    path.replace('\\', "/")
        .trim_end_matches('/')
        .to_ascii_lowercase()
}
