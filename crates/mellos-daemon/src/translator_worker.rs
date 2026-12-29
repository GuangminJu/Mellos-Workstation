//! Persistent `stream-json` local translator worker with Win32 Job Object isolation,
//! turn/token rotation, shutdown cancellation, and asynchronous conversation cleanup.

use std::collections::BTreeMap;
use std::fmt;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use mellos_adapters::adapter::LaunchSpec;
use mellos_adapters::translator::{
    StreamJsonEvent, StreamJsonResult, TRANSLATOR_AGENT_MARKDOWN, TRANSLATOR_AGENT_REL_PATH,
    cleanup_conversation_launch, encode_stream_json_prompt, parse_stream_json_line,
    translator_worker_launch,
};
use mellos_pty::job_object::JobObject;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::{Child, ChildStdin, ChildStdout, Command};
use tokio::sync::watch;

use crate::runtime_files::atomic_write_bytes;

/// Maximum turns handled by a single warm worker before rotating to a fresh conversation.
pub(crate) const MAX_WORKER_TURNS: u32 = 25;
/// Maximum cumulative input tokens before rotating to prevent prompt bloat and latency drift.
pub(crate) const MAX_WORKER_INPUT_TOKENS: u64 = 16_000;
/// Hard per-request timeout for a single translation turn.
pub(crate) const DEFAULT_TRANSLATION_TIMEOUT: Duration = Duration::from_secs(30);

/// Factory for launching and cleaning up local translator worker processes (injectable for tests).
pub trait TranslatorLauncher: fmt::Debug + Send + Sync {
    fn worker_launch(&self, translator_dir: &Path) -> LaunchSpec;
    fn cleanup_launch(&self, translator_dir: &Path, conversation_id: &str) -> Option<LaunchSpec>;
}

/// Default production launcher delegating to `agy` (`gemini-helium-low`).
#[derive(Debug, Default)]
pub struct AgyTranslatorLauncher;

impl TranslatorLauncher for AgyTranslatorLauncher {
    fn worker_launch(&self, translator_dir: &Path) -> LaunchSpec {
        translator_worker_launch(translator_dir)
    }

    fn cleanup_launch(&self, translator_dir: &Path, conversation_id: &str) -> Option<LaunchSpec> {
        cleanup_conversation_launch(translator_dir, conversation_id)
    }
}

/// Tracks every active translator worker's `JobObject` so `DaemonHandle::shutdown` can
/// synchronously terminate all worker process trees even while an async lane lock is held.
#[derive(Debug, Default)]
pub(crate) struct ActiveTranslatorJobs {
    next_id: AtomicU64,
    jobs: Mutex<BTreeMap<u64, Arc<JobObject>>>,
}

impl ActiveTranslatorJobs {
    fn register(&self, job: Arc<JobObject>) -> u64 {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        self.jobs
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .insert(id, job);
        id
    }

    fn unregister(&self, id: u64) {
        self.jobs
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .remove(&id);
    }

    pub(crate) fn terminate_all(&self) {
        let jobs: Vec<Arc<JobObject>> = {
            let mut guard = self
                .jobs
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let list = guard.values().cloned().collect();
            guard.clear();
            list
        };
        for job in jobs {
            let _ = job.terminate(1);
        }
    }
}

struct LiveWorker {
    job_id: u64,
    job: Arc<JobObject>,
    active_jobs: Arc<ActiveTranslatorJobs>,
    child: Child,
    stdin: ChildStdin,
    stdout: BufReader<ChildStdout>,
    conversation_id: Option<String>,
    turns: u32,
    input_tokens: u64,
}

impl Drop for LiveWorker {
    fn drop(&mut self) {
        self.active_jobs.unregister(self.job_id);
        let _ = self.job.terminate(1);
        let _ = self.child.start_kill();
    }
}

