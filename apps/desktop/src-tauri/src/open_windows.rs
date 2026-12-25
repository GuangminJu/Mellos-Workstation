use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use serde::{Deserialize, Serialize};

use crate::daemon_config::resolve_mellos_dir;
use crate::window_launch::NonEmptyId;

const OPEN_WINDOWS_FILE_NAME: &str = "open-windows.json";

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct OpenWindowsRecord {
    workspaces: Vec<NonEmptyId>,
}

#[derive(Debug, Eq, PartialEq)]
pub struct RestorePlan {
    pub to_open: Vec<NonEmptyId>,
    pub had_saved_state: bool,
    pub pruned: Option<OpenWindowsRecord>,
}

#[derive(Deserialize, Serialize)]
struct RawOpenWindowsFile {
    workspaces: Vec<String>,
}

impl OpenWindowsRecord {
    pub fn new(workspaces: impl IntoIterator<Item = NonEmptyId>) -> Self {
        let mut seen = HashSet::new();
        let mut deduped = Vec::new();
        for id in workspaces {
            if seen.insert(id.as_str().to_owned()) {
                deduped.push(id);
            }
        }
        Self {
            workspaces: deduped,
        }
    }

    pub fn workspaces(&self) -> &[NonEmptyId] {
        &self.workspaces
    }

    pub fn parse_json(raw: &str) -> Result<Self, serde_json::Error> {
        let parsed: RawOpenWindowsFile = serde_json::from_str(raw)?;
        let ids = parsed
            .workspaces
            .iter()
            .filter_map(|item| NonEmptyId::parse(item));
        Ok(Self::new(ids))
    }

    pub fn render_json(&self) -> Result<String, serde_json::Error> {
        let payload = RawOpenWindowsFile {
            workspaces: self
                .workspaces
                .iter()
                .map(|id| id.as_str().to_owned())
                .collect(),
        };
        serde_json::to_string_pretty(&payload)
    }

    pub fn with_opened(&self, workspace: &NonEmptyId) -> Self {
        if self.workspaces.iter().any(|existing| existing == workspace) {
            return self.clone();
        }
        let mut next = self.workspaces.clone();
        next.push(workspace.clone());
        Self { workspaces: next }
    }

    pub fn with_closed(&self, workspace: &NonEmptyId) -> Self {
        let next = self
            .workspaces
            .iter()
            .filter(|existing| *existing != workspace)
            .cloned()
            .collect();
        Self { workspaces: next }
    }
}

/// Decides which project windows to reopen when the desktop shell starts without an explicit
/// `--workspace` target.
///
/// - When an `open-windows.json` record exists, only the previously-open workspaces that still
///   exist in the daemon are reopened; closed projects stay closed.
/// - When no record exists yet (first run after upgrade), workspaces with currently-running units
///   (`active_fallback`) are reopened automatically so active projects are never dropped; if none
///   are running and only one workspace exists, that single workspace opens; otherwise the launcher
///   shows its project picker.
pub fn select_restore_targets(
    saved: Option<&OpenWindowsRecord>,
    available: &[NonEmptyId],
    active_fallback: &[NonEmptyId],
) -> RestorePlan {
    let available_set: HashSet<&str> = available.iter().map(NonEmptyId::as_str).collect();
    match saved {
        Some(record) => {
            let to_open: Vec<NonEmptyId> = record
                .workspaces()
                .iter()
                .filter(|id| available_set.contains(id.as_str()))
                .cloned()
                .collect();
            // Never prune the saved set when the daemon reports zero workspaces (e.g. startup race).
            let pruned = if !available.is_empty() && to_open.len() != record.workspaces().len() {
                Some(OpenWindowsRecord::new(to_open.clone()))
            } else {
                None
            };
            RestorePlan {
                to_open,
                had_saved_state: true,
                pruned,
            }
        }
        None => {
            let active: Vec<NonEmptyId> = OpenWindowsRecord::new(
                active_fallback
                    .iter()
                    .filter(|id| available_set.contains(id.as_str()))
                    .cloned(),
            )
            .workspaces()
            .to_vec();
            let to_open = if !active.is_empty() {
                active
            } else if available.len() == 1 {
                vec![available[0].clone()]
            } else {
                Vec::new()
            };
            RestorePlan {
                to_open,
                had_saved_state: false,
                pruned: None,
            }
        }
    }
}

pub struct OpenWindowStore {
    path: Option<PathBuf>,
    state: Mutex<Option<OpenWindowsRecord>>,
}

impl OpenWindowStore {
    pub fn load_default() -> Self {
        let path = resolve_mellos_dir()
            .ok()
            .map(|dir| dir.join(OPEN_WINDOWS_FILE_NAME));
        Self::load_at(path)
    }

    pub fn load_at(path: Option<PathBuf>) -> Self {
        let loaded = path
            .as_deref()
            .and_then(|file| fs::read_to_string(file).ok())
            .and_then(|raw| OpenWindowsRecord::parse_json(&raw).ok());
        Self {
            path,
            state: Mutex::new(loaded),
        }
    }

    pub fn record_opened(&self, workspace: &NonEmptyId) {
        let snapshot = {
            let mut guard = self
                .state
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let next = match guard.as_ref() {
                Some(existing) => existing.with_opened(workspace),
                None => OpenWindowsRecord::new([workspace.clone()]),
            };
            *guard = Some(next.clone());
            next
        };
        self.write_snapshot(&snapshot);
    }

