use std::fmt;
use std::path::{Path, PathBuf};

use mellos_core::data::paths::RepoRoot;
use mellos_store::workspaces::WorkspaceId;
use notify::{Event, RecommendedWatcher, RecursiveMode, Watcher};
use tokio::sync::mpsc;

use crate::workspace_loader::UnitText;

/// Stops watching when dropped.
pub struct ConfigWatcherHandle {
    _watcher: RecommendedWatcher,
}

impl fmt::Debug for ConfigWatcherHandle {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ConfigWatcherHandle")
            .finish_non_exhaustive()
    }
}

/// Sends `workspace_id` on `changed` whenever a file Mellos reads under a `.mellos` directory
/// of the repository changes. Every unit has its own `.mellos` directory, and a new unit can
/// appear anywhere, so the whole repository is watched.
pub fn spawn_config_watcher(
    workspace_id: WorkspaceId,
    repo_root: &RepoRoot,
    changed: mpsc::UnboundedSender<WorkspaceId>,
) -> Result<ConfigWatcherHandle, notify::Error> {
    let mut watcher = notify::recommended_watcher(move |res: Result<Event, notify::Error>| {
        if res.is_ok_and(|event| event.paths.iter().any(|path| is_mellos_config_path(path))) {
            let _ = changed.send(workspace_id.clone());
        }
    })?;
    watcher.watch(&PathBuf::from(repo_root.as_str()), RecursiveMode::Recursive)?;
    Ok(ConfigWatcherHandle { _watcher: watcher })
}

fn is_mellos_config_path(path: &Path) -> bool {
    let in_mellos_dir = path
        .parent()
        .and_then(Path::file_name)
        .is_some_and(|dir| dir.eq_ignore_ascii_case(".mellos"));
    let is_read_file = path
        .file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| {
            matches!(name, "project.toml" | "node.toml") || UnitText::is_file_name(name)
        });
    in_mellos_dir && is_read_file
}