/// One serialized warm worker lane (`Interactive` or `Background`).
#[derive(Debug)]
pub(crate) struct TranslatorLane {
    translator_dir: PathBuf,
    launcher: Arc<dyn TranslatorLauncher>,
    active_jobs: Arc<ActiveTranslatorJobs>,
    timeout: Duration,
    max_turns: u32,
    max_input_tokens: u64,
    worker: tokio::sync::Mutex<Option<LiveWorker>>,
}

impl fmt::Debug for LiveWorker {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("LiveWorker")
            .field("job_id", &self.job_id)
            .field("conversation_id", &self.conversation_id)
            .field("turns", &self.turns)
            .field("input_tokens", &self.input_tokens)
            .finish_non_exhaustive()
    }
}

/// Owns a `LiveWorker` checked out of `TranslatorLane::worker` for the duration of one turn.
///
/// While a turn is in flight, the lane slot holds `None`. If the surrounding future is dropped
/// (e.g. HTTP request aborted via `AbortController` or `tokio::select!`) or `run_turn` returns
/// an error before `return_or_retire` is called, `Drop` terminates and retires the worker so a
/// buffered unread result from the cancelled turn can never shift subsequent turns.
struct CheckedOutWorker<'a> {
    lane: &'a TranslatorLane,
    worker: Option<LiveWorker>,
}

impl<'a> CheckedOutWorker<'a> {
    const fn new(lane: &'a TranslatorLane, worker: LiveWorker) -> Self {
        Self {
            lane,
            worker: Some(worker),
        }
    }

    fn worker_ref(&self) -> &LiveWorker {
        self.worker
            .as_ref()
            .expect("checked-out translator worker missing")
    }

    fn worker_mut(&mut self) -> &mut LiveWorker {
        self.worker
            .as_mut()
            .expect("checked-out translator worker missing")
    }

    fn return_or_retire(mut self, slot: &mut Option<LiveWorker>, rotate: bool) {
        if let Some(worker) = self.worker.take() {
            if rotate {
                self.lane.retire_worker(worker);
            } else {
                *slot = Some(worker);
            }
        }
    }
}

impl Drop for CheckedOutWorker<'_> {
    fn drop(&mut self) {
        if let Some(abandoned) = self.worker.take() {
            self.lane.retire_worker(abandoned);
        }
    }
}

impl TranslatorLane {
    #[must_use]
    pub(crate) fn new(
        translator_dir: PathBuf,
        launcher: Arc<dyn TranslatorLauncher>,
        active_jobs: Arc<ActiveTranslatorJobs>,
    ) -> Self {
        Self {
            translator_dir,
            launcher,
            active_jobs,
            timeout: DEFAULT_TRANSLATION_TIMEOUT,
            max_turns: MAX_WORKER_TURNS,
            max_input_tokens: MAX_WORKER_INPUT_TOKENS,
            worker: tokio::sync::Mutex::new(None),
        }
    }

    #[cfg(test)]
    pub(crate) fn with_limits(
        mut self,
        timeout: Duration,
        max_turns: u32,
        max_tokens: u64,
    ) -> Self {
        self.timeout = timeout;
        self.max_turns = max_turns;
        self.max_input_tokens = max_tokens;
        self
    }

    /// Runs a single prompt through this lane's persistent worker, spawning or rotating as needed.
    pub(crate) async fn translate(
        &self,
        prompt: &str,
        mut shutdown: watch::Receiver<bool>,
    ) -> Result<String, String> {
        if *shutdown.borrow() {
            return Err("mellosd is stopping".to_owned());
        }
        let mut guard = tokio::select! {
            guard = self.worker.lock() => guard,
            _ = shutdown.wait_for(|&stopped| stopped) => {
                return Err("mellosd is stopping".to_owned());
            }
        };
        if *shutdown.borrow() {
            return Err("mellosd is stopping".to_owned());
        }

        let worker = match guard.take() {
            Some(existing) => existing,
            None => self.spawn_worker(&shutdown)?,
        };
        let mut checked_out = CheckedOutWorker::new(self, worker);
        let result = run_turn(
            checked_out.worker_mut(),
            prompt,
            self.timeout,
            shutdown.clone(),
        )
        .await?;

        let should_rotate = checked_out.worker_ref().turns >= self.max_turns
            || checked_out.worker_ref().input_tokens > self.max_input_tokens
            || *shutdown.borrow();
        checked_out.return_or_retire(&mut guard, should_rotate);
        Ok(result)
    }

