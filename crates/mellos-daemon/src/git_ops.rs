use std::collections::BTreeSet;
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
    #[error("HEAD no longer descends from session base commit {base}; history was rewritten")]
    HistoryRewritten { base: String },
    #[error("per-node worktree '{path}' does not exist", path = path.display())]
    WorktreeMissing { path: PathBuf },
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

/// Paths changed in a working tree since a session's base commit.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PendingChanges {
    /// Paths touched by any non-gate commit in `base..HEAD`.
    pub committed_paths: Vec<String>,
    /// Paths touched by any commit after the base that the Scope Gate did not make, by the
    /// staged or unstaged tree, or as untracked files.
    pub gate_paths: Vec<String>,
    /// Paths that differ from `HEAD`, plus untracked files: what a gate commit now records.
    pub commit_paths: Vec<String>,
}

/// Lists all staged, unstaged, and untracked working-tree paths relative to `HEAD`.
pub fn working_tree_dirty_paths(repo_root: &RepoRoot) -> Result<Vec<String>, GitOpError> {
    let against_head = git_nul_paths(
        repo_root,
        &["diff", "--name-only", "--no-renames", "-z", "HEAD"],
    )?;
    let untracked = git_nul_paths(
        repo_root,
        &["ls-files", "--others", "--exclude-standard", "-z"],
    )?;
    let mut dirty: Vec<String> = against_head.into_iter().chain(untracked).collect();
    dirty.sort();
    dirty.dedup();
    Ok(dirty)
}

/// Returns the full hash of `HEAD`.
pub fn head_commit_full(repo_root: &RepoRoot) -> Result<NonEmptyText, GitOpError> {
    let text = git_stdout(repo_root, &["rev-parse", "--verify", "HEAD"])?;
    NonEmptyText::parse(text.trim()).map_err(|_| GitOpError::CommandFailed {
        message: "git rev-parse HEAD returned no commit".to_owned(),
    })
}

/// Lists every change since `base` that the Scope Gate has not already committed.
/// Renames are reported as a deletion and an addition so both sides are judged.
pub fn pending_changes(
    repo_root: &RepoRoot,
    base: &NonEmptyText,
    gate_commits: &BTreeSet<String>,
) -> Result<PendingChanges, GitOpError> {
    let is_ancestor = git_command(&PathBuf::from(repo_root.as_str()))
        .args(["merge-base", "--is-ancestor", base.as_str(), "HEAD"])
        .status()
        .map_err(|source| GitOpError::SpawnFailed { source })?;
    if !is_ancestor.success() {
        return Err(GitOpError::HistoryRewritten {
            base: base.as_str().to_owned(),
        });
    }

    let range = format!("{}..HEAD", base.as_str());
    let commits = git_stdout(repo_root, &["rev-list", &range])?;
    let mut committed_paths = Vec::new();
    for commit in commits.lines().filter(|c| !gate_commits.contains(*c)) {
        committed_paths.extend(git_nul_paths(
            repo_root,
            &[
                "diff-tree",
                "-r",
                "-m",
                "--root",
                "--no-commit-id",
                "--no-renames",
                "--name-only",
                "-z",
                commit,
            ],
        )?);
    }
    committed_paths.sort();
    committed_paths.dedup();

    let commit_paths = working_tree_dirty_paths(repo_root)?;

    let mut gate_paths = committed_paths.clone();
    gate_paths.extend(commit_paths.iter().cloned());
    gate_paths.sort();
    gate_paths.dedup();

    Ok(PendingChanges {
        committed_paths,
        gate_paths,
        commit_paths,
    })
}

fn git_stdout(repo_root: &RepoRoot, args: &[&str]) -> Result<String, GitOpError> {
    let output = git_command(&PathBuf::from(repo_root.as_str()))
        .args(args)
        .output()
        .map_err(|source| GitOpError::SpawnFailed { source })?;
    if !output.status.success() {
        return Err(GitOpError::CommandFailed {
            message: format!(
                "git {}: {}",
                args.join(" "),
                String::from_utf8_lossy(&output.stderr).trim()
            ),
        });
    }
    String::from_utf8(output.stdout).map_err(|_| GitOpError::CommandFailed {
        message: format!("git {} printed a path that is not UTF-8", args.join(" ")),
    })
}

