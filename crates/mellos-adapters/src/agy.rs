use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use mellos_core::data::node::AgentKind;
use mellos_core::rules::unit_files::{AGY_CONVERSATION_FILE_NAME, MELLOS_DIR_NAME};

use crate::adapter::{
    AdapterError, AgentAdapter, BriefFile, CallPath, InputReadiness, LaunchPlan, LaunchRequest,
    LaunchSpec, MidTurnDelivery, SecretEnvVar, SessionStartMode, TerminalLaunch,
};
use crate::agent_files::{folder_key, read_json};

/// Adapter for the `agy` CLI (flags verified against local `agy 1.6.4`):
/// `--dangerously-skip-permissions` never prompts, and `--conversation <id>` resumes that
/// conversation. `--continue` is not used: in a directory without a conversation it resumes the
/// one of a directory above or below, which is another unit's (tried with 1.6.2). Resumption
/// checks `<working_dir>/.mellos/agy-conversation` first and falls back to `agy`'s own
/// `~/.gemini/antigravity-cli/cache/last_conversations.json`.
///
/// In a directory it has not seen, `agy` opens on a "Do you trust the contents of this
/// project?" menu even with `--dangerously-skip-permissions`. Passing `trustedWorkspaces`
/// (with Windows backslashes) through `--settings` applies for this session only without editing
/// `~/.gemini/antigravity-cli/settings.json`. `--settings` also injects a `title` command
/// (`<mellos> report-agy-state`) so `agy` pushes structured out-of-band state JSON to Mellos
/// without touching the user's `queuedMessages` preference or disk config.
///
/// `agy` reads `AGENTS.md`, `GEMINI.md`, and `.agents/hooks.json` from any folder added via
/// `--add-dir` silently (verified with 1.6.4). `AGENTS.md` and `GEMINI.md` carry the standing
/// session brief across turns and compactions, while `.agents/hooks.json` runs `PreInvocation`
/// and `Stop` hooks to deliver mid-turn messages without pasting into the terminal input line.
///
/// `agy` 1.6.4 retries Windows local state file reads on contention, so concurrent unit starts
/// no longer need to be serialized (`starts_alone: false`). It still reports itself idle before
/// a resumed conversation finishes loading, so idle typed wakeups wait until `is_input_line_ready`
/// confirms the loading banner above the input box has cleared.
#[derive(Debug, Clone)]
pub struct AgyAdapter {
    program: PathBuf,
    home: Option<PathBuf>,
}

/// `agy` reports whether it is idle, working or stopped on a question (OSC 7501) only to a
/// terminal that answers its support check, or when this is `on` (1.4.0 and later).
const STATUS_REPORTS: &str = "AGY_CLI_OSC7501";
/// Omit titles and message previews from OSC 7501 so PTY traffic stays minimal.
const STATUS_REPORT_MESSAGES: &str = "AGY_CLI_OSC7501_MESSAGES";
/// Suppress background auto-update checks and file-lock races during multi-unit launches.
const DISABLE_AUTO_UPDATE: &str = "AGY_CLI_DISABLE_AUTO_UPDATE";

/// `agy` writes "Loading conversation..." letter by letter.
const LOADING: &str = "Loading conv";

const RULE_FILES: [&str; 2] = ["AGENTS.md", "GEMINI.md"];
const HOOKS_FILE: &str = ".agents/hooks.json";
pub const HOOK_TIMEOUT_SECONDS: u64 = 5;
/// `agy` cuts a longer rule file off.
const RULE_FILE_BYTES: usize = 24_000;
const CONTINUED: &str = "# Mellos session brief, continued from AGENTS.md\n\n";

/// Formats a Windows `cmd /c` command line invoking `program` with `arguments`, as `agy` runs
/// both `--settings` `title` commands and `.agents/hooks.json` command hooks through `cmd /c`.
fn cmd_command(program: &Path, arguments: &str) -> String {
    let windows_path = program.display().to_string().replace('/', "\\");
    let escaped = windows_path.replace('"', "\"\"");
    format!("\"{escaped}\" {arguments}")
}

/// Builds `.agents/hooks.json` for `brief_folder`, delivering mid-turn messages via `agy-hook`
/// without pasting into the terminal input box.
fn agy_hooks_json(mellos_program: &Path) -> String {
    let hook = |arguments: &str| {
        serde_json::json!({
            "type": "command",
            "command": cmd_command(mellos_program, arguments),
            "timeout": HOOK_TIMEOUT_SECONDS,
        })
    };
    serde_json::json!({
        "mellos": {
            "PreInvocation": [hook("agy-hook pre-invocation")],
            "Stop": [hook("agy-hook stop")],
        }
    })
    .to_string()
}

fn recorded_conversation(working_dir: &Path) -> Option<String> {
    for path in [
        working_dir
            .join(MELLOS_DIR_NAME)
            .join(AGY_CONVERSATION_FILE_NAME),
        working_dir.join(AGY_CONVERSATION_FILE_NAME),
    ] {
        if let Ok(raw) = fs::read_to_string(path) {
            let id = raw.trim();
            if !id.is_empty() {
                return Some(id.to_owned());
            }
        }
    }
    None
}

/// `brief` in two parts that each fit a rule file, parted at the end of a line.
fn in_two_rule_files(brief: &str) -> Option<[String; 2]> {
    if brief.len() <= RULE_FILE_BYTES {
        return Some([brief.to_owned(), String::new()]);
    }
    let line_end = brief.as_bytes()[..RULE_FILE_BYTES]
        .iter()
        .rposition(|byte| *byte == b'\n')?;
    let (first, rest) = brief.split_at(line_end + 1);
    let second = format!("{CONTINUED}{rest}");
    (second.len() <= RULE_FILE_BYTES).then(|| [first.to_owned(), second])
}

