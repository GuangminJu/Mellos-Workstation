use std::collections::HashSet;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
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
        let mut guard = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let next = match guard.as_ref() {
            Some(existing) => existing.with_opened(workspace),
            None => OpenWindowsRecord::new([workspace.clone()]),
        };
        let snapshot = guard.insert(next);
        self.write_snapshot(snapshot);
    }

    pub fn record_closed(&self, workspace: &NonEmptyId) {
        let mut guard = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let next = match guard.as_ref() {
            Some(existing) => existing.with_closed(workspace),
            None => OpenWindowsRecord::default(),
        };
        let snapshot = guard.insert(next);
        self.write_snapshot(snapshot);
    }

    pub fn plan_restore(
        &self,
        available: &[NonEmptyId],
        active_fallback: &[NonEmptyId],
    ) -> RestorePlan {
        let mut guard = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let plan = select_restore_targets(guard.as_ref(), available, active_fallback);
        if let Some(pruned) = &plan.pruned {
            *guard = Some(pruned.clone());
            self.write_snapshot(pruned);
        }
        plan
    }

    fn write_snapshot(&self, snapshot: &OpenWindowsRecord) {
        let Some(path) = self.path.as_deref() else {
            return;
        };
        let json = match snapshot.render_json() {
            Ok(json) => json,
            Err(err) => {
                eprintln!(
                    "[open-windows] failed to serialize snapshot for {}: {err}",
                    path.display()
                );
                return;
            }
        };
        if let Err(err) = write_file_atomically(path, json.as_bytes()) {
            eprintln!(
                "[open-windows] failed to persist snapshot to {}: {err}",
                path.display()
            );
        }
    }
}

static TEMP_FILE_COUNTER: AtomicU64 = AtomicU64::new(0);

#[cfg(windows)]
fn is_transient_windows_rename_error(err: &std::io::Error) -> bool {
    const ERROR_ACCESS_DENIED: i32 = 5;
    const ERROR_SHARING_VIOLATION: i32 = 32;
    const ERROR_LOCK_VIOLATION: i32 = 33;
    matches!(
        err.raw_os_error(),
        Some(ERROR_ACCESS_DENIED | ERROR_SHARING_VIOLATION | ERROR_LOCK_VIOLATION)
    ) || err.kind() == std::io::ErrorKind::PermissionDenied
}

fn rename_replacing(tmp_path: &Path, path: &Path) -> std::io::Result<()> {
    #[cfg(windows)]
    {
        const MAX_ATTEMPTS: usize = 5;
        const RETRY_DELAY_MS: u64 = 15;
        for attempt in 0..MAX_ATTEMPTS {
            match fs::rename(tmp_path, path) {
                Ok(()) => return Ok(()),
                Err(err)
                    if attempt + 1 < MAX_ATTEMPTS && is_transient_windows_rename_error(&err) =>
                {
                    std::thread::sleep(std::time::Duration::from_millis(
                        RETRY_DELAY_MS * (attempt as u64 + 1),
                    ));
                }
                Err(err) => return Err(err),
            }
        }
        unreachable!("rename retry loop always returns on the final attempt")
    }
    #[cfg(not(windows))]
    {
        fs::rename(tmp_path, path)
    }
}

