use std::collections::BTreeMap;
use std::path::Path;
use std::process::Command;

use mellos_core::data::paths::RelFilePath;
use serde::Serialize;
use thiserror::Error;

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum GitHotspotError {
    #[error("failed to execute git log in '{repo_root}': {detail}")]
    GitSpawn { repo_root: String, detail: String },
    #[error("git log exited with status {code}: {stderr}")]
    GitFailed { code: i32, stderr: String },
}

/// Per-file churn extracted from `git log --numstat`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct FileChurn {
    pub rel_path: RelFilePath,
    pub commits_count: u32,
    pub lines_added: u32,
    pub lines_deleted: u32,
}

/// Combined churn x complexity hotspot record aligned with `wire-protocol.md`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct FileHotspot {
    pub rel_path: RelFilePath,
    pub commits_30d: u32,
    pub cyclomatic_approx: u32,
    pub hotspot_score: u64,
}

/// Pure boundary parser for `git log --format=__COMMIT__ --numstat` output.
/// Ignores binary lines (`-\t-\tpath`), reserved control paths (`.git`/`.mellos`), and unparseable paths cleanly.
#[must_use]
pub fn parse_git_numstat_log(stdout: &str) -> Vec<FileChurn> {
    let mut by_path: BTreeMap<RelFilePath, (u32, u32, u32)> = BTreeMap::new();
    let mut seen_in_commit: Vec<RelFilePath> = Vec::new();

    for raw_line in stdout.lines() {
        let line = raw_line.trim();
        if line.is_empty() {
            continue;
        }
        if line == "__COMMIT__" {
            seen_in_commit.clear();
            continue;
        }

        let mut parts = line.splitn(3, '\t');
        let (Some(add_str), Some(del_str), Some(path_str)) =
            (parts.next(), parts.next(), parts.next())
        else {
            continue;
        };

        let normalized_path = normalize_rename_path(path_str);
        let Ok(rel_path) = RelFilePath::parse(&normalized_path) else {
            continue;
        };

        let added = add_str.parse::<u32>().unwrap_or(0);
        let deleted = del_str.parse::<u32>().unwrap_or(0);

        let entry = by_path.entry(rel_path.clone()).or_insert((0, 0, 0));
        if !seen_in_commit.contains(&rel_path) {
            entry.0 = entry.0.saturating_add(1);
            seen_in_commit.push(rel_path);
        }
        entry.1 = entry.1.saturating_add(added);
        entry.2 = entry.2.saturating_add(deleted);
    }

    by_path
        .into_iter()
        .map(
            |(rel_path, (commits_count, lines_added, lines_deleted))| FileChurn {
                rel_path,
                commits_count,
                lines_added,
                lines_deleted,
            },
        )
        .collect()
}

/// Handles git rename notation (`a/{old => new}/file.cpp` or `old.cpp => new.cpp`) by taking the destination path.
fn normalize_rename_path(raw: &str) -> String {
    if let (Some(open), Some(close)) = (raw.find('{'), raw.find('}'))
        && open < close
    {
        let inner = &raw[open + 1..close];
        if let Some((_, dest)) = inner.split_once(" => ") {
            let prefix = &raw[..open];
            let suffix = &raw[close + 1..];
            return format!("{prefix}{dest}{suffix}").replace("//", "/");
        }
    }
    if let Some((_, dest)) = raw.split_once(" => ") {
        return dest.trim().to_owned();
    }
    raw.trim().to_owned()
}

/// Pure churn x complexity hotspot scorer sorted descending by `hotspot_score`, then path.
#[must_use]
pub fn rank_hotspots(
    churn: &[FileChurn],
    cyclomatic_by_file: &BTreeMap<RelFilePath, u32>,
    limit: usize,
) -> Vec<FileHotspot> {
    let mut ranked: Vec<FileHotspot> = churn
        .iter()
        .map(|item| {
            let cyclo = cyclomatic_by_file.get(&item.rel_path).copied().unwrap_or(1);
            let score = u64::from(item.commits_count).saturating_mul(u64::from(cyclo));
            FileHotspot {
                rel_path: item.rel_path.clone(),
                commits_30d: item.commits_count,
                cyclomatic_approx: cyclo,
                hotspot_score: score,
            }
        })
        .collect();

    ranked.sort_by(|a, b| {
        b.hotspot_score
            .cmp(&a.hotspot_score)
            .then_with(|| a.rel_path.cmp(&b.rel_path))
    });
    ranked.truncate(limit);
    ranked
}

/// Executes `git log --since="<days>.days"` in `repo_root` and parses file churn cleanly.
pub fn collect_git_churn(
    repo_root: &Path,
    lookback_days: u32,
) -> Result<Vec<FileChurn>, GitHotspotError> {
    let since_arg = format!("--since={lookback_days}.days");
    let output = Command::new("git")
        .arg("-C")
        .arg(repo_root)
        .arg("log")
        .arg(since_arg)
        .arg("--format=__COMMIT__")
        .arg("--numstat")
        .output()
        .map_err(|err| GitHotspotError::GitSpawn {
            repo_root: repo_root.display().to_string(),
            detail: err.to_string(),
        })?;

    if !output.status.success() {
        return Err(GitHotspotError::GitFailed {
            code: output.status.code().unwrap_or(-1),
            stderr: String::from_utf8_lossy(&output.stderr).trim().to_owned(),
        });
    }

    let stdout = String::from_utf8_lossy(&output.stdout);
    Ok(parse_git_numstat_log(&stdout))
}
