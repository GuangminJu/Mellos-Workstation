use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use mellos_core::data::node::AgentKind;

use crate::adapter::{
    AdapterError, AgentAdapter, BriefFile, LaunchPlan, LaunchRequest, LaunchSpec, SecretEnvVar,
    SessionStartMode, TerminalLaunch,
};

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
/// or has compacted its conversation, in Git Bash, with the session's inbox (`CLAUDE_CODE_MESSAGING_SOCKET` and
/// `_TOKEN`) in its environment; what it prints is added to what the agent reads.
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

/// The commands Claude runs for this session: at its start it reports its inbox, and at the
/// start and each kind of end of a turn it says what it is doing. A turn ends in `Stop`, in
/// `Interrupt` when Esc cut it short, or in `StopFailure` when a request to the model failed;
/// a session that starts, resumes or is cleared stands at its input line, and one that
/// compacted its conversation asks whether its brief has changed.
fn session_hooks(mellos_program: &Path) -> serde_json::Value {
    let mellos = mellos_program.display().to_string().replace('\\', "/");
    let run = |arguments: &str| {
        serde_json::json!([{ "hooks": [{
            "type": "command",
            "command": format!("\"{mellos}\" {arguments}"),
        }] }])
    };
    let at_input = "report-program-activity at-input";
    serde_json::json!({
        "SessionStart": [
            { "hooks": run("report-claude-inbox")[0]["hooks"] },
            { "matcher": "startup|resume|clear", "hooks": run(at_input)[0]["hooks"] },
            { "matcher": "compact", "hooks": run("report-compaction")[0]["hooks"] },
        ],
        "UserPromptSubmit": run("report-program-activity working"),
        "Stop": run(at_input),
        "Interrupt": run(at_input),
        "StopFailure": run("report-program-activity failed"),
    })
}

fn read_json(path: &Path) -> Option<serde_json::Value> {
    serde_json::from_slice(&fs::read(path).ok()?).ok()
}

fn folder_key(path: &str) -> String {
    path.replace('\\', "/")
        .trim_end_matches('/')
        .to_ascii_lowercase()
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

    fn standing_brief(&self, brief: &str) -> Result<Vec<BriefFile>, AdapterError> {
        Ok(vec![BriefFile {
            name: BRIEF_FILE,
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
            env: BTreeMap::new(),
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
        }))
    }
}
