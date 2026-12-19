use std::collections::{BTreeMap, VecDeque};
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Instant;

use mellos_core::data::node::NodeId;
use mellos_core::data::paths::{RelFilePath, RepoRoot};
use mellos_core::data::text::NonEmptyText;
use mellos_core::data::timestamp::TimestampMs;
use mellos_core::data::tree::TreeTopology;
use mellos_core::rules::build_attribution::{
    AttributedDiagnostic, BuildDiagnostic, DiagnosticSeverity, attribute_build_errors,
};
use mellos_metrics::lang_plugins::{parse_cargo_clippy_json, parse_ruff_json};
use mellos_store::db::StoreConnection;
use mellos_store::metrics_repo::{BuildRunKind, BuildRunRecord, BuildRunStatus, MetricsRepository};
use mellos_store::workspaces::WorkspaceId;
use serde::Serialize;
use tokio::process::Command;
use tokio::sync::watch;

use crate::api_error::{ApiError, ApiErrorCode};
use crate::dto::AttributedDiagnosticDto;
use crate::events::{EventHub, ServerEvent};
use crate::id_gen::{generate_prefixed_id, now_timestamp_ms};

#[derive(Debug, Clone, Serialize)]
pub struct BuildSubmissionResponse {
    pub run_id: String,
    pub status: &'static str,
    pub coalesced: bool,
    pub queue_position: usize,
}

#[derive(Debug, Clone, Serialize)]
pub struct BuildRunStatusDto {
    pub run_id: String,
    pub kind: BuildRunKind,
    pub requested_by_node: NodeId,
    pub status: BuildRunStatus,
    pub exit_code: Option<i32>,
    pub duration_ms: Option<u64>,
    pub diagnostics: Vec<AttributedDiagnosticDto>,
    pub self_error_count: u32,
    pub cross_node_error_count: u32,
    pub started_at: TimestampMs,
    pub finished_at: Option<TimestampMs>,
}

#[derive(Debug, Clone)]
pub struct BuildJobSpec {
    pub workspace_id: WorkspaceId,
    pub repo_root: RepoRoot,
    pub branch: NonEmptyText,
    pub requested_by_node: NodeId,
    pub kind: BuildRunKind,
    pub command: NonEmptyText,
    pub singleflight: bool,
    pub tree: TreeTopology,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct SingleflightKey {
    workspace_id: WorkspaceId,
    kind: BuildRunKind,
    command: String,
}

#[derive(Debug)]
struct QueuedBuild {
    run_id: String,
    key: SingleflightKey,
    spec: BuildJobSpec,
}

#[derive(Debug)]
struct WorkspaceBuildQueue {
    running: Option<(String, SingleflightKey)>,
    pending: VecDeque<QueuedBuild>,
}

#[derive(Debug, Default)]
struct BuildRunnerState {
    queues: BTreeMap<WorkspaceId, WorkspaceBuildQueue>,
    runs: BTreeMap<String, BuildRunState>,
}

#[derive(Debug, Clone)]
struct BuildRunState {
    workspace_id: WorkspaceId,
    dto: BuildRunStatusDto,
    done_tx: watch::Sender<bool>,
    done_rx: watch::Receiver<bool>,
}

/// Per-workspace serialized singleflight build/test runner with error attribution & SQLite persistence.
#[derive(Debug, Clone)]
pub struct BuildRunner {
    state: Arc<Mutex<BuildRunnerState>>,
    events: Arc<EventHub>,
    store: Arc<Mutex<StoreConnection>>,
}

impl BuildRunner {
    #[must_use]
    pub fn new(events: Arc<EventHub>, store: Arc<Mutex<StoreConnection>>) -> Self {
        Self {
            state: Arc::new(Mutex::new(BuildRunnerState::default())),
            events,
            store,
        }
    }