    pub fn record_closed(&self, workspace: &NonEmptyId) {
        let snapshot = {
            let mut guard = self
                .state
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let next = match guard.as_ref() {
                Some(existing) => existing.with_closed(workspace),
                None => OpenWindowsRecord::default(),
            };
            *guard = Some(next.clone());
            next
        };
        self.write_snapshot(&snapshot);
    }

    pub fn plan_restore(
        &self,
        available: &[NonEmptyId],
        active_fallback: &[NonEmptyId],
    ) -> RestorePlan {
        let plan = {
            let mut guard = self
                .state
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let plan = select_restore_targets(guard.as_ref(), available, active_fallback);
            if let Some(pruned) = &plan.pruned {
                *guard = Some(pruned.clone());
            }
            plan
        };
        if let Some(pruned) = &plan.pruned {
            self.write_snapshot(pruned);
        }
        plan
    }

    fn write_snapshot(&self, snapshot: &OpenWindowsRecord) {
        let Some(path) = self.path.as_deref() else {
            return;
        };
        let Ok(json) = snapshot.render_json() else {
            return;
        };
        let _ = write_file_atomically(path, json.as_bytes());
    }
}

fn write_file_atomically(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let tmp_name = format!(
        "{}.tmp.{}",
        path.file_name()
            .and_then(|name| name.to_str())
            .unwrap_or(OPEN_WINDOWS_FILE_NAME),
        std::process::id()
    );
    let tmp_path = path.with_file_name(tmp_name);
    fs::write(&tmp_path, bytes)?;
    if fs::rename(&tmp_path, path).is_err() {
        // On Windows, rename does not overwrite an existing destination file.
        let _ = fs::remove_file(path);
        fs::rename(&tmp_path, path)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn id(raw: &str) -> NonEmptyId {
        NonEmptyId::parse(raw).expect("valid id")
    }

    #[test]
    fn record_round_trips_json_and_deduplicates_preserving_order() {
        let raw = r#"{"workspaces":["ws_b","ws_a","ws_b","","   "]}"#;
        let parsed = OpenWindowsRecord::parse_json(raw).expect("valid json");
        assert_eq!(parsed.workspaces(), &[id("ws_b"), id("ws_a")]);

        let rendered = parsed.render_json().expect("render json");
        assert_eq!(
            OpenWindowsRecord::parse_json(&rendered).expect("re-parse"),
            parsed
        );
    }

    #[test]
    fn opening_and_closing_only_changes_targeted_workspace() {
        let initial = OpenWindowsRecord::new([id("ws_a"), id("ws_b")]);
        let added = initial.with_opened(&id("ws_c")).with_opened(&id("ws_a"));
        assert_eq!(added.workspaces(), &[id("ws_a"), id("ws_b"), id("ws_c")]);

        let closed = added.with_closed(&id("ws_b"));
        assert_eq!(closed.workspaces(), &[id("ws_a"), id("ws_c")]);
    }

    #[test]
    fn restore_opens_only_previously_open_workspaces_and_prunes_missing_ones() {
        let saved = OpenWindowsRecord::new([id("ws_b"), id("ws_gone"), id("ws_a")]);
        let available = vec![id("ws_a"), id("ws_b"), id("ws_c"), id("ws_d")];
        let active = vec![id("ws_a"), id("ws_b"), id("ws_c"), id("ws_d")];

        let plan = select_restore_targets(Some(&saved), &available, &active);
        assert!(plan.had_saved_state);
        assert_eq!(plan.to_open, vec![id("ws_b"), id("ws_a")]);
        assert_eq!(
            plan.pruned,
            Some(OpenWindowsRecord::new([id("ws_b"), id("ws_a")]))
        );
    }

    #[test]
    fn restore_respects_explicitly_closed_all_windows() {
        let saved = OpenWindowsRecord::default();
        let available = vec![id("ws_a"), id("ws_b")];

        let plan = select_restore_targets(Some(&saved), &available, &available);
        assert!(plan.had_saved_state);
        assert!(plan.to_open.is_empty());
        assert_eq!(plan.pruned, None);
    }

    #[test]
    fn restore_never_prunes_saved_windows_when_daemon_reports_empty_list() {
        let saved = OpenWindowsRecord::new([id("ws_a")]);
        let plan = select_restore_targets(Some(&saved), &[], &[]);
        assert!(plan.had_saved_state);
        assert!(plan.to_open.is_empty());
        assert_eq!(plan.pruned, None);
    }

    #[test]
    fn first_run_without_saved_state_opens_active_workspaces_or_single_fallback() {
        let active_subset = select_restore_targets(
            None,
            &[id("ws_a"), id("ws_dormant"), id("ws_b")],
            &[id("ws_a"), id("ws_b")],
        );
        assert!(!active_subset.had_saved_state);
        assert_eq!(active_subset.to_open, vec![id("ws_a"), id("ws_b")]);

        let single = select_restore_targets(None, &[id("ws_only")], &[]);
        assert!(!single.had_saved_state);
        assert_eq!(single.to_open, vec![id("ws_only")]);

        let multiple_dormant =
            select_restore_targets(None, &[id("ws_a"), id("ws_b"), id("ws_c")], &[]);
        assert!(!multiple_dormant.had_saved_state);
        assert!(multiple_dormant.to_open.is_empty());
    }
}
