use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use mellos_core::data::node::AgentKind;

use crate::adapter::{
    AdapterError, AgentAdapter, BriefFile, CallPath, InputReadiness, LaunchPlan, LaunchRequest,
    LaunchSpec, SecretEnvVar, SessionStartMode, TerminalLaunch,
};
use crate::agent_files::{folder_key, read_json};

/// Adapter for the `agy` CLI (flags checked against local `agy --help`, 1.6.0):
/// `--dangerously-skip-permissions` never prompts, and `--conversation <id>` resumes that
/// conversation. `--continue` is not used: in a directory without a conversation it resumes the
/// one of a directory above or below, which is another unit's (tried with 1.6.2). `agy` records
/// the last conversation of each directory in
/// `~/.gemini/antigravity-cli/cache/last_conversations.json`, a JSON object from the directory
/// as Windows spells it to the conversation's id. `--settings` accepts neither `hooks` nor
/// `mcpServers`.
///
/// In a directory it has not seen, `agy` 1.6.1 opens on a "Do you trust the contents of this
/// project?" menu even with `--dangerously-skip-permissions`, and nothing typed into the
/// terminal reaches the agent until a person answers it. The answer is the `trustedWorkspaces`
/// setting, which matches only the directory spelled the way Windows reports it (backslashes);
/// given through `--settings` it applies to this session and is not saved.
///
/// `agy` reads `AGENTS.md` and `GEMINI.md` of every workspace folder as standing rules, at the
/// start of each turn, and a compaction leaves them in place (tried with 1.6.2); a folder given
/// with `--add-dir` is a workspace folder for this session.
///
/// `agy` 1.6.2 reads `~/.gemini/antigravity-cli/cache/onboarding.json` once at its start and
/// replaces the file right after it has signed in, before it first reports itself idle. One
/// that reads while another replaces is refused the file and stops at the guide for first use,
/// so its starts must not overlap. It reports itself idle before the conversation it resumes
/// is loaded, and while it loads, Enter empties the input line and nothing is sent.
#[derive(Debug, Clone)]
pub struct AgyAdapter {
    program: PathBuf,
    home: Option<PathBuf>,
}

/// `agy` reports whether it is idle, working or stopped on a question (OSC 7501) only to a
/// terminal that answers its support check, or when this is `on` (1.4.0 and later).
const STATUS_REPORTS: &str = "AGY_CLI_OSC7501";

/// `agy` writes "Loading conversation..." letter by letter.
const LOADING: &str = "Loading conv";

const RULE_FILES: [&str; 2] = ["AGENTS.md", "GEMINI.md"];
/// `agy` cuts a longer rule file off.
const RULE_FILE_BYTES: usize = 24_000;
const CONTINUED: &str = "# Mellos session brief, continued from AGENTS.md\n\n";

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

    fn standing_brief(&self, brief: &str) -> Result<Vec<BriefFile>, AdapterError> {
        let parts = in_two_rule_files(brief).ok_or_else(|| AdapterError::BriefTooLong {
            agent: self.kind(),
            bytes: brief.len(),
            files: RULE_FILES.len(),
            file_bytes: RULE_FILE_BYTES,
        })?;
        Ok(RULE_FILES
            .into_iter()
            .zip(parts)
            .map(|(name, text)| BriefFile { name, text })
            .collect())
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
        args.push(serde_json::json!({ "trustedWorkspaces": trusted }).to_string());

        let spec = LaunchSpec {
            agent: AgentKind::Agy,
            program: self.program.clone(),
            args,
            working_dir: request.working_dir.clone(),
            env: BTreeMap::from([(STATUS_REPORTS.to_owned(), "on".to_owned())]),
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
            },
            starts_alone: true,
        }))
    }
}
