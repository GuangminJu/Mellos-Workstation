use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use mellos_core::data::node::{GitMode, NodeId};
use mellos_core::data::paths::{RelDirPath, RelFilePath, RepoRoot};
use mellos_core::data::text::NonEmptyText;
use mellos_store::workspaces::WorkspaceId;
use thiserror::Error;

const MAX_COLD_START_DIFF_CHARS: usize = 2_000;

#[derive(Debug, Error)]
pub enum GitOpError {
    #[error("git command failed: {message}")]
    CommandFailed { message: String },
    #[error("failed to execute git: {source}")]
    SpawnFailed {
        #[source]
        source: std::io::Error,
    },
}

fn git_command(cwd: &Path) -> Command {
    let mut cmd = Command::new("git");
    cmd.current_dir(cwd);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    cmd
}

/// Detects the current Git branch for `repo_root` (never fails; falls back cleanly for unborn/non-git dirs).
#[must_use]
pub fn detect_current_branch(repo_root: &RepoRoot) -> NonEmptyText {
    let root_path = PathBuf::from(repo_root.as_str());
    if let Ok(output) = git_command(&root_path)
        .args(["symbolic-ref", "--short", "HEAD"])
        .output()
        && output.status.success()
    {
        let raw = String::from_utf8_lossy(&output.stdout).trim().to_owned();
        if let Ok(parsed) = NonEmptyText::parse(&raw) {
            return parsed;
        }
    }

    if let Ok(output) = git_command(&root_path)
        .args(["rev-parse", "--short", "HEAD"])
        .output()
        && output.status.success()
    {
        let raw = String::from_utf8_lossy(&output.stdout).trim().to_owned();
        if let Ok(parsed) = NonEmptyText::parse(&format!("detached-{raw}")) {
            return parsed;
        }
    }

    if let Ok(head_raw) = fs::read_to_string(root_path.join(".git").join("HEAD"))
        && let Some(ref_part) = head_raw.trim().strip_prefix("ref: refs/heads/")
        && let Ok(parsed) = NonEmptyText::parse(ref_part)
    {
        return parsed;
    }

    NonEmptyText::parse("main").expect("literal 'main' is non-empty")
}

/// Returns the current short HEAD commit hash if the repository has at least one commit.
#[must_use]
pub fn head_commit_short(repo_root: &RepoRoot) -> Option<NonEmptyText> {
    let root_path = PathBuf::from(repo_root.as_str());
    let output = git_command(&root_path)
        .args(["rev-parse", "--short", "HEAD"])
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    NonEmptyText::parse(String::from_utf8_lossy(&output.stdout).trim()).ok()
}

/// Computes a bounded cold-start external `git diff --stat` summary since `last_seen_commit`
/// scoped to `node_dir`.
#[must_use]
pub fn cold_start_diff_summary(
    repo_root: &RepoRoot,
    last_seen_commit: &str,
    node_dir: &RelDirPath,
) -> Option<String> {
    let root_path = PathBuf::from(repo_root.as_str());
    let mut cmd = git_command(&root_path);
    cmd.args(["diff", "--stat", &format!("{last_seen_commit}..HEAD")]);
    if !node_dir.is_root() {
        cmd.arg("--").arg(node_dir.as_str());
    }
    let output = cmd.output().ok()?;
    if !output.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&output.stdout).trim().to_owned();
    if text.is_empty() {
        return None;
    }
    if text.len() > MAX_COLD_START_DIFF_CHARS {
        let truncated: String = text.chars().take(MAX_COLD_START_DIFF_CHARS).collect();
        Some(format!("{truncated}\n... (truncated)"))
    } else {
        Some(text)
    }
}

/// Lists modified/untracked repository files (excluding `.mellos/` and `.git/` via `RelFilePath`).
#[must_use]
pub fn list_working_tree_changed_files(repo_root: &RepoRoot) -> Vec<RelFilePath> {
    let root_path = PathBuf::from(repo_root.as_str());
    let Ok(output) = git_command(&root_path)
        .args(["status", "--porcelain=v1", "-uall"])
        .output()
    else {
        return Vec::new();
    };
    if !output.status.success() {
        return Vec::new();
    }

    let mut files = Vec::new();
    let stdout = String::from_utf8_lossy(&output.stdout);
    for line in stdout.lines() {
        if line.len() < 4 {
            continue;
        }
        let path_part = line[3..].trim();
        let effective = path_part
            .rsplit_once(" -> ")
            .map_or(path_part, |(_, dst)| dst)
            .trim_matches('"');
        if let Ok(rel) = RelFilePath::parse(effective)
            && !files.contains(&rel)
        {
            files.push(rel);
        }
    }
    files.sort();
    files
}