fn git_nul_paths(repo_root: &RepoRoot, args: &[&str]) -> Result<Vec<String>, GitOpError> {
    Ok(git_stdout(repo_root, args)?
        .split('\0')
        .filter(|p| !p.is_empty())
        .map(str::to_owned)
        .collect())
}

/// Computes the deterministic local Git branch name for a `per_node_worktree` node.
/// Uses `__` instead of `/` inside `node_id` so parent (`source`) and child (`source__game-core`)
/// never collide as Git ref prefixes.
#[must_use]
pub fn node_worktree_branch(branch: &NonEmptyText, node_id: &NodeId) -> String {
    let safe_node = node_id.as_str().replace('/', "__");
    let safe_branch = branch.as_str().replace(['/', '\\', ':', ' '], "_");
    format!("mellos/{safe_branch}/{safe_node}")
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

/// Resolves the Git working directory a node writes in: its own worktree in
/// `per_node_worktree` mode, otherwise the main repository.
pub fn resolve_node_git_root(
    repo_root: &RepoRoot,
    worktrees_root: &Path,
    workspace_id: &WorkspaceId,
    branch: &NonEmptyText,
    node_id: &NodeId,
    effective_git_mode: GitMode,
) -> Result<RepoRoot, GitOpError> {
    if effective_git_mode != GitMode::PerNodeWorktree {
        return Ok(repo_root.clone());
    }
    let wt = node_worktree_path(worktrees_root, workspace_id, branch, node_id);
    if !wt.join(".git").exists() {
        return Err(GitOpError::WorktreeMissing { path: wt });
    }
    RepoRoot::parse(&wt.display().to_string()).map_err(|err| GitOpError::CommandFailed {
        message: format!(
            "worktree path '{}' is not a valid repository root: {err}",
            wt.display()
        ),
    })
}

fn run_git_checked(cwd: &Path, args: &[&str]) -> Result<(), GitOpError> {
    let output = git_command(cwd)
        .args(args)
        .output()
        .map_err(|source| GitOpError::SpawnFailed { source })?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let stdout = String::from_utf8_lossy(&output.stdout);
        return Err(GitOpError::CommandFailed {
            message: format!(
                "git {}: {} {}",
                args.join(" "),
                stderr.trim(),
                stdout.trim()
            )
            .trim()
            .to_owned(),
        });
    }
    Ok(())
}

fn local_branch_exists(root_path: &Path, branch_name: &str) -> Result<bool, GitOpError> {
    let status = git_command(root_path)
        .args([
            "show-ref",
            "--verify",
            "--quiet",
            &format!("refs/heads/{branch_name}"),
        ])
        .status()
        .map_err(|source| GitOpError::SpawnFailed { source })?;
    Ok(status.success())
}