fn write_file_atomically(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent)?;
        }
    }
    let seq = TEMP_FILE_COUNTER.fetch_add(1, Ordering::Relaxed);
    let tmp_name = format!(
        "{}.tmp.{}.{seq}",
        path.file_name()
            .and_then(|name| name.to_str())
            .unwrap_or(OPEN_WINDOWS_FILE_NAME),
        std::process::id()
    );
    let tmp_path = path.with_file_name(tmp_name);
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&tmp_path)?;
    if let Err(err) = file.write_all(bytes).and_then(|()| file.flush()) {
        drop(file);
        let _ = fs::remove_file(&tmp_path);
        return Err(err);
    }
    drop(file);
    if let Err(err) = rename_replacing(&tmp_path, path) {
        let _ = fs::remove_file(&tmp_path);
        return Err(err);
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

    struct TestDir {
        path: PathBuf,
    }

    impl TestDir {
        fn new(label: &str) -> Self {
            static TEST_DIR_COUNTER: AtomicU64 = AtomicU64::new(0);
            let seq = TEST_DIR_COUNTER.fetch_add(1, Ordering::Relaxed);
            let path = std::env::temp_dir().join(format!(
                "mellos-open-windows-test-{label}-{}-{seq}",
                std::process::id()
            ));
            fs::create_dir_all(&path).expect("create test dir");
            Self { path }
        }

        fn file_path(&self) -> PathBuf {
            self.path.join(OPEN_WINDOWS_FILE_NAME)
        }

        fn temp_files(&self) -> Vec<PathBuf> {
            fs::read_dir(&self.path)
                .expect("read test dir")
                .filter_map(|entry| entry.ok().map(|e| e.path()))
                .filter(|path| {
                    path.file_name()
                        .and_then(|name| name.to_str())
                        .is_some_and(|name| name.contains(".tmp."))
                })
                .collect()
        }
    }

    impl Drop for TestDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.path);
        }
    }

    #[test]
    fn store_round_trips_open_close_and_pruned_restore_on_disk() {
        let dir = TestDir::new("roundtrip");
        let path = dir.file_path();

        let store = OpenWindowStore::load_at(Some(path.clone()));
        store.record_opened(&id("ws_a"));
        store.record_opened(&id("ws_b"));
        store.record_opened(&id("ws_gone"));
        store.record_closed(&id("ws_a"));

        let reloaded = OpenWindowStore::load_at(Some(path.clone()));
        let plan = reloaded.plan_restore(&[id("ws_b"), id("ws_c")], &[]);
        assert!(plan.had_saved_state);
        assert_eq!(plan.to_open, vec![id("ws_b")]);
        assert_eq!(plan.pruned, Some(OpenWindowsRecord::new([id("ws_b")])));

        let raw = fs::read_to_string(&path).expect("read persisted snapshot");
        let on_disk = OpenWindowsRecord::parse_json(&raw).expect("parse persisted snapshot");
        assert_eq!(on_disk, OpenWindowsRecord::new([id("ws_b")]));
        assert!(dir.temp_files().is_empty());
    }

    #[test]
    fn concurrent_updates_keep_disk_snapshot_consistent_and_leave_no_temp_files() {
        use std::sync::{Arc, Barrier};
        use std::thread;

        let dir = TestDir::new("concurrent");
        let path = dir.file_path();
        let store = Arc::new(OpenWindowStore::load_at(Some(path.clone())));

        let thread_count = 8;
        let iterations = 25;
        let barrier = Arc::new(Barrier::new(thread_count));
        let mut handles = Vec::with_capacity(thread_count);

        for t in 0..thread_count {
            let store = Arc::clone(&store);
            let barrier = Arc::clone(&barrier);
            handles.push(thread::spawn(move || {
                barrier.wait();
                let keep = id(&format!("ws_keep_{t}"));
                store.record_opened(&keep);
                for i in 0..iterations {
                    let transient = id(&format!("ws_tmp_{t}_{i}"));
                    store.record_opened(&transient);
                    store.record_closed(&transient);
                }
            }));
        }

        for handle in handles {
            handle.join().expect("worker thread panicked");
        }

        let raw = fs::read_to_string(&path).expect("read concurrent snapshot");
        let on_disk =
            OpenWindowsRecord::parse_json(&raw).expect("disk snapshot must be valid JSON");
        let in_memory = store
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
            .expect("in-memory state should be populated");

        assert_eq!(
            on_disk, in_memory,
            "final disk snapshot must match final in-memory state"
        );
        assert_eq!(on_disk.workspaces().len(), thread_count);
        for t in 0..thread_count {
            assert!(on_disk.workspaces().contains(&id(&format!("ws_keep_{t}"))));
        }
        assert!(
            dir.temp_files().is_empty(),
            "no leftover temp files should remain after concurrent writes"
        );
    }

    #[test]
    fn failed_rename_cleans_up_temp_file_and_preserves_target() {
        let dir = TestDir::new("rename-fail");
        // Make the destination path a directory so creating and writing the temp file succeeds
        // while `fs::rename(&tmp_path, &target)` fails.
        let target_dir = dir.file_path();
        fs::create_dir(&target_dir).expect("create blocking directory");
        let sentinel = target_dir.join("sentinel.txt");
        fs::write(&sentinel, b"keep").expect("write sentinel");

        let err = write_file_atomically(&target_dir, br#"{"workspaces":["ws_a"]}"#)
            .expect_err("renaming a file over a directory must fail");
        assert!(err.raw_os_error().is_some() || err.kind() != std::io::ErrorKind::Other);
        assert!(target_dir.is_dir(), "target directory must remain intact");
        assert_eq!(fs::read(&sentinel).expect("read sentinel"), b"keep");
        assert!(
            dir.temp_files().is_empty(),
            "failed rename must clean up its temporary file"
        );
    }

    #[cfg(unix)]
    #[test]
    fn failed_write_preserves_existing_snapshot_when_dir_is_read_only() {
        use std::os::unix::fs::PermissionsExt;

        let dir = TestDir::new("readonly");
        let path = dir.file_path();
        let store = OpenWindowStore::load_at(Some(path.clone()));
        store.record_opened(&id("ws_preserved"));

        let original_bytes = fs::read(&path).expect("read initial snapshot");
        fs::set_permissions(&dir.path, fs::Permissions::from_mode(0o555))
            .expect("mark directory read-only");

        let write_result = write_file_atomically(&path, br#"{"workspaces":["ws_overwrite"]}"#);

        // Restore write permissions before assertions so Drop can always clean up.
        let _ = fs::set_permissions(&dir.path, fs::Permissions::from_mode(0o755));

        // If running as root, chmod 0o555 does not block writes; only assert error when non-root.
        if write_result.is_err() {
            assert_eq!(
                fs::read(&path).expect("existing snapshot must remain readable"),
                original_bytes
            );
            assert!(dir.temp_files().is_empty());
        }
    }

    #[test]
    fn recovers_from_poisoned_mutex_and_persists_update() {
        use std::sync::Arc;
        use std::thread;

        let dir = TestDir::new("poison");
        let path = dir.file_path();
        let store = Arc::new(OpenWindowStore::load_at(Some(path.clone())));
        store.record_opened(&id("ws_initial"));

        let poisoned_store = Arc::clone(&store);
        let _ = thread::spawn(move || {
            let _guard = poisoned_store.state.lock().expect("lock state");
            panic!("intentional panic to poison mutex");
        })
        .join();

        assert!(store.state.is_poisoned());

        store.record_opened(&id("ws_after_poison"));
        let raw = fs::read_to_string(&path).expect("read snapshot after poison recovery");
        let on_disk = OpenWindowsRecord::parse_json(&raw).expect("valid json");
        assert_eq!(
            on_disk,
            OpenWindowsRecord::new([id("ws_initial"), id("ws_after_poison")])
        );
        assert!(dir.temp_files().is_empty());
    }
}