/// Computes the deterministic per-node worktree directory path under `worktrees_root`.
#[must_use]
pub fn node_worktree_path(
    worktrees_root: &Path,
    workspace_id: &WorkspaceId,
    branch: &NonEmptyText,
    node_id: &NodeId,
) -> PathBuf {
    let safe_node = node_id.as_str().replace('/', "__");
    let safe_branch = branch.as_str().replace(['/', '\\', ':', ' '], "_");
    worktrees_root
        .join(workspace_id.as_str())
        .join(format!("{safe_branch}__{safe_node}"))
}

/// Resolves the effective Git working directory for a node: if `per_node_worktree` is active and
/// its worktree exists on disk, returns that worktree root; otherwise returns the main `repo_root`.
#[must_use]
pub fn resolve_node_git_root(
    repo_root: &RepoRoot,
    worktrees_root: &Path,
    workspace_id: &WorkspaceId,
    branch: &NonEmptyText,
    node_id: &NodeId,
    effective_git_mode: GitMode,
) -> RepoRoot {
    if effective_git_mode == GitMode::PerNodeWorktree {
        let wt = node_worktree_path(worktrees_root, workspace_id, branch, node_id);
        if wt.join(".git").exists()
            && let Ok(parsed) = RepoRoot::parse(&wt.display().to_string())
        {
            return parsed;
        }
    }
    repo_root.clone()
}

/// Ensures an isolated Git worktree exists on demand for `per_node_worktree` mode.
pub fn ensure_node_worktree(
    repo_root: &RepoRoot,
    worktrees_root: &Path,
    workspace_id: &WorkspaceId,
    branch: &NonEmptyText,
    node_id: &NodeId,
) -> Result<PathBuf, GitOpError> {
    let target = node_worktree_path(worktrees_root, workspace_id, branch, node_id);

    if target.join(".git").exists() {
        return Ok(target);
    }

    if let Some(parent) = target.parent() {
        fs::create_dir_all(parent).map_err(|source| GitOpError::SpawnFailed { source })?;
    }

    let root_path = PathBuf::from(repo_root.as_str());
    let output = git_command(&root_path)
        .args(["worktree", "add", "--detach"])
        .arg(&target)
        .arg("HEAD")
        .output()
        .map_err(|source| GitOpError::SpawnFailed { source })?;

    if !output.status.success() {
        return Err(GitOpError::CommandFailed {
            message: String::from_utf8_lossy(&output.stderr).trim().to_owned(),
        });
    }

    Ok(target)
}

/// Stages ONLY explicitly verified `files` (`git add -- <files>`) and creates a local commit.
/// NEVER runs `git add -A`, `git add .`, or `git push`.
pub fn commit_verified_files(
    repo_root: &RepoRoot,
    files: &[RelFilePath],
    commit_message: &NonEmptyText,
) -> Result<Option<NonEmptyText>, GitOpError> {
    if files.is_empty() {
        return Ok(None);
    }
    let root_path = PathBuf::from(repo_root.as_str());

    let mut add_cmd = git_command(&root_path);
    add_cmd.args(["add", "--"]);
    for file in files {
        add_cmd.arg(file.as_str());
    }
    let add_out = add_cmd
        .output()
        .map_err(|source| GitOpError::SpawnFailed { source })?;
    if !add_out.status.success() {
        return Err(GitOpError::CommandFailed {
            message: String::from_utf8_lossy(&add_out.stderr).trim().to_owned(),
        });
    }

    let commit_out = git_command(&root_path)
        .args(["commit", "-m", commit_message.as_str(), "--"])
        .args(files.iter().map(RelFilePath::as_str))
        .output()
        .map_err(|source| GitOpError::SpawnFailed { source })?;
    if !commit_out.status.success() {
        let stderr = String::from_utf8_lossy(&commit_out.stderr);
        let stdout = String::from_utf8_lossy(&commit_out.stdout);
        if stdout.contains("nothing to commit") || stderr.contains("nothing to commit") {
            return Ok(head_commit_short(repo_root));
        }
        return Err(GitOpError::CommandFailed {
            message: format!("{} {}", stderr.trim(), stdout.trim()).trim().to_owned(),
        });
    }

    Ok(head_commit_short(repo_root))
}