/// Ensures an isolated Git worktree exists on demand for `per_node_worktree` mode.
///
/// When `sparse_dirs` is `Some(dirs)`, initializes Git `--cone` sparse-checkout before checking
/// out files so huge unrelated subtrees (e.g. UE `Content/`, `ThirdParty/`, sibling modules) are
/// never materialized on disk.
pub fn ensure_node_worktree(
    repo_root: &RepoRoot,
    worktrees_root: &Path,
    workspace_id: &WorkspaceId,
    branch: &NonEmptyText,
    node_id: &NodeId,
    sparse_dirs: Option<&[RelDirPath]>,
) -> Result<PathBuf, GitOpError> {
    let target = node_worktree_path(worktrees_root, workspace_id, branch, node_id);

    if target.join(".git").exists() {
        return Ok(target);
    }

    if let Some(parent) = target.parent() {
        fs::create_dir_all(parent).map_err(|source| GitOpError::SpawnFailed { source })?;
    }

    let root_path = PathBuf::from(repo_root.as_str());
    let wt_branch = node_worktree_branch(branch, node_id);
    let target_str = target.display().to_string();

    if local_branch_exists(&root_path, &wt_branch)? {
        run_git_checked(
            &root_path,
            &["worktree", "add", "--no-checkout", &target_str, &wt_branch],
        )?;
    } else {
        run_git_checked(
            &root_path,
            &[
                "worktree",
                "add",
                "--no-checkout",
                "-b",
                &wt_branch,
                &target_str,
                "HEAD",
            ],
        )?;
    }

    if let Some(dirs) = sparse_dirs {
        run_git_checked(&target, &["sparse-checkout", "init", "--cone"])?;
        let mut set_args: Vec<&str> = vec!["sparse-checkout", "set", "--cone", "--", ".mellos"];
        for dir in dirs {
            if !dir.is_root() {
                set_args.push(dir.as_str());
            }
        }
        run_git_checked(&target, &set_args)?;
    }

    run_git_checked(&target, &["checkout"])?;
    Ok(target)
}

/// Lists all staged paths in the Git index (`git diff --cached`).
pub fn staged_paths(repo_root: &RepoRoot) -> Result<Vec<String>, GitOpError> {
    let mut paths = git_nul_paths(
        repo_root,
        &["diff", "--cached", "--name-only", "--no-renames", "-z"],
    )?;
    paths.sort();
    paths.dedup();
    Ok(paths)
}

/// Lists commit hashes in chronological order (`--reverse`) reachable from `head` but not `base`.
pub fn commits_between(
    repo_root: &RepoRoot,
    base: &str,
    head: &str,
) -> Result<Vec<String>, GitOpError> {
    let range = format!("{base}..{head}");
    let out = git_stdout(repo_root, &["rev-list", "--reverse", &range])?;
    Ok(out
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .map(str::to_owned)
        .collect())
}

/// Lists all unique normalized paths touched across `commits` (`--no-renames`).
pub fn commit_touched_paths(
    repo_root: &RepoRoot,
    commits: &[String],
) -> Result<Vec<String>, GitOpError> {
    let mut paths = Vec::new();
    for commit in commits {
        paths.extend(git_nul_paths(
            repo_root,
            &[
                "diff-tree",
                "-r",
                "-m",
                "--root",
                "--no-commit-id",
                "--no-renames",
                "--name-only",
                "-z",
                commit,
            ],
        )?);
    }
    paths.sort();
    paths.dedup();
    Ok(paths)
}

/// Returns `true` when `ancestor` is an ancestor of (or equal to) `descendant`.
pub fn is_ancestor(
    repo_root: &RepoRoot,
    ancestor: &str,
    descendant: &str,
) -> Result<bool, GitOpError> {
    let status = git_command(&PathBuf::from(repo_root.as_str()))
        .args(["merge-base", "--is-ancestor", ancestor, descendant])
        .status()
        .map_err(|source| GitOpError::SpawnFailed { source })?;
    Ok(status.success())
}

