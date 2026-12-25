use std::collections::BTreeMap;
use std::fmt;
use std::path::{Path, PathBuf};

use mellos_core::data::daemon_location::{LoopbackDaemonUrl, UNIT_DIR_ENV};
use mellos_core::data::node::{AgentKind, ModelName, NodeId};
use mellos_core::data::text::NonEmptyText;
use thiserror::Error;

use crate::agy::AgyAdapter;
use crate::claude::ClaudeAdapter;
use crate::codex::{CodexAdapter, CodexAppServerLaunch};
use crate::generic::{CustomAgentRegistry, GenericAdapter};

/// Structured failure returned by adapter planning or launch preparation.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum AdapterError {
    #[error("custom agent '{agent}' is not registered in agents.toml")]
    UnknownCustomAgent { agent: AgentKind },
    #[error("session token cannot be empty or contain whitespace/control characters")]
    InvalidSessionToken,
    #[error("agent '{agent}' cannot continue its last session; start it fresh")]
    ContinueUnsupported { agent: AgentKind },
    #[error(
        "the unit's brief ({bytes} bytes) does not fit the {files} files of {file_bytes} bytes \
         that agent '{agent}' reads it from; shorten the unit's charter, its instructions or a \
         charter above it"
    )]
    BriefTooLong {
        agent: AgentKind,
        bytes: usize,
        files: usize,
        file_bytes: usize,
    },
}

/// Sensitive environment variable pair whose value is redacted in `Debug` output,
/// scrubbed to zero bytes on `Drop`, and never implements `Display` or `Serialize`.
///
/// ```compile_fail
/// use mellos_adapters::adapter::SecretEnvVar;
/// let secret = SecretEnvVar::new("MELLOS_TOKEN", "tok_0123456789abcdef").unwrap();
/// let _ = format!("{secret}");
/// ```
///
/// ```compile_fail
/// use mellos_adapters::adapter::SecretEnvVar;
/// let secret = SecretEnvVar::new("MELLOS_TOKEN", "tok_0123456789abcdef").unwrap();
/// let _ = serde_json::to_string(&secret);
/// ```
pub struct SecretEnvVar {
    key: &'static str,
    bytes: Vec<u8>,
}

impl SecretEnvVar {
    pub fn new(key: &'static str, raw: &str) -> Result<Self, AdapterError> {
        if raw.is_empty() || raw.chars().any(|c| c.is_whitespace() || c.is_control()) {
            return Err(AdapterError::InvalidSessionToken);
        }
        Ok(Self {
            key,
            bytes: raw.as_bytes().to_vec(),
        })
    }

    #[must_use]
    pub const fn key(&self) -> &'static str {
        self.key
    }

    /// Boundary-only accessor used solely when applying env vars to `std::process::Command` / ConPTY.
    #[must_use]
    pub fn expose_for_process_spawn(&self) -> &str {
        std::str::from_utf8(&self.bytes)
            .expect("SecretEnvVar is always constructed from valid UTF-8")
    }
}

impl fmt::Debug for SecretEnvVar {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "SecretEnvVar({}=[REDACTED])", self.key)
    }
}

impl Drop for SecretEnvVar {
    fn drop(&mut self) {
        self.bytes.fill(0);
        std::hint::black_box(&mut self.bytes);
        self.bytes.clear();
    }
}

/// Whether a unit starts a fresh conversation or continues its previous conversation in
/// `working_dir`. Each adapter resolves continuation according to its own CLI's mechanism
/// (e.g. Claude `--continue`, `agy` `--conversation <id>`, Codex `.mellos/codex-thread` or
/// latest thread in directory, custom `continue_args`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SessionStartMode {
    Fresh,
    ContinueLastInDir,
}

/// Every agent runs without permission prompts, so a message never waits behind a question
/// only a person can answer. Nothing is written into the person's own agent settings: what a
/// launch needs is given on the command line and holds for that session alone.
#[derive(Debug)]
pub struct LaunchRequest {
    pub node_id: NodeId,
    pub launch_id: NonEmptyText,
    pub working_dir: PathBuf,
    /// The folder that holds what `AgentAdapter::standing_brief` returned, written before the
    /// launch.
    pub brief_folder: PathBuf,
    pub daemon_url: LoopbackDaemonUrl,
    pub start_mode: SessionStartMode,
    /// Optional per-unit model override passed for this session alone (`None` uses the CLI's default).
    pub model: Option<ModelName>,
    /// Set for a unit whose Codex conversation is to stay out of the user's Codex app: the
    /// folder where Codex then keeps its list of conversations in place of the user's own.
    pub private_codex_index: Option<PathBuf>,
    /// The `mellos` program, for a session that is to call it by itself.
    pub mellos_program: PathBuf,
}

#[derive(Debug)]
pub struct LaunchSpec {
    pub agent: AgentKind,
    pub program: PathBuf,
    pub args: Vec<String>,
    pub working_dir: PathBuf,
    pub env: BTreeMap<String, String>,
    pub secret_env: Vec<SecretEnvVar>,
}

