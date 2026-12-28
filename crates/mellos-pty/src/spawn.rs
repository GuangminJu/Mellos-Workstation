use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::hint::black_box;
use std::io::{Read, Write};
use std::num::NonZeroUsize;
use std::path::PathBuf;

use mellos_core::data::text::{NonEmptyText, TextError};
use portable_pty::{Child, CommandBuilder, MasterPty, native_pty_system};
use thiserror::Error;

use crate::job_object::{JobObject, JobObjectError};
#[cfg(windows)]
use crate::program_path::DEFAULT_PROGRAM_EXTENSIONS;
use crate::program_path::find_program;
use crate::protocol::PtyDimensions;
use crate::ring_buffer::DEFAULT_RING_CAPACITY_BYTES;

pub const DEFAULT_BROADCAST_CAPACITY: usize = 256;
pub const DEFAULT_WRITE_QUEUE_CAPACITY: usize = 256;

/// UTF-8 environment defaults injected into every ConPTY session unless explicitly overridden.
pub const UTF8_ENV_DEFAULTS: &[(&str, &str)] = &[
    ("PYTHONIOENCODING", "utf-8"),
    ("PYTHONUTF8", "1"),
    ("LANG", "C.UTF-8"),
    ("LC_ALL", "C.UTF-8"),
    ("TERM", "xterm-256color"),
    ("COLORTERM", "truecolor"),
];

#[derive(Debug, Error)]
pub enum SpawnError {
    #[error("invalid command program name: {0}")]
    InvalidProgram(#[from] TextError),
    #[error(
        "program '{program}' was not found on PATH; install it or check that its folder is on PATH"
    )]
    ProgramNotFound { program: String },
    #[error("working directory '{path}' does not exist or is not a directory")]
    InvalidWorkingDirectory { path: PathBuf },
    #[error("failed to create Win32 job object: {0}")]
    JobObjectCreate(#[from] JobObjectError),
    #[error("failed to open native ConPTY: {reason}")]
    OpenPtyFailed { reason: String },
    #[error("failed to spawn child process '{program}': {reason}")]
    SpawnCommandFailed { program: String, reason: String },
    #[error("failed to bind live child process to job object: {source}")]
    JobBindFailed {
        #[source]
        source: JobObjectError,
    },
    #[error("failed to acquire ConPTY reader: {reason}")]
    ReaderSetupFailed { reason: String },
    #[error("failed to acquire ConPTY writer: {reason}")]
    WriterSetupFailed { reason: String },
}

/// Redacted secret environment variable entry (never formatted in plaintext, scrubbed on Drop).
///
/// ```compile_fail
/// use mellos_pty::spawn::SecretEnvEntry;
/// let entry = SecretEnvEntry::parse("MELLOS_TOKEN", "secret_token_value").unwrap();
/// let _ = format!("{entry}");
/// ```
///
/// ```compile_fail
/// use mellos_pty::spawn::SecretEnvEntry;
/// let entry = SecretEnvEntry::parse("MELLOS_TOKEN", "secret_token_value").unwrap();
/// let _ = serde_json::to_string(&entry);
/// ```
pub struct SecretEnvEntry {
    key: NonEmptyText,
    value: Vec<u8>,
}

impl SecretEnvEntry {
    pub fn parse(key: &str, value: &str) -> Result<Self, TextError> {
        let key = NonEmptyText::parse(key)?;
        let value = NonEmptyText::parse(value)?;
        Ok(Self {
            key,
            value: value.as_str().as_bytes().to_vec(),
        })
    }

    pub fn key(&self) -> &str {
        self.key.as_str()
    }

    pub(crate) fn value_as_str(&self) -> &str {
        std::str::from_utf8(&self.value).expect("SecretEnvEntry constructed from valid UTF-8")
    }
}

impl fmt::Debug for SecretEnvEntry {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SecretEnvEntry")
            .field("key", &self.key)
            .field("value", &"[REDACTED]")
            .finish()
    }
}

impl Drop for SecretEnvEntry {
    fn drop(&mut self) {
        self.value.fill(0);
        black_box(&mut self.value);
    }
}

