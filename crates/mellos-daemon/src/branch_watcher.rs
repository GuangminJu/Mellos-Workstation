use std::fmt;
use std::path::{Path, PathBuf};

use mellos_core::data::paths::RepoRoot;
use mellos_store::workspaces::WorkspaceId;
use notify::{Event, RecommendedWatcher, RecursiveMode, Watcher};
use tokio::sync::mpsc;

/// Debounced filesystem events emitted by the workspace watcher.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WorkspaceWatchSignal {
    HeadChanged { workspace_id: WorkspaceId },
    ConfigChanged { workspace_id: WorkspaceId },
}

/// Owns the underlying `notify` watcher for a workspace; stops watching cleanly when dropped.
pub struct WorkspaceWatcherHandle {
    _watcher: RecommendedWatcher,
}

impl fmt::Debug for WorkspaceWatcherHandle {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("WorkspaceWatcherHandle")
            .finish_non_exhaustive()
    }
}

/// Starts watching `.git/HEAD` (for branch switches) and `.mellos/` directories (for config reloads).
pub fn spawn_workspace_watcher(
    workspace_id: WorkspaceId,
    repo_root: &RepoRoot,
    tx: mpsc::UnboundedSender<WorkspaceWatchSignal>,
) -> Result<WorkspaceWatcherHandle, notify::Error> {
    let root_path = PathBuf::from(repo_root.as_str());
    let git_dir = root_path.join(".git");
    let root_mellos_dir = root_path.join(".mellos");

    let ws_for_cb = workspace_id;
    let mut watcher = notify::recommended_watcher(move |res: Result<Event, notify::Error>| {
        let Ok(event) = res else {
            return;
        };
        let mut saw_head = false;
        let mut saw_config = false;
        for path in &event.paths {
            if is_git_head_path(path) {
                saw_head = true;
            } else if is_mellos_config_path(path) {
                saw_config = true;
            }
        }
        if saw_head {
            let _ = tx.send(WorkspaceWatchSignal::HeadChanged {
                workspace_id: ws_for_cb.clone(),
            });
        }
        if saw_config {
            let _ = tx.send(WorkspaceWatchSignal::ConfigChanged {
                workspace_id: ws_for_cb.clone(),
            });
        }
    })?;

    if git_dir.is_dir() {
        let _ = watcher.watch(&git_dir, RecursiveMode::NonRecursive);
    }
    if root_mellos_dir.is_dir() {
        let _ = watcher.watch(&root_mellos_dir, RecursiveMode::Recursive);
    }

    Ok(WorkspaceWatcherHandle { _watcher: watcher })
}

fn is_git_head_path(path: &Path) -> bool {
    path.file_name()
        .and_then(|n| n.to_str())
        .is_some_and(|name| name.eq_ignore_ascii_case("HEAD"))
        && path
            .parent()
            .and_then(|p| p.file_name())
            .and_then(|n| n.to_str())
            .is_some_and(|dir| dir.eq_ignore_ascii_case(".git"))
}

fn is_mellos_config_path(path: &Path) -> bool {
    let has_mellos_component = path.components().any(|c| {
        c.as_os_str()
            .to_string_lossy()
            .eq_ignore_ascii_case(".mellos")
    });
    if !has_mellos_component {
        return false;
    }
    let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
        return false;
    };
    matches!(
        name,
        "project.toml" | "node.toml" | "waivers.toml" | "STANDARDS.md" | "CHARTER.md"
    )
}
