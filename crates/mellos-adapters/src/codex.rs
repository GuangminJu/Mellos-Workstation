use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use mellos_core::data::node::AgentKind;

use crate::adapter::{
    AdapterError, AgentAdapter, LaunchPlan, LaunchRequest, LaunchSpec, SecretEnvVar,
};
use crate::codex_app_server::{ServerAddress, ThreadId};

/// The Codex terminal program reads the token of its app server from this variable.
const SERVER_TOKEN_ENV: &str = "MELLOS_CODEX_SERVER_TOKEN";

/// Adapter for the `codex` CLI (flags checked against local `codex --help`, 0.179.0). A unit's
/// conversation is held by a Codex app server of its own, started by Mellos; the unit's
/// terminal runs Codex attached to that server (`--remote`), so the BOSS works in the usual
/// Codex screen while Mellos says the messages of other units to the server, which takes them
/// into the turn the agent is in. The commands the agent runs are the server's children, so
/// the `MELLOS_*` environment goes to the server.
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

/// The two programs of a Codex unit, still without the secret that lets only the unit's own
/// terminal and Mellos talk to its server.
#[derive(Debug)]
pub struct CodexAppServerLaunch {
    server: LaunchSpec,
    terminal: LaunchSpec,
}

impl CodexAppServerLaunch {
    /// Makes the server accept only connections that present `token`, whose SHA-256 digest
    /// in hex is `token_sha256_hex`, and hands the token to the terminal program.
    pub fn secured_with(
        mut self,
        token: &str,
        token_sha256_hex: &str,
    ) -> Result<(LaunchSpec, CodexTerminalLaunch), AdapterError> {
        self.server.args.extend([
            "--ws-auth".to_owned(),
            "capability-token".to_owned(),
            "--ws-token-sha256".to_owned(),
            token_sha256_hex.to_owned(),
        ]);
        self.terminal
            .secret_env
            .push(SecretEnvVar::new(SERVER_TOKEN_ENV, token)?);
        Ok((self.server, CodexTerminalLaunch(self.terminal)))
    }
}

/// The Codex terminal program of a unit, waiting to learn which thread of which server it shows.
#[derive(Debug)]
pub struct CodexTerminalLaunch(LaunchSpec);

impl CodexTerminalLaunch {
    #[must_use]
    pub fn showing(self, server: &ServerAddress, thread: &ThreadId) -> LaunchSpec {
        let mut spec = self.0;
        spec.args.extend([
            "resume".to_owned(),
            thread.as_str().to_owned(),
            "--remote".to_owned(),
            server.as_str().to_owned(),
            "--remote-auth-token-env".to_owned(),
            SERVER_TOKEN_ENV.to_owned(),
            // Codex otherwise takes the whole screen and the mouse wheel; inline, its history
            // goes to the terminal's own scrollback, which the wheel and the scrollbar move
            // through.
            "--no-alt-screen".to_owned(),
            // Otherwise Codex can open on an update menu whose default runs `npm install -g`.
            "-c".to_owned(),
            "check_for_update_on_startup=false".to_owned(),
        ]);
        spec
    }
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

    fn plan_launch(
        &self,
        request: &LaunchRequest,
        session_token: SecretEnvVar,
    ) -> Result<LaunchPlan, AdapterError> {
        let (program, prefix_args) = resolve_windows_codex_command(&self.program);
        let program_with = |args: Vec<String>| LaunchSpec {
            agent: AgentKind::Codex,
            program: program.clone(),
            args: prefix_args.iter().cloned().chain(args).collect(),
            working_dir: request.working_dir.clone(),
            env: BTreeMap::new(),
            secret_env: Vec::new(),
        };
        let server = program_with(vec![
            "app-server".to_owned(),
            "--listen".to_owned(),
            // Port 0: the system picks a free one, and the server prints it when it is ready.
            "ws://127.0.0.1:0".to_owned(),
            "-c".to_owned(),
            "check_for_update_on_startup=false".to_owned(),
        ])
        .with_mellos_env(
            &request.node_id,
            &request.launch_id,
            &request.daemon_url,
            session_token,
        );
        Ok(LaunchPlan::CodexAppServer(CodexAppServerLaunch {
            server,
            terminal: program_with(Vec::new()),
        }))
    }
}
