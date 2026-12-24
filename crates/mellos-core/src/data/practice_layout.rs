//! Where the bundled Mellos Coding cases and Mellos Mapping server live beside an installed
//! Mellos program. Path layout only — callers check existence and read files themselves.

use std::path::{Path, PathBuf};

pub const PRACTICE_DIR_NAME: &str = "practice";
pub const CODING_CASES_DIR_NAME: &str = "coding";
pub const MAPPING_DIR_NAME: &str = "mapping";
pub const MAPPING_DIST_DIR_NAME: &str = "dist";
pub const MAPPING_SERVER_FILE_NAME: &str = "server.mjs";

/// The layout of the `practice/` folder placed beside an installed Mellos executable.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PracticeLayout {
    root: PathBuf,
}

impl PracticeLayout {
    /// Derives the `practice/` folder beside `program` (e.g. `.../mellos.exe` -> `.../practice`).
    #[must_use]
    pub fn beside(program: &Path) -> Self {
        Self {
            root: program.with_file_name(PRACTICE_DIR_NAME),
        }
    }

    #[must_use]
    pub fn from_root(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    #[must_use]
    pub fn root_dir(&self) -> &Path {
        &self.root
    }

    #[must_use]
    pub fn coding_cases_dir(&self) -> PathBuf {
        self.root.join(CODING_CASES_DIR_NAME)
    }

    #[must_use]
    pub fn map_server_path(&self) -> PathBuf {
        self.root
            .join(MAPPING_DIR_NAME)
            .join(MAPPING_DIST_DIR_NAME)
            .join(MAPPING_SERVER_FILE_NAME)
    }
}