    fn spawn_worker(&self, shutdown: &watch::Receiver<bool>) -> Result<LiveWorker, String> {
        ensure_translator_agent_file(&self.translator_dir)?;
        let spec = self.launcher.worker_launch(&self.translator_dir);
        let job = Arc::new(
            JobObject::create_kill_on_close()
                .map_err(|err| format!("failed creating translator job object: {err}"))?,
        );
        let mut cmd = build_sanitized_command(&spec);
        cmd.stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());

        let mut child = cmd.spawn().map_err(|err| {
            format!(
                "failed spawning translator '{}': {err}",
                spec.program.display()
            )
        })?;
        if let Some(pid) = child.id()
            && let Err(err) = job.assign_pid(pid)
        {
            let _ = child.start_kill();
            return Err(format!("failed binding translator to job object: {err}"));
        }

        let job_id = self.active_jobs.register(Arc::clone(&job));
        if *shutdown.borrow() {
            self.active_jobs.unregister(job_id);
            let _ = job.terminate(1);
            let _ = child.start_kill();
            return Err("mellosd is stopping".to_owned());
        }

        let stdin = child
            .stdin
            .take()
            .ok_or_else(|| "translator child missing stdin pipe".to_owned())?;
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| "translator child missing stdout pipe".to_owned())?;

        Ok(LiveWorker {
            job_id,
            job,
            active_jobs: Arc::clone(&self.active_jobs),
            child,
            stdin,
            stdout: BufReader::new(stdout),
            conversation_id: None,
            turns: 0,
            input_tokens: 0,
        })
    }

    fn retire_worker(&self, worker: LiveWorker) {
        let conversation_id = worker.conversation_id.clone();
        drop(worker);
        if let Some(conv_id) = conversation_id
            && let Some(cleanup_spec) = self.launcher.cleanup_launch(&self.translator_dir, &conv_id)
            && let Ok(handle) = tokio::runtime::Handle::try_current()
        {
            handle.spawn(async move {
                let mut cmd = build_sanitized_command(&cleanup_spec);
                cmd.stdin(Stdio::null())
                    .stdout(Stdio::null())
                    .stderr(Stdio::null());
                let _ = tokio::time::timeout(Duration::from_secs(10), cmd.status()).await;
            });
        }
    }
}

async fn run_turn(
    worker: &mut LiveWorker,
    prompt: &str,
    timeout: Duration,
    mut shutdown: watch::Receiver<bool>,
) -> Result<String, String> {
    let encoded = encode_stream_json_prompt(prompt);
    worker
        .stdin
        .write_all(encoded.as_bytes())
        .await
        .map_err(|err| format!("failed writing to translator stdin: {err}"))?;
    worker
        .stdin
        .flush()
        .await
        .map_err(|err| format!("failed flushing translator stdin: {err}"))?;

    let mut deltas = String::new();
    let mut line = String::new();
    let deadline = tokio::time::sleep(timeout);
    tokio::pin!(deadline);

    loop {
        line.clear();
        let read_res = tokio::select! {
            res = worker.stdout.read_line(&mut line) => res,
            () = &mut deadline => return Err(format!("translator timed out after {timeout:?}")),
            _ = shutdown.wait_for(|&stopped| stopped) => return Err("mellosd is stopping".to_owned()),
        };
        let bytes = read_res.map_err(|err| format!("failed reading translator output: {err}"))?;
        if bytes == 0 {
            return Err("translator worker exited unexpectedly".to_owned());
        }
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        match parse_stream_json_line(trimmed) {
            Ok(StreamJsonEvent::Init { conversation_id }) => {
                worker.conversation_id = Some(conversation_id);
            }
            Ok(StreamJsonEvent::TextDelta {
                conversation_id,
                delta,
            }) => {
                if let Some(id) = conversation_id {
                    worker.conversation_id = Some(id);
                }
                deltas.push_str(&delta);
            }
            Ok(StreamJsonEvent::Result(res)) => {
                return finish_turn(worker, res, &deltas);
            }
            // Ignore non-terminal events and non-JSON diagnostic lines between JSONL frames.
            Ok(StreamJsonEvent::Other) | Err(_) => {}
        }
    }
}