    /// Enqueues or coalesces a build/test invocation for `spec.workspace_id`.
    #[must_use]
    pub fn submit(&self, spec: BuildJobSpec) -> BuildSubmissionResponse {
        let key = SingleflightKey {
            workspace_id: spec.workspace_id.clone(),
            kind: spec.kind,
            command: spec.command.as_str().to_owned(),
        };

        let ws_id = spec.workspace_id.clone();
        let (resp, first_job) = self.enqueue_or_coalesce(spec, key);
        if !resp.coalesced {
            let _ = self.events.publish(
                ws_id,
                ServerEvent::BuildOutput {
                    run_id: resp.run_id.clone(),
                    status: resp.status,
                    chunk: None,
                    diagnostics: Vec::new(),
                },
            );
        }

        if let Some(job) = first_job {
            let runner = self.clone();
            tokio::spawn(async move {
                runner.run_worker_loop(job).await;
            });
        }

        resp
    }

    fn enqueue_or_coalesce(
        &self,
        spec: BuildJobSpec,
        key: SingleflightKey,
    ) -> (BuildSubmissionResponse, Option<QueuedBuild>) {
        let mut guard = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let queue = guard
            .queues
            .entry(spec.workspace_id.clone())
            .or_insert_with(|| WorkspaceBuildQueue {
                running: None,
                pending: VecDeque::new(),
            });

        if spec.singleflight {
            if let Some((active_id, active_key)) = &queue.running
                && active_key == &key
            {
                return (
                    BuildSubmissionResponse {
                        run_id: active_id.clone(),
                        status: "running",
                        coalesced: true,
                        queue_position: 0,
                    },
                    None,
                );
            }
            if let Some((pos, queued)) = queue
                .pending
                .iter()
                .enumerate()
                .find(|(_, item)| item.key == key)
            {
                return (
                    BuildSubmissionResponse {
                        run_id: queued.run_id.clone(),
                        status: "queued",
                        coalesced: true,
                        queue_position: pos + 1,
                    },
                    None,
                );
            }
        }

        let run_id = generate_prefixed_id("bld");
        let now = now_timestamp_ms();
        let is_busy = queue.running.is_some();
        let initial_status = if is_busy {
            BuildRunStatus::Queued
        } else {
            BuildRunStatus::Running
        };
        let queue_position = if is_busy { queue.pending.len() + 1 } else { 0 };

        let ws_id_for_state = spec.workspace_id.clone();
        let (done_tx, done_rx) = watch::channel(false);
        let job = QueuedBuild {
            run_id: run_id.clone(),
            key: key.clone(),
            spec: spec.clone(),
        };
        let immediate = if is_busy {
            queue.pending.push_back(job);
            None
        } else {
            queue.running = Some((run_id.clone(), key));
            Some(job)
        };

        guard.runs.insert(
            run_id.clone(),
            BuildRunState {
                workspace_id: ws_id_for_state,
                dto: BuildRunStatusDto {
                    run_id: run_id.clone(),
                    kind: spec.kind,
                    requested_by_node: spec.requested_by_node,
                    status: initial_status,
                    exit_code: None,
                    duration_ms: None,
                    diagnostics: Vec::new(),
                    self_error_count: 0,
                    cross_node_error_count: 0,
                    started_at: now,
                    finished_at: None,
                },
                done_tx,
                done_rx,
            },
        );

        (
            BuildSubmissionResponse {
                run_id,
                status: initial_status.as_str(),
                coalesced: false,
                queue_position,
            },
            immediate,
        )
    }

    /// Retrieves a build run's status from in-memory cache or persisted SQLite history.
    pub fn get_run(
        &self,
        workspace_id: &WorkspaceId,
        run_id: &str,
    ) -> Result<BuildRunStatusDto, ApiError> {
        {
            let guard = self
                .state
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if let Some(entry) = guard.runs.get(run_id)
                && entry.workspace_id == *workspace_id
            {
                return Ok(entry.dto.clone());
            }
        }

        let conn = self
            .store
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let runs = MetricsRepository::new(conn.conn()).list_build_runs(workspace_id)?;
        let found = runs.into_iter().find(|r| r.id.as_str() == run_id);
        let Some(rec) = found else {
            return Err(ApiError::not_found(
                ApiErrorCode::InvalidRequest,
                format!("build run '{run_id}' not found"),
            ));
        };

        Ok(BuildRunStatusDto {
            run_id: rec.id.as_str().to_owned(),
            kind: rec.kind,
            requested_by_node: rec.requested_by_node,
            status: rec.status,
            exit_code: rec.exit_code,
            duration_ms: rec.duration_ms,
            diagnostics: rec
                .diagnostics
                .iter()
                .map(AttributedDiagnosticDto::from)
                .collect(),
            self_error_count: rec.self_error_count,
            cross_node_error_count: rec.cross_node_error_count
                + rec.contract_breakage_count
                + rec.sandbox_leak_count,
            started_at: rec.started_at,
            finished_at: rec.finished_at,
        })
    }

