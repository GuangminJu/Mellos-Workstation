use std::path::{Path, PathBuf};

use mellos_core::data::node::{AgentKind, AgentKindError};
use mellos_core::data::text::{NonEmptyText, TextError};
use mellos_core::rules::unit_files::new_workspace_files;
use serde::Serialize;
use thiserror::Error;

#[derive(Debug, Error)]
pub enum InitError {
    #[error("target workspace directory '{path}' does not exist or is not a directory")]
    TargetNotDirectory { path: PathBuf },
    #[error("invalid project name: {0}")]
    InvalidName(#[from] TextError),
    #[error("invalid agent '{raw}': {source}")]
    InvalidAgent { raw: String, source: AgentKindError },
    #[error("workspace already contains '{path}' (pass --force to overwrite)")]
    AlreadyInitialized { path: PathBuf },
    #[error("filesystem write error at '{path}': {detail}")]
    Io { path: PathBuf, detail: String },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InitOptions {
    pub path: PathBuf,
    pub name: Option<String>,
    pub agent: String,
    pub force: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct InitOutcome {
    pub workspace_root: PathBuf,
    pub mellos_dir: PathBuf,
    pub written_files: Vec<PathBuf>,
}

pub const DEFAULT_INIT_AGENT: &str = "agy";

impl InitOptions {
    /// What `mellos init <path>` means with no further arguments.
    #[must_use]
    pub fn with_defaults(path: PathBuf) -> Self {
        Self {
            path,
            name: None,
            agent: DEFAULT_INIT_AGENT.to_owned(),
            force: false,
        }
    }
}

/// Makes the directory a workspace of one root unit.
pub fn run_init_command(options: &InitOptions) -> Result<InitOutcome, InitError> {
    if !options.path.is_dir() {
        return Err(InitError::TargetNotDirectory {
            path: options.path.clone(),
        });
    }
    let dir_name = options.path.file_name().and_then(|name| name.to_str());
    let project_name =
        NonEmptyText::parse(options.name.as_deref().or(dir_name).unwrap_or("Workspace"))?;
    let agent = AgentKind::parse(&options.agent).map_err(|source| InitError::InvalidAgent {
        raw: options.agent.clone(),
        source,
    })?;

    let mellos_dir = options.path.join(".mellos");
    let project_toml_path = mellos_dir.join("project.toml");
    if !options.force && project_toml_path.exists() {
        return Err(InitError::AlreadyInitialized {
            path: project_toml_path,
        });
    }

    let files = new_workspace_files(&project_name, agent);
    std::fs::create_dir_all(&mellos_dir).map_err(|err| InitError::Io {
        path: mellos_dir.clone(),
        detail: err.to_string(),
    })?;
    let mut written_files = Vec::new();
    for (filename, content) in [
        ("project.toml", &files.project_toml),
        ("node.toml", &files.root.node_toml),
        ("CHARTER.md", &files.root.charter_md),
    ] {
        let dest = mellos_dir.join(filename);
        write_file(&dest, content)?;
        written_files.push(dest);
    }

    Ok(InitOutcome {
        workspace_root: options.path.clone(),
        mellos_dir,
        written_files,
    })
}

fn write_file(path: &Path, content: &str) -> Result<(), InitError> {
    std::fs::write(path, content).map_err(|err| InitError::Io {
        path: path.to_path_buf(),
        detail: err.to_string(),
    })
}