impl Default for AgyAdapter {
    fn default() -> Self {
        Self {
            program: PathBuf::from("agy"),
            home: std::env::var_os("USERPROFILE").map(PathBuf::from),
        }
    }
}

impl AgyAdapter {
    #[must_use]
    pub const fn new(program: PathBuf, home: Option<PathBuf>) -> Self {
        Self { program, home }
    }

    #[must_use]
    pub fn with_home(home: PathBuf) -> Self {
        Self {
            program: PathBuf::from("agy"),
            home: Some(home),
        }
    }

    fn last_conversation(&self, working_dir: &Path) -> Option<String> {
        if let Some(recorded) = recorded_conversation(working_dir) {
            return Some(recorded);
        }
        let record = self
            .home
            .as_ref()?
            .join(".gemini/antigravity-cli/cache/last_conversations.json");
        agy_conversation_of(&read_json(&record)?, working_dir)
    }
}

/// Whether `agy`'s input line is ready to accept typed text: the row holding the cursor has
/// text on it (the prompt), and the row directly above the input box's upper `─` edge does not
/// show `agy`'s conversation-loading indicator (`Loading conv`).
///
/// Only the single row directly above the box's upper edge counts, because the conversation
/// above it may hold arbitrary text.
#[must_use]
pub fn is_input_line_ready<S: AsRef<str>>(rows: &[S], cursor_row: usize) -> bool {
    if rows
        .get(cursor_row)
        .is_none_or(|row| row.as_ref().trim().is_empty())
    {
        return false;
    }
    let above_box = rows[..cursor_row]
        .iter()
        .rposition(|row| is_box_edge(row.as_ref()))
        .and_then(|edge| rows[..edge].last());
    !above_box.is_some_and(|row| row.as_ref().contains(LOADING))
}

fn is_box_edge(row: &str) -> bool {
    let row = row.trim();
    !row.is_empty() && row.chars().all(|ch| ch == '─')
}

/// The conversation that `last_conversations`, `agy`'s record of them, has for exactly
/// `working_dir`.
#[must_use]
pub fn agy_conversation_of(
    last_conversations: &serde_json::Value,
    working_dir: &Path,
) -> Option<String> {
    let dir = folder_key(&working_dir.to_string_lossy());
    last_conversations
        .as_object()?
        .iter()
        .find(|(folder, _)| folder_key(folder) == dir)
        .and_then(|(_, id)| id.as_str())
        .map(str::to_owned)
}

impl AgentAdapter for AgyAdapter {
    fn kind(&self) -> AgentKind {
        AgentKind::Agy
    }

    fn has_conversation_to_continue(
        &self,
        working_dir: &Path,
        _launched_here_before: bool,
    ) -> bool {
        self.last_conversation(working_dir).is_some()
    }

    fn standing_brief(
        &self,
        brief: &str,
        mellos_program: &Path,
    ) -> Result<Vec<BriefFile>, AdapterError> {
        let parts = in_two_rule_files(brief).ok_or_else(|| AdapterError::BriefTooLong {
            agent: self.kind(),
            bytes: brief.len(),
            files: RULE_FILES.len(),
            file_bytes: RULE_FILE_BYTES,
        })?;
        let mut files: Vec<BriefFile> = RULE_FILES
            .into_iter()
            .zip(parts)
            .map(|(rel_path, text)| BriefFile { rel_path, text })
            .collect();
        files.push(BriefFile {
            rel_path: HOOKS_FILE,
            text: agy_hooks_json(mellos_program),
        });
        Ok(files)
    }

    fn plan_launch(
        &self,
        request: &LaunchRequest,
        session_token: SecretEnvVar,
    ) -> Result<LaunchPlan, AdapterError> {
        let mut args = vec![
            "--no-server".to_owned(),
            "--dangerously-skip-permissions".to_owned(),
        ];
        if let Some(model) = &request.model {
            args.push("--model".to_owned());
            args.push(model.as_str().to_owned());
        }
        if request.start_mode == SessionStartMode::ContinueLastInDir {
            let conversation = self
                .last_conversation(&request.working_dir)
                .ok_or_else(|| AdapterError::ContinueUnsupported { agent: self.kind() })?;
            args.push("--conversation".to_owned());
            args.push(conversation);
        }
        args.push("--add-dir".to_owned());
        args.push(request.brief_folder.display().to_string());
        let trusted = [&request.working_dir, &request.brief_folder]
            .map(|folder| folder.display().to_string().replace('/', "\\"));
        args.push("--settings".to_owned());
        args.push(
            serde_json::json!({
                "trustedWorkspaces": trusted,
                "title": {
                    "type": "command",
                    "command": cmd_command(&request.mellos_program, "report-agy-state"),
                },
            })
            .to_string(),
        );

        let spec = LaunchSpec {
            agent: AgentKind::Agy,
            program: self.program.clone(),
            args,
            working_dir: request.working_dir.clone(),
            env: BTreeMap::from([
                (STATUS_REPORTS.to_owned(), "on".to_owned()),
                (STATUS_REPORT_MESSAGES.to_owned(), "brief".to_owned()),
                (DISABLE_AUTO_UPDATE.to_owned(), "1".to_owned()),
            ]),
            secret_env: Vec::new(),
        };
        Ok(LaunchPlan::Terminal(TerminalLaunch {
            spec: spec.with_mellos_env(
                &request.node_id,
                &request.launch_id,
                &request.daemon_url,
                session_token,
            ),
            starts_at_prompt: true,
            call_path: CallPath::Typed {
                readiness: InputReadiness::AgyInputLine,
                mid_turn: MidTurnDelivery::Hooks,
            },
            starts_alone: false,
        }))
    }
}