/// Validated launch specification for spawning a ConPTY-hosted process.
#[derive(Debug)]
pub struct SpawnSpec {
    program: NonEmptyText,
    args: Vec<String>,
    cwd: Option<PathBuf>,
    dimensions: PtyDimensions,
    env: BTreeMap<String, String>,
    withheld_env: BTreeSet<String>,
    secret_env: Vec<SecretEnvEntry>,
    utf8_defaults: bool,
    ring_capacity: NonZeroUsize,
    broadcast_capacity: NonZeroUsize,
    write_queue_capacity: NonZeroUsize,
}

impl SpawnSpec {
    pub fn new(program: &str) -> Result<Self, SpawnError> {
        let program = NonEmptyText::parse(program)?;
        Ok(Self {
            program,
            args: Vec::new(),
            cwd: None,
            dimensions: PtyDimensions::default(),
            env: BTreeMap::new(),
            withheld_env: BTreeSet::new(),
            secret_env: Vec::new(),
            utf8_defaults: true,
            ring_capacity: NonZeroUsize::new(DEFAULT_RING_CAPACITY_BYTES)
                .expect("DEFAULT_RING_CAPACITY_BYTES is non-zero"),
            broadcast_capacity: NonZeroUsize::new(DEFAULT_BROADCAST_CAPACITY)
                .expect("DEFAULT_BROADCAST_CAPACITY is non-zero"),
            write_queue_capacity: NonZeroUsize::new(DEFAULT_WRITE_QUEUE_CAPACITY)
                .expect("DEFAULT_WRITE_QUEUE_CAPACITY is non-zero"),
        })
    }

    #[must_use]
    pub fn with_args<I, S>(mut self, args: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        self.args = args.into_iter().map(Into::into).collect();
        self
    }

    #[must_use]
    pub fn with_arg(mut self, arg: impl Into<String>) -> Self {
        self.args.push(arg.into());
        self
    }

    #[must_use]
    pub fn with_cwd(mut self, cwd: impl Into<PathBuf>) -> Self {
        self.cwd = Some(cwd.into());
        self
    }

    #[must_use]
    pub const fn with_dimensions(mut self, dimensions: PtyDimensions) -> Self {
        self.dimensions = dimensions;
        self
    }

    #[must_use]
    pub fn with_env(mut self, key: impl Into<String>, value: impl Into<String>) -> Self {
        self.env.insert(key.into(), value.into());
        self
    }

    /// Keeps a variable of the spawning process out of the child's environment.
    #[must_use]
    pub fn without_inherited_env(mut self, key: impl Into<String>) -> Self {
        self.withheld_env.insert(key.into());
        self
    }

    #[must_use]
    pub fn with_secret_env(mut self, entry: SecretEnvEntry) -> Self {
        self.secret_env.push(entry);
        self
    }

    #[must_use]
    pub const fn with_utf8_defaults(mut self, enabled: bool) -> Self {
        self.utf8_defaults = enabled;
        self
    }

    #[must_use]
    pub const fn with_ring_capacity(mut self, capacity: NonZeroUsize) -> Self {
        self.ring_capacity = capacity;
        self
    }

    #[must_use]
    pub const fn with_broadcast_capacity(mut self, capacity: NonZeroUsize) -> Self {
        self.broadcast_capacity = capacity;
        self
    }

    #[must_use]
    pub const fn with_write_queue_capacity(mut self, capacity: NonZeroUsize) -> Self {
        self.write_queue_capacity = capacity;
        self
    }

    pub fn program(&self) -> &NonEmptyText {
        &self.program
    }

    pub fn args(&self) -> &[String] {
        &self.args
    }

    pub const fn dimensions(&self) -> PtyDimensions {
        self.dimensions
    }

    pub const fn ring_capacity(&self) -> NonZeroUsize {
        self.ring_capacity
    }

    pub const fn broadcast_capacity(&self) -> NonZeroUsize {
        self.broadcast_capacity
    }

    pub const fn write_queue_capacity(&self) -> NonZeroUsize {
        self.write_queue_capacity
    }

    /// Computes the effective non-secret environment map (UTF-8 defaults merged with explicit overrides).
    pub fn effective_public_env(&self) -> BTreeMap<String, String> {
        let mut merged = BTreeMap::new();
        if self.utf8_defaults {
            for &(key, val) in UTF8_ENV_DEFAULTS {
                merged.insert(key.to_owned(), val.to_owned());
            }
        }
        for (key, val) in &self.env {
            merged.insert(key.clone(), val.clone());
        }
        merged
    }
}

