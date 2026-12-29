use std::fmt;
use std::path::{Path, PathBuf};

use mellos_core::data::paths::RepoRoot;
use mellos_core::data::workspace::WorkspaceId;
use mellos_core::rules::unit_files::{
    AUDITOR_DIR_NAME, MELLOS_DIR_NAME, is_workspace_config_file_name,
};
use notify::{Event, RecommendedWatcher, RecursiveMode, Watcher};
use tokio::sync::mpsc;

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
    let parent = path.parent();
    let in_mellos_dir = parent
        .and_then(Path::file_name)
        .is_some_and(|dir| dir.eq_ignore_ascii_case(MELLOS_DIR_NAME));
    let in_auditor_dir = parent
        .and_then(Path::file_name)
        .is_some_and(|dir| dir.eq_ignore_ascii_case(AUDITOR_DIR_NAME))
        && parent
            .and_then(Path::parent)
            .and_then(Path::file_name)
            .is_some_and(|dir| dir.eq_ignore_ascii_case(MELLOS_DIR_NAME));
    let is_read_file = path
        .file_name()
        .and_then(|name| name.to_str())
        .is_some_and(is_workspace_config_file_name);
    (in_mellos_dir || in_auditor_dir) && is_read_file
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn watches_standard_and_auditor_config_files_only() {
        assert!(is_mellos_config_path(Path::new(
            "C:/Repo/.mellos/project.toml"
        )));
        assert!(is_mellos_config_path(Path::new(
            "C:/Repo/Src/.mellos/node.toml"
        )));
        assert!(is_mellos_config_path(Path::new(
            "C:/Repo/.mellos/auditor/node.toml"
        )));
        assert!(is_mellos_config_path(Path::new(
            "C:/Repo/.mellos/auditor/CHARTER.md"
        )));
        assert!(is_mellos_config_path(Path::new(
            "C:/Repo/.mellos/auditor/INSTRUCTIONS.md"
        )));
        assert!(!is_mellos_config_path(Path::new(
            "C:/Repo/.mellos/auditor/agy-conversation"
        )));
        assert!(!is_mellos_config_path(Path::new(
            "C:/Repo/auditor/node.toml"
        )));
    }
}