fn finish_turn(
    worker: &mut LiveWorker,
    res: StreamJsonResult,
    deltas: &str,
) -> Result<String, String> {
    let is_success = res.is_success();
    if let Some(id) = res.conversation_id {
        worker.conversation_id = Some(id);
    }
    let expected_turn = worker.turns.saturating_add(1);
    if res.num_turns != 0 && res.num_turns != u64::from(expected_turn) {
        return Err(format!(
            "translator turn desync: expected turn {expected_turn}, got num_turns={}",
            res.num_turns
        ));
    }
    worker.turns = expected_turn;
    worker.input_tokens = res.usage.input_tokens;

    if !is_success {
        let detail = res.error.unwrap_or_else(|| res.status.clone());
        return Err(format!("translator returned error: {detail}"));
    }
    let text = if res.response.is_empty() {
        deltas.trim().to_owned()
    } else {
        res.response.trim().to_owned()
    };
    if text.is_empty() {
        return Err("translator returned empty output".to_owned());
    }
    Ok(text)
}

/// Ensures `<translator_dir>/.agents/agents/mellos-translator.md` exists with the minimal
/// stateless translator agent definition.
pub(crate) fn ensure_translator_agent_file(translator_dir: &Path) -> Result<(), String> {
    let rel: PathBuf = TRANSLATOR_AGENT_REL_PATH.split('/').collect();
    let target = translator_dir.join(rel);
    if std::fs::read(&target).ok().as_deref() == Some(TRANSLATOR_AGENT_MARKDOWN.as_bytes()) {
        return Ok(());
    }
    atomic_write_bytes(&target, TRANSLATOR_AGENT_MARKDOWN.as_bytes())
        .map_err(|err| format!("cannot write translator agent definition: {err}"))
}