    /// Awaits completion of an active or queued build run (watch-channel based: immune to lost wakeups).
    pub async fn wait_for_run(
        &self,
        workspace_id: &WorkspaceId,
        run_id: &str,
    ) -> Result<BuildRunStatusDto, ApiError> {
        let mut maybe_rx = {
            let guard = self
                .state
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            match guard.runs.get(run_id) {
                Some(entry) if entry.workspace_id == *workspace_id => {
                    if !matches!(
                        entry.dto.status,
                        BuildRunStatus::Queued | BuildRunStatus::Running
                    ) {
                        return Ok(entry.dto.clone());
                    }
                    Some(entry.done_rx.clone())
                }
                _ => None,
            }
        };

        if let Some(rx) = maybe_rx.as_mut() {
            let _ = rx.wait_for(|done| *done).await;
        }
        self.get_run(workspace_id, run_id)
    }

    async fn run_worker_loop(&self, mut current: QueuedBuild) {
        loop {
            self.execute_single_job(&current).await;

            let next_job = {
                let mut guard = self
                    .state
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                let Some(queue) = guard.queues.get_mut(&current.spec.workspace_id) else {
                    break;
                };
                if let Some(next) = queue.pending.pop_front() {
                    queue.running = Some((next.run_id.clone(), next.key.clone()));
                    if let Some(entry) = guard.runs.get_mut(&next.run_id) {
                        entry.dto.status = BuildRunStatus::Running;
                        entry.dto.started_at = now_timestamp_ms();
                    }
                    Some(next)
                } else {
                    queue.running = None;
                    None
                }
            };

            match next_job {
                Some(job) => current = job,
                None => break,
            }
        }
    }