impl LaunchSpec {
    /// Attaches the environment the `mellos` command reads when the agent calls a tool:
    /// `MELLOS_MODULE_ID`, `MELLOS_UNIT_DIR`, `MELLOS_LAUNCH_ID`, `MELLOS_DAEMON_URL` and the
    /// redacted `MELLOS_TOKEN`.
    #[must_use]
    pub fn with_mellos_env(
        mut self,
        node_id: &NodeId,
        launch_id: &NonEmptyText,
        daemon_url: &LoopbackDaemonUrl,
        session_token: SecretEnvVar,
    ) -> Self {
        self.env
            .insert("MELLOS_MODULE_ID".to_owned(), node_id.as_str().to_owned());
        self.env.insert(
            UNIT_DIR_ENV.to_owned(),
            self.working_dir.display().to_string(),
        );
        self.env
            .insert("MELLOS_LAUNCH_ID".to_owned(), launch_id.as_str().to_owned());
        self.env.insert(
            "MELLOS_DAEMON_URL".to_owned(),
            daemon_url.as_str().to_owned(),
        );
        self.secret_env.push(session_token);
        self
    }
}

/// An agent that runs in the unit's terminal and reads the messages typed into it.
#[derive(Debug)]
pub struct TerminalLaunch {
    pub spec: LaunchSpec,
    /// Whether the session opens at the input prompt, with no choice screen (folder trust,
    /// update offer) in front of it.
    pub starts_at_prompt: bool,
    pub call_path: CallPath,
    /// Whether two of these programs must not start at the same time: the next one starts once
    /// this one has reported, in its terminal output, a state other than blocked.
    pub starts_alone: bool,
}

/// Whether a terminal program's input line must be inspected on screen before Mellos types
/// into it, so text is not dropped while the program is still loading.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InputReadiness {
    /// Ready as soon as the terminal is open and confirmed.
    Immediate,
    /// `agy` draws its input box while it loads a resumed conversation and drops typed text
    /// until the row directly above the box's upper `─` edge clears its loading indicator.
    AgyInputLine,
}

impl InputReadiness {
    /// Whether the caller must track the terminal screen to evaluate readiness.
    #[must_use]
    pub const fn needs_screen(self) -> bool {
        match self {
            Self::Immediate => false,
            Self::AgyInputLine => true,
        }
    }

    /// Evaluates whether the terminal screen is ready to accept typed text.
    #[must_use]
    pub fn is_ready<S: AsRef<str>>(self, rows: &[S], cursor_row: usize) -> bool {
        match self {
            Self::Immediate => true,
            Self::AgyInputLine => crate::agy::is_input_line_ready(rows, cursor_row),
        }
    }
}

/// How messages that arrive while the agent is already in a turn reach a typed-terminal
/// program.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MidTurnDelivery {
    /// Typed into the terminal's input line, the same way an idle session is woken.
    Typed,
    /// Delivered out-of-band by session hooks (e.g. `agy`'s `PreInvocation` / `Stop` hooks);
    /// Mellos must not paste into the terminal while the program is working and uses typed
    /// calls only to wake an idle session.
    Hooks,
}

/// How the program in a terminal learns that messages wait for its agent.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CallPath {
    /// A line is typed into its input line once `readiness` says the input line accepts text.
    /// `mid_turn` states whether mid-turn messages are handled out-of-band by hooks or typed
    /// as well.
    Typed {
        readiness: InputReadiness,
        mid_turn: MidTurnDelivery,
    },
    /// The program keeps `mellos wait-for-messages` running in the background and reads what
    /// that prints when it ends. Nothing is ever typed.
    Waiter,
}

/// A file of a unit's brief folder, located at `rel_path` (POSIX-style relative path under
/// `brief_folder`, e.g. `"AGENTS.md"`, `"BRIEF.md"`, or `".agents/hooks.json"`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BriefFile {
    pub rel_path: &'static str,
    pub text: String,
}

/// How a unit's agent is run, which decides how messages reach it.
#[derive(Debug)]
pub enum LaunchPlan {
    Terminal(TerminalLaunch),
    CodexAppServer(Box<CodexAppServerLaunch>),
}

/// Capability-driven contract implemented by every Agent CLI adapter.
pub trait AgentAdapter: fmt::Debug + Send + Sync {
    fn kind(&self) -> AgentKind;
    /// Whether the agent has a conversation in `working_dir` that a launch can continue.
    /// `launched_here_before` is what Mellos knows: it started this agent there earlier.
    fn has_conversation_to_continue(&self, working_dir: &Path, launched_here_before: bool) -> bool;
    /// The files placed in `brief_folder` from which a launched program reads `brief` as standing
    /// instructions and any session-scoped hooks invoking `mellos_program`. A compaction of the
    /// conversation leaves them in place. Without any, the brief has to be told to the agent as a
    /// message.
    fn standing_brief(
        &self,
        _brief: &str,
        _mellos_program: &Path,
    ) -> Result<Vec<BriefFile>, AdapterError> {
        Ok(Vec::new())
    }
    fn plan_launch(
        &self,
        request: &LaunchRequest,
        session_token: SecretEnvVar,
    ) -> Result<LaunchPlan, AdapterError>;
}

/// Resolves an `AgentKind` to its concrete adapter using the custom agent registry.
pub fn resolve_adapter(
    kind: &AgentKind,
    custom_registry: &CustomAgentRegistry,
) -> Result<Box<dyn AgentAdapter>, AdapterError> {
    match kind {
        AgentKind::Agy => Ok(Box::new(AgyAdapter::default())),
        AgentKind::Codex => Ok(Box::new(CodexAdapter::default())),
        AgentKind::Claude => Ok(Box::new(ClaudeAdapter::default())),
        AgentKind::Custom(name) => {
            let spec =
                custom_registry
                    .get(name)
                    .ok_or_else(|| AdapterError::UnknownCustomAgent {
                        agent: kind.clone(),
                    })?;
            Ok(Box::new(GenericAdapter::new(spec.clone())))
        }
    }
}
