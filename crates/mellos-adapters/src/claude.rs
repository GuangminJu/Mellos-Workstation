use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use mellos_core::data::node::AgentKind;

use crate::adapter::{
    AdapterError, AgentAdapter, BriefFile, CallPath, LaunchPlan, LaunchRequest, LaunchSpec,
    SecretEnvVar, SessionStartMode, TerminalLaunch,
};
use crate::agent_files::{folder_key, read_json};

/// Adapter for the `claude` CLI (flags checked against local `claude --help`):
/// `--permission-mode bypassPermissions` never prompts, `--continue` resumes the most recent
/// conversation in the current directory, `--append-system-prompt-file` adds a file's text to
/// the system prompt of a fresh and of a continued session alike, `--settings` takes settings
/// for this session only.
///
/// Claude keeps the system prompt of a conversation's first request and sends it again after a
/// resume even when the file reads differently by then; `--system-prompt-snapshot off` makes
/// each launch read the file. A running session does not read it again, not even when it
/// compacts the conversation (tried with 2.1), so a `SessionStart` hook with the matcher
/// `compact` tells it when the brief has changed. Claude cuts what a hook prints at 10,000
/// characters, less than most briefs, so the hook names the folder instead of printing them.
///
/// A `SessionStart` hook is a command Claude runs when a session starts, resumes, is cleared
/// or has compacted its conversation, in Git Bash; what it prints is added to what the agent
/// reads.
///
/// A hook with `asyncRewake` runs beside the session, and when it exits with code 2 Claude
/// reads its error output: a session at its input line starts a turn with it, a working one has
/// it in its next request (tried with 2.1.355, also with Esc pressed right after it). Claude ends
/// the hooks still running when it exits.
///
/// Claude also has an inbox that other programs can post to with the session's own token. It is
/// not used: of sessions started many at once, some took such a message for one of another
/// session and held it for the person to allow (seen with 2.1.353 and 2.1.355; why is unknown).
///
/// Claude Code 2.1 opens a fresh session at the input prompt when two things are on record in
/// the person's own Claude files; otherwise it opens on a menu whose default is "No, exit":
/// - `~/.claude.json` has `projects.<dir>.hasTrustDialogAccepted` for the directory or one
///   above it (keys use forward slashes, and the drive letter's case varies);
/// - `~/.claude/settings.json` has `skipDangerousModePermissionPrompt`, the accepted warning
///   of bypass mode.
///
/// Claude writes a conversation as a `.jsonl` file in `~/.claude/projects/<folder>`, where the
/// folder is the directory's path with every character that is not an ASCII letter or digit
/// turned into `-` (`D:\GTA7\Simulation` is `D--GTA7-Simulation`), and only once the first
/// message is sent. `--continue` in a directory without one exits with code 1.
#[derive(Debug, Clone)]
pub struct ClaudeAdapter {
    program: PathBuf,
    home: Option<PathBuf>,
}

const BRIEF_FILE: &str = "BRIEF.md";

/// Claude ends a background hook after this many seconds. It keeps time in milliseconds in a
/// 32-bit number, which allows 24 days.
const WAITER_SECONDS: u32 = 2_000_000;

/// From how many tokens on Claude asks, before it continues an old conversation, whether to go
/// on from a summary; the unit would stand at that question unseen. Not in Claude's documents;
/// tried with 2.1.355. A unit goes on with its whole conversation.
const RESUME_QUESTION_TOKENS: &str = "CLAUDE_CODE_RESUME_TOKEN_THRESHOLD";

/// Quotes `program` as a single POSIX shell word (Claude runs hook commands in Git Bash).
/// Replacing `\` with `/` gives Git Bash a native Windows path while single quotes suppress
/// expansion of spaces, `$`, backticks, `"`, and other shell metacharacters.
fn shell_quote_program(program: &Path) -> String {
    let normalized = program.display().to_string().replace('\\', "/");
    let mut quoted = String::with_capacity(normalized.len() + 2);
    quoted.push('\'');
    for ch in normalized.chars() {
        if ch == '\'' {
            quoted.push_str("'\\''");
        } else {
            quoted.push(ch);
        }
    }
    quoted.push('\'');
    quoted
}

/// The commands Claude runs for this session. At the start and each kind of end of a turn it
/// says what it is doing. A turn ends in `Stop`, in
/// `Interrupt` when Esc cut it short, or in `StopFailure` when a request to the model failed;
/// a session that starts, resumes or is cleared stands at its input line, and one that
/// compacted its conversation asks whether its brief has changed.
///
/// At each of these moments, and after the agent has read its messages, it also starts a command
/// that waits in the background until messages wait for the agent. The newest one counts, so one
/// is there whatever became of the last. Esc starts none: Claude ignores `asyncRewake`
/// there, and the agent is not called before its next turn begins, which starts one.
fn session_hooks(mellos_program: &Path) -> serde_json::Value {
    let mellos = shell_quote_program(mellos_program);
    let run = |arguments: &str| {
        serde_json::json!([{ "hooks": [{
            "type": "command",
            "command": format!("{mellos} {arguments}"),
        }] }])
    };
    let wait = |turn: &str| {
        serde_json::json!({
            "type": "command",
            "command": format!("{mellos} wait-for-messages {turn}"),
            "asyncRewake": true,
            "timeout": WAITER_SECONDS,
        })
    };
    let wait_after = |rule: &str| {
        let mut waiter = wait("turn-runs");
        waiter["if"] = rule.into();
        waiter
    };
    let at_input = "report-program-activity at-input";
    serde_json::json!({
        "SessionStart": [
            { "hooks": [wait("turn-ended")] },
            { "matcher": "startup|resume|clear", "hooks": run(at_input)[0]["hooks"] },
            { "matcher": "compact", "hooks": run("report-compaction")[0]["hooks"] },
        ],
        "UserPromptSubmit": [
            run("report-program-activity working")[0],
            { "hooks": [wait("turn-runs")] },
        ],
        "PostToolUse": [{
            "matcher": "Bash|PowerShell",
            "hooks": [
                wait_after("Bash(*mellos* inbox*)"),
                wait_after("PowerShell(*mellos* inbox*)"),
            ],
        }],
        "Stop": [run(at_input)[0], { "hooks": [wait("turn-ended")] }],
        "Interrupt": run("report-program-activity interrupted"),
        "StopFailure": [
            run("report-program-activity failed")[0],
            { "hooks": [wait("turn-broken-off")] },
        ],
    })
}