fn build_sanitized_command(spec: &LaunchSpec) -> Command {
    let mut cmd = Command::new(&spec.program);
    cmd.args(&spec.args).current_dir(&spec.working_dir);
    // Strip every MELLOS_* variable so the translator holds zero daemon or agent credentials.
    for (key, _) in std::env::vars() {
        if key.to_ascii_uppercase().starts_with("MELLOS_") {
            cmd.env_remove(&key);
        }
    }
    for (key, value) in &spec.env {
        cmd.env(key, value);
    }
    #[cfg(windows)]
    {
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    cmd
}

#[cfg(test)]
mod tests {
    use std::fs;

    use mellos_core::data::node::AgentKind;

    use super::*;

    #[derive(Debug)]
    struct StubLauncher {
        script: PathBuf,
        cleanup_log: PathBuf,
    }

    impl TranslatorLauncher for StubLauncher {
        fn worker_launch(&self, translator_dir: &Path) -> LaunchSpec {
            let (program, args) = if cfg!(windows) {
                (
                    PathBuf::from("powershell.exe"),
                    vec![
                        "-NoProfile".to_owned(),
                        "-ExecutionPolicy".to_owned(),
                        "Bypass".to_owned(),
                        "-File".to_owned(),
                        self.script.display().to_string(),
                    ],
                )
            } else {
                (PathBuf::from("sh"), vec![self.script.display().to_string()])
            };
            LaunchSpec {
                agent: AgentKind::Agy,
                program,
                args,
                working_dir: translator_dir.to_path_buf(),
                env: BTreeMap::new(),
                secret_env: Vec::new(),
            }
        }

        fn cleanup_launch(
            &self,
            translator_dir: &Path,
            conversation_id: &str,
        ) -> Option<LaunchSpec> {
            let (program, args) = if cfg!(windows) {
                (
                    PathBuf::from("powershell.exe"),
                    vec![
                        "-NoProfile".to_owned(),
                        "-Command".to_owned(),
                        format!(
                            "Add-Content -LiteralPath '{}' -Value '{}'",
                            self.cleanup_log.display(),
                            conversation_id
                        ),
                    ],
                )
            } else {
                (
                    PathBuf::from("sh"),
                    vec![
                        "-c".to_owned(),
                        format!(
                            "echo {conversation_id} >> \"{}\"",
                            self.cleanup_log.display()
                        ),
                    ],
                )
            };
            Some(LaunchSpec {
                agent: AgentKind::Agy,
                program,
                args,
                working_dir: translator_dir.to_path_buf(),
                env: BTreeMap::new(),
                secret_env: Vec::new(),
            })
        }
    }

    #[tokio::test]
    async fn worker_writes_agent_template_rotates_on_turn_limit_and_cleans_up_conversation() {
        let dir = tempfile::tempdir().expect("tempdir");
        let translator_dir = dir.path().join("translator");
        let cleanup_log = dir.path().join("cleaned.txt");
        let script = dir
            .path()
            .join(if cfg!(windows) { "stub.ps1" } else { "stub.sh" });
        if cfg!(windows) {
            fs::write(
                &script,
                r#"
Write-Output '{"event":"init","conversation_id":"conv-rot-1"}'
$turn = 0
while ($null -ne ($line = [Console]::In.ReadLine())) {
    $turn++
    $tokens = $turn * 500
    Write-Output ('{"event":"result","result":{"status":"SUCCESS","conversation_id":"conv-rot-1","response":"OK-' + $turn + '","usage":{"input_tokens":' + $tokens + '},"num_turns":' + $turn + '}}')
}
"#,
            )
            .expect("write stub");
        } else {
            fs::write(
                &script,
                "#!/bin/sh\necho '{\"event\":\"init\",\"conversation_id\":\"conv-rot-1\"}'\nturn=0\nwhile IFS= read -r line; do\n  turn=$((turn+1))\n  echo \"{\\\"event\\\":\\\"result\\\",\\\"result\\\":{\\\"status\\\":\\\"SUCCESS\\\",\\\"conversation_id\\\":\\\"conv-rot-1\\\",\\\"response\\\":\\\"OK-$turn\\\",\\\"usage\\\":{\\\"input_tokens\\\":500},\\\"num_turns\\\":$turn}}\"\ndone\n",
            )
            .expect("write stub");
        }

        let jobs = Arc::new(ActiveTranslatorJobs::default());
        let lane = TranslatorLane::new(
            translator_dir.clone(),
            Arc::new(StubLauncher {
                script,
                cleanup_log: cleanup_log.clone(),
            }),
            Arc::clone(&jobs),
        )
        .with_limits(Duration::from_secs(10), 2, 10_000);
        let (_tx, rx) = watch::channel(false);

        assert_eq!(
            lane.translate("one", rx.clone()).await,
            Ok("OK-1".to_owned())
        );
        assert!(
            translator_dir
                .join(".agents/agents/mellos-translator.md")
                .exists()
        );
        // 2nd turn hits max_turns=2 and retires the worker, firing async cleanup.
        assert_eq!(
            lane.translate("two", rx.clone()).await,
            Ok("OK-2".to_owned())
        );
        // 3rd turn spawns a fresh worker (turn counter restarts at 1).
        assert_eq!(lane.translate("three", rx).await, Ok("OK-1".to_owned()));

        tokio::time::timeout(Duration::from_secs(5), async {
            while !cleanup_log.exists() {
                tokio::time::sleep(Duration::from_millis(30)).await;
            }
        })
        .await
        .expect("cleanup command executed");
        let cleaned = fs::read_to_string(&cleanup_log).expect("read cleanup log");
        assert!(cleaned.contains("conv-rot-1"), "{cleaned}");

        jobs.terminate_all();
    }

    #[tokio::test]
    async fn cancelled_turn_retires_worker_and_next_turn_uses_fresh_worker() {
        let dir = tempfile::tempdir().expect("tempdir");
        let translator_dir = dir.path().join("translator");
        let cleanup_log = dir.path().join("cleaned.txt");
        let stdin_seen = dir.path().join("stdin_seen.txt");
        let script = dir.path().join(if cfg!(windows) {
            "cancel_stub.ps1"
        } else {
            "cancel_stub.sh"
        });
        if cfg!(windows) {
            fs::write(
                &script,
                format!(
                    r#"
Write-Output '{{"event":"init","conversation_id":"conv-cancel-1"}}'
$turn = 0
while ($null -ne ($line = [Console]::In.ReadLine())) {{
    $turn++
    if ($line -match 'SLOW_CANCEL') {{
        Set-Content -LiteralPath '{}' -Value 'seen'
        Start-Sleep -Seconds 5
        Write-Output ('{{"event":"result","result":{{"status":"SUCCESS","conversation_id":"conv-cancel-1","response":"STALE-CANCELLED-RESPONSE","usage":{{"input_tokens":100}},"num_turns":' + $turn + '}}}}')
    }} else {{
        Write-Output ('{{"event":"result","result":{{"status":"SUCCESS","conversation_id":"conv-cancel-1","response":"FRESH-RESPONSE-' + $turn + '","usage":{{"input_tokens":100}},"num_turns":' + $turn + '}}}}')
    }}
}}
"#,
                    stdin_seen.display()
                ),
            )
            .expect("write cancel stub");
        } else {
            fs::write(
                &script,
                format!(
                    "#!/bin/sh\necho '{{\"event\":\"init\",\"conversation_id\":\"conv-cancel-1\"}}'\nturn=0\nwhile IFS= read -r line; do\n  turn=$((turn+1))\n  case \"$line\" in\n    *SLOW_CANCEL*)\n      echo seen > \"{}\"\n      exec sleep 5\n      ;;\n    *)\n      echo \"{{\\\"event\\\":\\\"result\\\",\\\"result\\\":{{\\\"status\\\":\\\"SUCCESS\\\",\\\"conversation_id\\\":\\\"conv-cancel-1\\\",\\\"response\\\":\\\"FRESH-RESPONSE-$turn\\\",\\\"usage\\\":{{\\\"input_tokens\\\":100}},\\\"num_turns\\\":$turn}}}}\"\n      ;;\n  esac\ndone\n",
                    stdin_seen.display()
                ),
            )
            .expect("write cancel stub");
        }

        let jobs = Arc::new(ActiveTranslatorJobs::default());
        let lane = Arc::new(
            TranslatorLane::new(
                translator_dir,
                Arc::new(StubLauncher {
                    script,
                    cleanup_log: cleanup_log.clone(),
                }),
                Arc::clone(&jobs),
            )
            .with_limits(Duration::from_secs(10), 5, 10_000),
        );
        let (_tx, rx) = watch::channel(false);

        // Start a translation turn and abort it after stdin is written & read by the worker,
        // before stdout yields a result.
        let cancelled_handle = tokio::spawn({
            let lane = Arc::clone(&lane);
            let rx = rx.clone();
            async move { lane.translate("SLOW_CANCEL", rx).await }
        });

        tokio::time::timeout(Duration::from_secs(5), async {
            while !stdin_seen.exists() {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("worker received first prompt on stdin");

        // Give run_turn a brief moment to read the init frame so conversation_id is populated.
        tokio::time::sleep(Duration::from_millis(50)).await;

        cancelled_handle.abort();
        let join_err = cancelled_handle
            .await
            .expect_err("cancelled turn should be aborted");
        assert!(join_err.is_cancelled());

        // Subsequent turn must spawn a fresh worker (turn=1) and get its own response,
        // never a stale response from the cancelled turn.
        let next_res = lane.translate("FRESH_TURN", rx).await;
        assert_eq!(next_res, Ok("FRESH-RESPONSE-1".to_owned()));

        // Dropping the cancelled turn must also trigger best-effort async conversation cleanup.
        tokio::time::timeout(Duration::from_secs(5), async {
            while !cleanup_log.exists() {
                tokio::time::sleep(Duration::from_millis(30)).await;
            }
        })
        .await
        .expect("cleanup command executed for cancelled worker");
        let cleaned = fs::read_to_string(&cleanup_log).expect("read cleanup log");
        assert!(cleaned.contains("conv-cancel-1"), "{cleaned}");

        jobs.terminate_all();
    }

    #[tokio::test]
    async fn mismatched_num_turns_is_rejected_and_retires_worker() {
        let dir = tempfile::tempdir().expect("tempdir");
        let translator_dir = dir.path().join("translator");
        let cleanup_log = dir.path().join("cleaned.txt");
        let script = dir.path().join(if cfg!(windows) {
            "desync_stub.ps1"
        } else {
            "desync_stub.sh"
        });
        if cfg!(windows) {
            fs::write(
                &script,
                r#"
[Console]::Out.WriteLine('{"event":"init","conversation_id":"conv-desync-1"}')
[Console]::Out.Flush()
$turn = 0
while ($null -ne ($line = [Console]::In.ReadLine())) {
    $turn++
    $reported = if ($turn -eq 2) { 1 } else { $turn }
    $out = @{
        event = 'result'
        result = @{
            status = 'SUCCESS'
            conversation_id = 'conv-desync-1'
            response = 'RESP-' + $reported
            usage = @{ input_tokens = 100 }
            num_turns = $reported
        }
    } | ConvertTo-Json -Compress
    [Console]::Out.WriteLine($out)
    [Console]::Out.Flush()
}
"#,
            )
            .expect("write desync stub");
        } else {
            fs::write(
                &script,
                "#!/bin/sh\necho '{\"event\":\"init\",\"conversation_id\":\"conv-desync-1\"}'\nturn=0\nwhile IFS= read -r line; do\n  turn=$((turn+1))\n  reported=$turn\n  if [ \"$turn\" -eq 2 ]; then reported=1; fi\n  echo \"{\\\"event\\\":\\\"result\\\",\\\"result\\\":{\\\"status\\\":\\\"SUCCESS\\\",\\\"conversation_id\\\":\\\"conv-desync-1\\\",\\\"response\\\":\\\"RESP-$reported\\\",\\\"usage\\\":{\\\"input_tokens\\\":100},\\\"num_turns\\\":$reported}}\"\ndone\n",
            )
            .expect("write sh desync stub");
        }

        let jobs = Arc::new(ActiveTranslatorJobs::default());
        let lane = TranslatorLane::new(
            translator_dir,
            Arc::new(StubLauncher {
                script,
                cleanup_log,
            }),
            Arc::clone(&jobs),
        )
        .with_limits(Duration::from_secs(10), 10, 10_000);
        let (_tx, rx) = watch::channel(false);

        assert_eq!(
            lane.translate("one", rx.clone()).await,
            Ok("RESP-1".to_owned())
        );
        let err = lane
            .translate("two", rx.clone())
            .await
            .expect_err("stale num_turns=1 on turn 2 must be rejected");
        assert!(err.contains("turn desync"), "{err}");

        // Worker was retired after the desync; a fresh worker handles the next call cleanly.
        assert_eq!(lane.translate("three", rx).await, Ok("RESP-1".to_owned()));

        jobs.terminate_all();
    }
}
