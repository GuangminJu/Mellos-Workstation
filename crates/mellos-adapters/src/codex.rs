use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use mellos_core::data::node::AgentKind;

use crate::adapter::{
    AdapterError, AgentAdapter, LaunchRequest, LaunchSpec, SecretEnvVar, SessionStartMode,
};

/// Adapter for the `codex` CLI (flags checked against local `codex --help`, 0.159.2):
/// `--dangerously-bypass-approvals-and-sandbox` never prompts. `resume --last` picks the most recent
/// session of the current directory (`--all` would disable that filter).
/// `--no-daemon` keeps each hosted node isolated under its ConPTY Job Object and prevents
/// Windows elevated (`High` integrity) launch failures against a non-elevated background server.
/// `--no-alt-screen` keeps the conversation in the hosting terminal's scrollback.
/// `-c check_for_update_on_startup=false` is a per-launch override; Codex runs with the user's
/// own `CODEX_HOME`, so its login and config stay the user's.
#[derive(Debug, Clone)]
pub struct CodexAdapter {
    program: PathBuf,
}

impl Default for CodexAdapter {
    fn default() -> Self {
        Self {
            program: PathBuf::from("codex"),
        }
    }
}

impl CodexAdapter {
    #[must_use]
    pub const fn new(program: PathBuf) -> Self {
        Self { program }
    }
}

/// Resolves a Windows npm `.ps1` wrapper to an executable command suitable for `CreateProcess`/ConPTY.
#[must_use]
pub fn resolve_windows_codex_command(program: &Path) -> (PathBuf, Vec<String>) {
    let is_ps1 = program
        .extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| ext.eq_ignore_ascii_case("ps1"));

    if !is_ps1 {
        return (program.to_path_buf(), Vec::new());
    }

    let sibling_cmd = program.with_extension("cmd");
    if sibling_cmd.exists() {
        return (sibling_cmd, Vec::new());
    }

    (
        PathBuf::from("powershell.exe"),
        vec![
            "-NoProfile".to_owned(),
            "-ExecutionPolicy".to_owned(),
            "Bypass".to_owned(),
            "-File".to_owned(),
            program.display().to_string(),
        ],
    )
}

impl AgentAdapter for CodexAdapter {
    fn kind(&self) -> AgentKind {
        AgentKind::Codex
    }

    fn has_conversation_to_continue(
        &self,
        _working_dir: &Path,
        launched_here_before: bool,
    ) -> bool {
        launched_here_before
    }

    /// Codex reviews changed hooks and offers updates when it starts, also when it continues
    /// a conversation.
    fn starts_at_prompt(&self, _working_dir: &Path, _start_mode: SessionStartMode) -> bool {
        false
    }

    fn reads_brief_file(&self) -> bool {
        false
    }

    fn build_interactive_launch(
        &self,
        request: &LaunchRequest,
        session_token: SecretEnvVar,
    ) -> Result<LaunchSpec, AdapterError> {
        let (program, mut args) = resolve_windows_codex_command(&self.program);
        if request.start_mode == SessionStartMode::ContinueLastInDir {
            args.push("resume".to_owned());
            args.push("--last".to_owned());
        }
        // Always run standalone under the node's ConPTY Job Object; on Windows elevated
        // processes fail to connect to a non-elevated shared Codex background server.
        args.push("--no-daemon".to_owned());
        // Codex otherwise takes the whole screen and the mouse wheel; inline, its history goes
        // to the terminal's own scrollback, which the wheel and the scrollbar move through.
        args.push("--no-alt-screen".to_owned());
        args.push("-C".to_owned());
        args.push(request.working_dir.display().to_string());
        // Otherwise Codex can open on an update menu whose default runs `npm install -g`.
        args.push("-c".to_owned());
        args.push("check_for_update_on_startup=false".to_owned());
        args.push("--dangerously-bypass-approvals-and-sandbox".to_owned());

        let spec = LaunchSpec {
            agent: AgentKind::Codex,
            program,
            args,
            working_dir: request.working_dir.clone(),
            env: BTreeMap::new(),
            secret_env: Vec::new(),
        };
        Ok(spec.with_mellos_env(
            &request.node_id,
            &request.launch_id,
            &request.daemon_url,
            session_token,
        ))
    }
}