/// Owned OS handles returned by `spawn_conpty`, ready to be transferred to session worker threads.
pub struct SpawnedConPty {
    pub master: Box<dyn MasterPty + Send>,
    pub reader: Box<dyn Read + Send>,
    pub writer: Box<dyn Write + Send>,
    pub child: Box<dyn Child + Send + Sync>,
    pub child_pid: Option<u32>,
    pub job_object: JobObject,
    pub job_bound: bool,
    pub dimensions: PtyDimensions,
}

impl fmt::Debug for SpawnedConPty {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SpawnedConPty")
            .field("child_pid", &self.child_pid)
            .field("job_bound", &self.job_bound)
            .field("dimensions", &self.dimensions)
            .finish_non_exhaustive()
    }
}

/// Opens a native ConPTY, configures UTF-8 defaults, spawns the child process, and binds its
/// process tree into a dedicated Win32 `JobObject` (`JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE`).
pub fn spawn_conpty(spec: &SpawnSpec) -> Result<SpawnedConPty, SpawnError> {
    if let Some(cwd) = &spec.cwd
        && !cwd.is_dir()
    {
        return Err(SpawnError::InvalidWorkingDirectory { path: cwd.clone() });
    }

    #[cfg(windows)]
    let extensions =
        std::env::var("PATHEXT").unwrap_or_else(|_| DEFAULT_PROGRAM_EXTENSIONS.to_owned());
    #[cfg(not(windows))]
    let extensions = String::new();

    let program = find_program(
        spec.program.as_str(),
        &std::env::var_os("PATH").unwrap_or_default(),
        &extensions,
    )
    .ok_or_else(|| SpawnError::ProgramNotFound {
        program: spec.program.as_str().to_owned(),
    })?;

    let job_object = JobObject::create_kill_on_close()?;

    let pty_system = native_pty_system();
    let pair = pty_system
        .openpty(spec.dimensions.to_portable())
        .map_err(|err| SpawnError::OpenPtyFailed {
            reason: err.to_string(),
        })?;

    let mut cmd = CommandBuilder::new(program);
    for arg in &spec.args {
        cmd.arg(arg);
    }
    if let Some(cwd) = &spec.cwd {
        cmd.cwd(cwd);
    }
    for key in &spec.withheld_env {
        cmd.env_remove(key);
    }
    for (key, val) in spec.effective_public_env() {
        cmd.env(key, val);
    }
    for secret in &spec.secret_env {
        cmd.env(secret.key(), secret.value_as_str());
    }

    let mut child =
        pair.slave
            .spawn_command(cmd)
            .map_err(|err| SpawnError::SpawnCommandFailed {
                program: spec.program.as_str().to_owned(),
                reason: err.to_string(),
            })?;

    // Drop the slave handle immediately so `pair.master` holds the sole ConPTY reference.
    drop(pair.slave);

    let child_pid = child.process_id();
    let job_bound = bind_child_to_job(&job_object, child.as_mut(), child_pid)?;

    let reader = pair
        .master
        .try_clone_reader()
        .map_err(|err| SpawnError::ReaderSetupFailed {
            reason: err.to_string(),
        })?;
    let writer = pair
        .master
        .take_writer()
        .map_err(|err| SpawnError::WriterSetupFailed {
            reason: err.to_string(),
        })?;

    Ok(SpawnedConPty {
        master: pair.master,
        reader,
        writer,
        child,
        child_pid,
        job_object,
        job_bound,
        dimensions: spec.dimensions,
    })
}

#[cfg(windows)]
fn bind_child_to_job(
    job: &JobObject,
    child: &mut (dyn Child + Send + Sync),
    child_pid: Option<u32>,
) -> Result<bool, SpawnError> {
    let Some(pid) = child_pid else {
        return Ok(false);
    };

    match job.assign_pid(pid) {
        Ok(()) => Ok(true),
        Err(err) => {
            // Fast short-lived commands may exit before `AssignProcessToJobObject` completes.
            if matches!(child.try_wait(), Ok(Some(_))) {
                return Ok(false);
            }
            let _ = child.kill();
            Err(SpawnError::JobBindFailed { source: err })
        }
    }
}

#[cfg(not(windows))]
#[allow(clippy::unnecessary_wraps)]
fn bind_child_to_job(
    _job: &JobObject,
    _child: &mut (dyn Child + Send + Sync),
    _child_pid: Option<u32>,
) -> Result<bool, SpawnError> {
    Ok(false)
}