    async fn execute_single_job(&self, job: &QueuedBuild) {
        let start_wall = now_timestamp_ms();
        let start_inst = Instant::now();
        let root_path = Path::new(job.spec.repo_root.as_str());

        let (exit_code, combined_output) =
            run_shell_command(root_path, job.spec.command.as_str()).await;
        let duration_ms = u64::try_from(start_inst.elapsed().as_millis()).unwrap_or(u64::MAX);
        let finished_at = now_timestamp_ms();

        let raw_diags = parse_build_diagnostics(&combined_output, root_path);
        let report =
            attribute_build_errors(&job.spec.tree, &job.spec.requested_by_node, &raw_diags);
        let mut all_attributed: Vec<AttributedDiagnostic> = Vec::new();
        all_attributed.extend(report.self_errors.clone());
        all_attributed.extend(report.contract_breakages.clone());
        all_attributed.extend(report.cross_node_breakages.clone());
        all_attributed.extend(report.sandbox_leaks.clone());

        let self_error_count = u32::try_from(report.self_errors.len()).unwrap_or(u32::MAX);
        let contract_breakage_count =
            u32::try_from(report.contract_breakages.len()).unwrap_or(u32::MAX);
        let cross_node_error_count =
            u32::try_from(report.cross_node_breakages.len()).unwrap_or(u32::MAX);
        let sandbox_leak_count = u32::try_from(report.sandbox_leaks.len()).unwrap_or(u32::MAX);

        let status = if exit_code == Some(0) {
            BuildRunStatus::Passed
        } else {
            BuildRunStatus::Failed
        };

        let dto_diags: Vec<AttributedDiagnosticDto> = all_attributed
            .iter()
            .map(AttributedDiagnosticDto::from)
            .collect();

        let record = BuildRunRecord {
            id: NonEmptyText::parse(&job.run_id).expect("run_id is non-empty"),
            workspace_id: job.spec.workspace_id.clone(),
            branch: job.spec.branch.clone(),
            requested_by_node: job.spec.requested_by_node.clone(),
            kind: job.spec.kind,
            command: job.spec.command.clone(),
            status,
            exit_code,
            duration_ms: Some(duration_ms),
            self_error_count,
            contract_breakage_count,
            cross_node_error_count,
            sandbox_leak_count,
            diagnostics: all_attributed,
            started_at: start_wall,
            finished_at: Some(finished_at),
        };

        let stored = {
            let conn = self
                .store
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            MetricsRepository::new(conn.conn()).insert_build_run(&record)
        };
        if let Err(err) = stored {
            eprintln!("mellosd: build run {} not recorded: {err}", job.run_id);
        }

        let done_tx_to_signal = {
            let mut guard = self
                .state
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if let Some(entry) = guard.runs.get_mut(&job.run_id) {
                entry.dto.status = status;
                entry.dto.exit_code = exit_code;
                entry.dto.duration_ms = Some(duration_ms);
                entry.dto.diagnostics.clone_from(&dto_diags);
                entry.dto.self_error_count = self_error_count;
                entry.dto.cross_node_error_count =
                    cross_node_error_count + contract_breakage_count + sandbox_leak_count;
                entry.dto.finished_at = Some(finished_at);
                Some(entry.done_tx.clone())
            } else {
                None
            }
        };

        let chunk = if combined_output.is_empty() {
            None
        } else {
            let bounded: String = combined_output.chars().take(4_096).collect();
            Some(bounded)
        };
        let _ = self.events.publish(
            job.spec.workspace_id.clone(),
            ServerEvent::BuildOutput {
                run_id: job.run_id.clone(),
                status: status.as_str(),
                chunk,
                diagnostics: dto_diags,
            },
        );

        if let Some(done_tx) = done_tx_to_signal {
            let _ = done_tx.send_replace(true);
        }
    }
}

async fn run_shell_command(cwd: &Path, command_str: &str) -> (Option<i32>, String) {
    let mut cmd = if cfg!(windows) {
        let mut c = Command::new("cmd");
        c.args(["/C", command_str]);
        #[cfg(windows)]
        {
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            c.creation_flags(CREATE_NO_WINDOW);
        }
        c
    } else {
        let mut c = Command::new("sh");
        c.args(["-c", command_str]);
        c
    };
    cmd.current_dir(cwd);

    match cmd.output().await {
        Ok(output) => {
            let combined = format!(
                "{}\n{}",
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr)
            );
            (output.status.code(), combined.trim().to_owned())
        }
        Err(err) => (Some(-1), format!("failed to spawn build command: {err}")),
    }
}

/// Parses compiler/test diagnostics from Cargo JSON, Ruff JSON, TypeScript, MSVC C++, and Clang/GCC formats.
#[must_use]
pub fn parse_build_diagnostics(output: &str, repo_root: &Path) -> Vec<BuildDiagnostic> {
    let mut diags = parse_cargo_clippy_json(output);
    if !diags.is_empty() {
        return diags;
    }

    diags = parse_ruff_json(repo_root, output);
    if !diags.is_empty() {
        return diags;
    }

    for raw_line in output.lines() {
        let line = raw_line.trim();
        if let Some(parsed) = parse_msvc_or_colon_diagnostic(line, repo_root) {
            diags.push(parsed);
        }
    }
    diags
}

