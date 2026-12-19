use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use mellos_core::data::node::AgentKind;
use mellos_core::data::paths::RelFilePath;

use crate::adapter::{
    AdapterError, AgentAdapter, EphemeralFile, HeadlessReviewRequest, LaunchRequest, LaunchSpec,
    SecretEnvVar, SessionStartMode,
};
use crate::capabilities::AdapterCapabilities;

/// Adapter for the `codex` CLI (flags checked against local `codex --help`, 0.159.2):
/// `--dangerously-bypass-approvals-and-sandbox` never prompts; with the sandbox on,
/// `-a never -s workspace-write` never prompts either. `resume --last` picks the most recent
/// session of the current directory (`--all` would disable that filter). Codex runs with the
/// user's own `CODEX_HOME`, so its login is the user's.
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

/// Formats a filesystem path as a TOML value for `codex -c` overrides.
///
/// Uses a TOML single-quoted literal string (`'...'`) whenever the path has no single quotes or
/// control chars so Windows backslashes and spaces pass intact through both `codex.exe` and the
/// npm `codex.cmd` batch shim without double-quote splitting.
fn encode_toml_string_for_codex(raw: &str) -> String {
    if !raw.contains('\'') && !raw.chars().any(char::is_control) {
        format!("'{raw}'")
    } else {
        toml::Value::String(raw.to_owned()).to_string()
    }
}

impl AgentAdapter for CodexAdapter {
    fn kind(&self) -> AgentKind {
        AgentKind::Codex
    }

    fn capabilities(&self) -> AdapterCapabilities {
        AdapterCapabilities {
            continue_last_in_dir: true,
            headless: true,
            sandbox: true,
            mcp_via_launch_flag: true,
            supports_bracketed_paste: true,
        }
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
        args.push("-C".to_owned());
        args.push(request.working_dir.display().to_string());
        if request.sandbox {
            args.extend(["-a", "never", "-s", "workspace-write"].map(str::to_owned));
        } else {
            args.push("--dangerously-bypass-approvals-and-sandbox".to_owned());
        }
        if let Some(mcp) = &request.mcp_bridge {
            // Verified empirically on local codex 0.159.2 (`codex.exe` and `codex.cmd`):
            // `-c mcp_servers.mellos.*` registers the stdio MCP server per launch without
            // mutating `CODEX_HOME`, preserving the user's real Codex login. Only env var
            // *names* are listed in `env_vars`; the secret `MELLOS_TOKEN` value stays solely
            // in the process environment.
            let bin_toml = encode_toml_string_for_codex(&mcp.mellos_bin.display().to_string());
            args.push("-c".to_owned());
            args.push(format!("mcp_servers.mellos.command={bin_toml}"));
            args.push("-c".to_owned());
            args.push("mcp_servers.mellos.args=['mcp']".to_owned());
            args.push("-c".to_owned());
            args.push(
                "mcp_servers.mellos.env_vars=['MELLOS_TOKEN','MELLOS_DAEMON_URL','MELLOS_MODULE_ID','MELLOS_LAUNCH_ID','MELLOS_RUNTIME_DIR']"
                    .to_owned(),
            );
        }
        if let Some(model) = &request.model_override {
            args.push("-m".to_owned());
            args.push(model.as_str().to_owned());
        }
        for extra_dir in &request.additional_dirs {
            args.push("--add-dir".to_owned());
            args.push(extra_dir.display().to_string());
        }

        let spec = LaunchSpec {
            agent: AgentKind::Codex,
            program,
            args,
            working_dir: request.working_dir.clone(),
            env: BTreeMap::new(),
            secret_env: Vec::new(),
            ephemeral_files: Vec::new(),
        };
        Ok(spec.with_mellos_env(&request.node_id, &request.launch_id, &request.daemon_url, session_token))
    }

    fn build_headless_review(
        &self,
        request: &HeadlessReviewRequest,
    ) -> Result<LaunchSpec, AdapterError> {
        let (program, mut args) = resolve_windows_codex_command(&self.program);
        let schema_rel = RelFilePath::parse("codex-review-schema.json").map_err(|err| {
            AdapterError::InvalidRuntimePath {
                reason: err.to_string(),
            }
        })?;
        let schema_abs = request.runtime_dir.join(schema_rel.as_str());

        args.push("exec".to_owned());
        args.push("-C".to_owned());
        args.push(request.working_dir.display().to_string());
        args.push("-s".to_owned());
        args.push("read-only".to_owned());
        args.push("--json".to_owned());
        args.push("--ephemeral".to_owned());
        args.push("--output-schema".to_owned());
        args.push(schema_abs.display().to_string());

        if let Some(model) = &request.model_override {
            args.push("-m".to_owned());
            args.push(model.as_str().to_owned());
        }

        args.push(request.prompt.as_str().to_owned());

        Ok(LaunchSpec {
            agent: AgentKind::Codex,
            program,
            args,
            working_dir: request.working_dir.clone(),
            env: BTreeMap::new(),
            secret_env: Vec::new(),
            ephemeral_files: vec![EphemeralFile {
                rel_path: schema_rel,
                content: request.json_schema.as_str().to_owned(),
            }],
        })
    }
}