#[must_use]
pub fn claude_project_folder(working_dir: &Path) -> String {
    working_dir
        .to_string_lossy()
        .chars()
        .map(|ch| if ch.is_ascii_alphanumeric() { ch } else { '-' })
        .collect()
}

#[must_use]
pub fn claude_trusts_folder(claude_json: &serde_json::Value, working_dir: &Path) -> bool {
    let dir = folder_key(&working_dir.to_string_lossy());
    claude_json["projects"].as_object().is_some_and(|projects| {
        projects.iter().any(|(folder, project)| {
            let folder = folder_key(folder);
            project["hasTrustDialogAccepted"] == true
                && (dir == folder || dir.starts_with(&format!("{folder}/")))
        })
    })
}

impl Default for ClaudeAdapter {
    fn default() -> Self {
        Self {
            program: PathBuf::from("claude"),
            home: std::env::var_os("USERPROFILE").map(PathBuf::from),
        }
    }
}

impl ClaudeAdapter {
    #[must_use]
    pub const fn new(program: PathBuf, home: Option<PathBuf>) -> Self {
        Self { program, home }
    }

    #[must_use]
    pub fn with_home(home: PathBuf) -> Self {
        Self {
            program: PathBuf::from("claude"),
            home: Some(home),
        }
    }

    /// Claude asks to trust a new folder and to accept its bypass mode once; a continued
    /// conversation has been past both.
    fn starts_at_prompt(&self, working_dir: &Path, start_mode: SessionStartMode) -> bool {
        if start_mode == SessionStartMode::ContinueLastInDir {
            return true;
        }
        let Some(home) = &self.home else {
            return false;
        };
        let bypass_accepted = read_json(&home.join(".claude").join("settings.json"))
            .is_some_and(|settings| settings["skipDangerousModePermissionPrompt"] == true);
        bypass_accepted
            && read_json(&home.join(".claude.json"))
                .is_some_and(|claude_json| claude_trusts_folder(&claude_json, working_dir))
    }
}

impl AgentAdapter for ClaudeAdapter {
    fn kind(&self) -> AgentKind {
        AgentKind::Claude
    }

    fn has_conversation_to_continue(
        &self,
        working_dir: &Path,
        _launched_here_before: bool,
    ) -> bool {
        self.home.as_ref().is_some_and(|home| {
            let conversations = home
                .join(".claude")
                .join("projects")
                .join(claude_project_folder(working_dir));
            fs::read_dir(conversations).is_ok_and(|entries| {
                entries
                    .flatten()
                    .any(|entry| entry.path().extension().is_some_and(|ext| ext == "jsonl"))
            })
        })
    }

    fn standing_brief(
        &self,
        brief: &str,
        _mellos_program: &Path,
    ) -> Result<Vec<BriefFile>, AdapterError> {
        Ok(vec![BriefFile {
            rel_path: BRIEF_FILE,
            text: brief.to_owned(),
        }])
    }

    fn plan_launch(
        &self,
        request: &LaunchRequest,
        session_token: SecretEnvVar,
    ) -> Result<LaunchPlan, AdapterError> {
        let mut args = vec![
            "--permission-mode".to_owned(),
            "bypassPermissions".to_owned(),
            "--append-system-prompt-file".to_owned(),
            request.brief_folder.join(BRIEF_FILE).display().to_string(),
            "--system-prompt-snapshot".to_owned(),
            "off".to_owned(),
        ];
        if let Some(model) = &request.model {
            args.push("--model".to_owned());
            args.push(model.as_str().to_owned());
        }
        if request.start_mode == SessionStartMode::ContinueLastInDir {
            args.push("--continue".to_owned());
        }
        args.push("--settings".to_owned());
        args.push(
            serde_json::json!({ "hooks": session_hooks(&request.mellos_program) }).to_string(),
        );

        let spec = LaunchSpec {
            agent: AgentKind::Claude,
            program: self.program.clone(),
            args,
            working_dir: request.working_dir.clone(),
            env: BTreeMap::from([(RESUME_QUESTION_TOKENS.to_owned(), "1000000000".to_owned())]),
            secret_env: Vec::new(),
        };
        Ok(LaunchPlan::Terminal(TerminalLaunch {
            spec: spec.with_mellos_env(
                &request.node_id,
                &request.launch_id,
                &request.daemon_url,
                session_token,
            ),
            starts_at_prompt: self.starts_at_prompt(&request.working_dir, request.start_mode),
            call_path: CallPath::Waiter,
            starts_alone: false,
        }))
    }
}