fn parse_msvc_or_colon_diagnostic(line: &str, repo_root: &Path) -> Option<BuildDiagnostic> {
    // MSVC format: `Source/Rendering/Shader.cpp(42,10): error C2065: undeclared identifier`
    if let Some(open) = line.find('(')
        && let Some(close_rel) = line[open..].find("):")
    {
        let close = open + close_rel;
        let path_part = normalize_diag_path(&line[..open], repo_root)?;
        let coords = &line[open + 1..close];
        let rest = line[close + 2..].trim();
        let (severity, msg) = extract_severity_and_msg(rest)?;
        let mut parts = coords.split(',');
        let line_no = parts.next().and_then(|s| s.trim().parse::<u32>().ok());
        let col_no = parts.next().and_then(|s| s.trim().parse::<u32>().ok());
        return Some(BuildDiagnostic {
            file: path_part,
            line: line_no,
            column: col_no,
            severity,
            message: NonEmptyText::parse(msg).ok()?,
        });
    }

    // Clang / GCC / Rustc colon format: `Source/GameCore/Combat.cpp:12:5: error: invalid operand`
    let (severity, split_idx) = if let Some(idx) = line.find(": error:") {
        (DiagnosticSeverity::Error, idx)
    } else if let Some(idx) = line.find(": fatal error:") {
        (DiagnosticSeverity::Error, idx)
    } else {
        let idx = line.find(": warning:")?;
        (DiagnosticSeverity::Warning, idx)
    };

    let loc = &line[..split_idx];
    let msg = line[split_idx + 2..].trim();
    let (path_raw, line_no, col_no) = split_colon_location(loc)?;
    let file = normalize_diag_path(path_raw, repo_root)?;
    Some(BuildDiagnostic {
        file,
        line: line_no,
        column: col_no,
        severity,
        message: NonEmptyText::parse(msg).ok()?,
    })
}

fn extract_severity_and_msg(rest: &str) -> Option<(DiagnosticSeverity, &str)> {
    let lower = rest.to_ascii_lowercase();
    if lower.starts_with("error") || lower.starts_with("fatal error") {
        Some((DiagnosticSeverity::Error, rest))
    } else if lower.starts_with("warning") {
        Some((DiagnosticSeverity::Warning, rest))
    } else {
        None
    }
}

fn split_colon_location(loc: &str) -> Option<(&str, Option<u32>, Option<u32>)> {
    let mut parts = loc.rsplitn(3, ':');
    let last = parts.next()?;
    let second = parts.next()?;
    if let (Ok(col), Ok(line_no), Some(path)) = (
        last.trim().parse::<u32>(),
        second.trim().parse::<u32>(),
        parts.next(),
    ) {
        return Some((path.trim(), Some(line_no), Some(col)));
    }
    if let Ok(line_no) = last.trim().parse::<u32>() {
        let path = &loc[..loc.len() - last.len() - 1];
        return Some((path.trim(), Some(line_no), None));
    }
    None
}

fn normalize_diag_path(raw: &str, repo_root: &Path) -> Option<RelFilePath> {
    let trimmed = raw.trim().trim_matches('"');
    if trimmed.is_empty() {
        return None;
    }
    let normalized = trimmed.replace('\\', "/");
    let root_norm = repo_root.to_string_lossy().replace('\\', "/");
    let rel_candidate = normalized
        .strip_prefix(&format!("{root_norm}/"))
        .or_else(|| {
            let lower_n = normalized.to_ascii_lowercase();
            let lower_r = format!("{}/", root_norm.to_ascii_lowercase());
            if lower_n.starts_with(&lower_r) {
                Some(&normalized[lower_r.len()..])
            } else {
                None
            }
        })
        .unwrap_or(&normalized);
    RelFilePath::parse(rel_candidate).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_msvc_and_clang_diagnostics() {
        let root = Path::new("C:/Projects/AGame");
        let output = "\
Source/Rendering/Shader.cpp(42,10): error C2065: 'Foo' undeclared
Source/GameCore/Damage.cpp:17:4: error: expected ';'
";
        let diags = parse_build_diagnostics(output, root);
        assert_eq!(diags.len(), 2);
        assert_eq!(diags[0].file.as_str(), "Source/Rendering/Shader.cpp");
        assert_eq!(diags[0].line, Some(42));
        assert_eq!(diags[0].column, Some(10));
        assert_eq!(diags[1].file.as_str(), "Source/GameCore/Damage.cpp");
        assert_eq!(diags[1].line, Some(17));
        assert_eq!(diags[1].column, Some(4));
    }
}
