use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use mellos_core::data::node::AgentKind;

use crate::adapter::{
    AdapterError, AgentAdapter, LaunchPlan, LaunchRequest, LaunchSpec, SecretEnvVar,
};
use crate::codex_app_server::{ServerAddress, ThreadId};

/// The Codex terminal program reads the token of its app server from this variable.
const SERVER_TOKEN_ENV: &str = "MELLOS_CODEX_SERVER_TOKEN";

/// Codex keeps its list of conversations in the folder this variable names, in place of
/// `CODEX_HOME`. The Codex desktop app shows, and carries to the user's other devices, the
/// conversations in the list under `CODEX_HOME` (seen with app 26.1215 and Codex 0.179.0: a
/// conversation begun with this variable set was missing from the app, one begun without it was
/// there). The conversation files themselves stay under `CODEX_HOME` either way.
const INDEX_DIR_ENV: &str = "CODEX_SQLITE_HOME";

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

/// The list of conversations the Codex units outside the user's Codex app share.
#[derive(Debug)]
pub struct PrivateCodexIndex {
    dir: PathBuf,
    program: PathBuf,
    args: Vec<String>,
    working_dir: PathBuf,
}

impl PrivateCodexIndex {
    #[must_use]
    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// A Codex app server that keeps its list here. A server that finds no list builds one
    /// before it listens, so the list is complete once this one says where it listens.
    #[must_use]
    pub fn builder(&self) -> LaunchSpec {
        LaunchSpec {
            agent: AgentKind::Codex,
            program: self.program.clone(),
            args: self.args.clone(),
            working_dir: self.working_dir.clone(),
            env: index_env(&self.dir),
            secret_env: Vec::new(),
        }
    }
}

fn index_env(dir: &Path) -> BTreeMap<String, String> {
    BTreeMap::from([(INDEX_DIR_ENV.to_owned(), dir.display().to_string())])
}

/// The two programs of a Codex unit, still without the secret that lets only the unit's own
/// terminal and Mellos talk to its server.
#[derive(Debug)]
pub struct CodexAppServerLaunch {
    server: LaunchSpec,
    terminal: LaunchSpec,
    private_index: Option<PrivateCodexIndex>,
}

impl CodexAppServerLaunch {
    /// Set when the unit's programs keep their list of conversations apart from the user's.
    #[must_use]
    pub const fn private_index(&self) -> Option<&PrivateCodexIndex> {
        self.private_index.as_ref()
    }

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
            env: request
                .private_codex_index
                .as_deref()
                .map(index_env)
                .unwrap_or_default(),
            secret_env: Vec::new(),
        };
        let server_args = || {
            vec![
                "app-server".to_owned(),
                "--listen".to_owned(),
                // Port 0: the system picks a free one, and the server prints it when it is
                // ready.
                "ws://127.0.0.1:0".to_owned(),
                "-c".to_owned(),
                "check_for_update_on_startup=false".to_owned(),
            ]
        };
        let private_index = request
            .private_codex_index
            .as_ref()
            .map(|dir| PrivateCodexIndex {
                dir: dir.clone(),
                program: program.clone(),
                args: prefix_args.iter().cloned().chain(server_args()).collect(),
                working_dir: request.working_dir.clone(),
            });
        let server = program_with(server_args()).with_mellos_env(
            &request.node_id,
            &request.launch_id,
            &request.daemon_url,
            session_token,
        );
        Ok(LaunchPlan::CodexAppServer(Box::new(CodexAppServerLaunch {
            server,
            terminal: program_with(Vec::new()),
            private_index,
        })))
    }
}