/// Fast-forwards the current branch in `repo_root` to `target_commit`.
pub fn fast_forward_to(repo_root: &RepoRoot, target_commit: &str) -> Result<(), GitOpError> {
    run_git_checked(
        &PathBuf::from(repo_root.as_str()),
        &["merge", "--ff-only", target_commit],
    )
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CherryPickOutcome {
    Applied,
    Conflict { conflict_paths: Vec<String> },
}

/// Applies `commits` onto `repo_root`'s current branch via `git cherry-pick`.
/// On any merge conflict, records unmerged paths and immediately runs `git cherry-pick --abort`
/// so `repo_root` is never left half-merged.
pub fn cherry_pick_commits(
    repo_root: &RepoRoot,
    commits: &[String],
) -> Result<CherryPickOutcome, GitOpError> {
    if commits.is_empty() {
        return Ok(CherryPickOutcome::Applied);
    }
    let root_path = PathBuf::from(repo_root.as_str());
    let mut cmd = git_command(&root_path);
    cmd.arg("cherry-pick");
    for commit in commits {
        cmd.arg(commit);
    }
    let output = cmd
        .output()
        .map_err(|source| GitOpError::SpawnFailed { source })?;
    if output.status.success() {
        return Ok(CherryPickOutcome::Applied);
    }

    let conflict_paths =
        git_nul_paths(repo_root, &["diff", "--name-only", "--diff-filter=U", "-z"])
            .unwrap_or_default();

    let stopped_midway = git_command(&root_path)
        .args(["rev-parse", "--quiet", "--verify", "CHERRY_PICK_HEAD"])
        .output()
        .map_err(|source| GitOpError::SpawnFailed { source })?
        .status
        .success();
    if stopped_midway {
        let abort = git_command(&root_path)
            .args(["cherry-pick", "--abort"])
            .output()
            .map_err(|source| GitOpError::SpawnFailed { source })?;
        if !abort.status.success() {
            return Err(GitOpError::CommandFailed {
                message: format!(
                    "git cherry-pick --abort failed, '{repo_root}' is left mid cherry-pick: {}",
                    String::from_utf8_lossy(&abort.stderr).trim()
                ),
            });
        }
    }

    if !conflict_paths.is_empty() {
        return Ok(CherryPickOutcome::Conflict { conflict_paths });
    }

    let stderr = String::from_utf8_lossy(&output.stderr);
    let stdout = String::from_utf8_lossy(&output.stdout);
    let combined = format!("{} {}", stderr.trim(), stdout.trim())
        .trim()
        .to_owned();
    if combined.to_ascii_lowercase().contains("conflict") {
        return Ok(CherryPickOutcome::Conflict {
            conflict_paths: Vec::new(),
        });
    }
    Err(GitOpError::CommandFailed {
        message: format!("git cherry-pick failed: {combined}"),
    })
}

/// Aligns a clean node worktree branch to `new_main_head` after its commits have been cherry-picked
/// into main. Returns `Ok(false)` without touching disk if the worktree has uncommitted files.
pub fn sync_clean_worktree_branch(
    wt_root: &RepoRoot,
    wt_branch: &str,
    new_main_head: &str,
) -> Result<bool, GitOpError> {
    if !working_tree_dirty_paths(wt_root)?.is_empty() {
        return Ok(false);
    }
    run_git_checked(
        &PathBuf::from(wt_root.as_str()),
        &["checkout", "-B", wt_branch, new_main_head],
    )?;
    Ok(true)
}

/// Returns `(worktree_branch_name, commits_ahead_of_main_head)` for an active `per_node_worktree`.
pub fn worktree_ahead_status(
    main_root: &RepoRoot,
    wt_root: &RepoRoot,
) -> Result<(Option<String>, usize), GitOpError> {
    let main_head = head_commit_full(main_root)?;
    let wt_head = head_commit_full(wt_root)?;
    let ahead = commits_between(wt_root, main_head.as_str(), wt_head.as_str())?.len();
    let wt_branch = git_stdout(wt_root, &["symbolic-ref", "--short", "HEAD"])
        .ok()
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty());
    Ok((wt_branch, ahead))
}

/// Stages ONLY explicitly verified `files` (`git add -- <files>`) and creates a local commit.
/// NEVER runs `git add -A`, `git add .`, or `git push`.
pub fn commit_verified_files(
    repo_root: &RepoRoot,
    files: &[RelFilePath],
    commit_message: &NonEmptyText,
) -> Result<NonEmptyText, GitOpError> {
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
        return Err(GitOpError::CommandFailed {
            message: format!("{} {}", stderr.trim(), stdout.trim())
                .trim()
                .to_owned(),
        });
    }

    head_commit_full(repo_root)
}
