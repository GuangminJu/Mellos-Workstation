use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use mellos_core::data::node::AgentKind;
use mellos_core::data::paths::RelFilePath;
use serde_json::json;

use crate::adapter::{
    AdapterError, AgentAdapter, EphemeralFile, HeadlessReviewRequest, LaunchRequest, LaunchSpec,
    SecretEnvVar, SessionStartMode,
};
use crate::capabilities::{AdapterCapabilities, HookDecisionFormat};

/// Adapter for `codex` CLI (verified against local `codex-cli 0.159.2`).
///
/// Verified flags:
/// - Interactive: `codex -C <dir> [-i <FILE>...] [-c k=v] [--no-daemon] [PROMPT]`
/// - Resume: `codex resume <UUID> -C <dir> [-i <FILE>...] [PROMPT]` / `codex resume --last -C <dir>`
/// - Native multimodal screenshots: `-i` / `--image <FILE>...` (supported on start, resume, and exec)
/// - Hooks: `hooks` feature is `stable: true`; optional `--dangerously-bypass-hook-trust`
/// - Headless read-only review: `codex exec -C <dir> -s read-only --json --output-schema <FILE> --ephemeral`
/// - Windows `.ps1` shim resolution: converts `codex.ps1` into sibling `codex.cmd` when present or
///   `powershell.exe -NoProfile -ExecutionPolicy Bypass -File <codex.ps1>` so ConPTY spawn never hits
///   `CreateProcess` errors on `.ps1`.
#[derive(Debug, Clone)]
pub struct CodexAdapter {
    program: PathBuf,
    user_codex_home: Option<PathBuf>,
}

impl Default for CodexAdapter {
    fn default() -> Self {
        Self {
            program: PathBuf::from("codex"),
            user_codex_home: None,
        }
    }
}

impl CodexAdapter {
    #[must_use]
    pub const fn new(program: PathBuf, user_codex_home: Option<PathBuf>) -> Self {
        Self {
            program,
            user_codex_home,
        }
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

fn build_codex_hooks_json(mellos_bin: &Path) -> String {
    let bin = mellos_bin.display();
    json!({
        "hooks": {
            "PreToolUse": [
                {
                    "matcher": "*",
                    "hooks": [
                        {
                            "type": "command",
                            "command": format!("\"{bin}\" hook --agent codex --event pre_tool_use")
                        }
                    ]
                }
            ],
            "UserPromptSubmit": [
                {
                    "hooks": [
                        {
                            "type": "command",
                            "command": format!("\"{bin}\" hook --agent codex --event user_prompt_submit")
                        }
                    ]
                }
            ]
        }
    })
    .to_string()
}

fn escape_toml_str(raw: &str) -> String {
    raw.replace('\\', "\\\\").replace('"', "\\\"")
}

fn build_codex_config_toml(mellos_bin: &Path) -> String {
    let escaped_bin = escape_toml_str(&mellos_bin.display().to_string());
    format!(
        "features.hooks = true\n\
         \n\
         [mcp_servers.mellos]\n\
         command = \"{escaped_bin}\"\n\
         args = [\"mcp\"]\n"
    )
}

/// Plans auth-preserving isolated `CODEX_HOME` materialization hints.
/// Copies nothing silently at plan time — returns the exact source auth file (if known)
/// so `session_launcher` copies only auth credentials into the isolated `codex_home`.
#[must_use]
pub fn auth_seed_path(user_codex_home: Option<&Path>) -> Option<PathBuf> {
    user_codex_home.map(|dir| dir.join("auth.json"))
}

impl AgentAdapter for CodexAdapter {
    fn kind(&self) -> AgentKind {
        AgentKind::Codex
    }

    fn capabilities(&self) -> AdapterCapabilities {
        AdapterCapabilities {
            hooks: true,
            mcp: true,
            ephemeral_config: true,
            resume: true,
            headless: true,
            image_flag: true,
            native_sandbox: true,
            hook_format: HookDecisionFormat::Exit2OrJson,
        }
    }

    fn build_interactive_launch(
        &self,
        request: &LaunchRequest,
        session_token: SecretEnvVar,
    ) -> Result<LaunchSpec, AdapterError> {
        let (program, mut args) = resolve_windows_codex_command(&self.program);

        let config_rel = RelFilePath::parse("codex_home/config.toml").map_err(|err| {
            AdapterError::InvalidRuntimePath {
                reason: err.to_string(),
            }
        })?;
        let hooks_rel = RelFilePath::parse("codex_home/hooks.json").map_err(|err| {
            AdapterError::InvalidRuntimePath {
                reason: err.to_string(),
            }
        })?;
        let isolated_codex_home = request.runtime_dir.join("codex_home");

        match &request.start_mode {
            SessionStartMode::Fresh => {}
            SessionStartMode::ResumeById(_) | SessionStartMode::ResumeLast => {
                args.push("resume".to_owned());
            }
        }

        args.push("--no-daemon".to_owned());
        args.push("-C".to_owned());
        args.push(request.working_dir.display().to_string());

        args.push("-c".to_owned());
        args.push("features.hooks=true".to_owned());

        if request.use_native_sandbox {
            args.push("-s".to_owned());
            args.push("workspace-write".to_owned());
        }

        if request.bypass_hook_trust {
            args.push("--dangerously-bypass-hook-trust".to_owned());
        }

        if let Some(model) = &request.model_override {
            args.push("-m".to_owned());
            args.push(model.as_str().to_owned());
        }

        for extra_dir in &request.additional_dirs {
            args.push("--add-dir".to_owned());
            args.push(extra_dir.display().to_string());
        }

        if matches!(request.start_mode, SessionStartMode::ResumeLast) {
            args.push("--last".to_owned());
        }

        for image in &request.image_attachments {
            args.push("-i".to_owned());
            args.push(image.display().to_string());
        }

        let prompt_trimmed = request
            .initial_prompt
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty());
        let resume_id = match &request.start_mode {
            SessionStartMode::ResumeById(session_id) => Some(session_id.as_str()),
            SessionStartMode::Fresh | SessionStartMode::ResumeLast => None,
        };

        // `-i/--image <FILE>...` is variadic in clap; emit `--` before positional
        // `[SESSION_ID] [PROMPT]` so clap never gobbles positional args as extra images.
        if !request.image_attachments.is_empty() && (resume_id.is_some() || prompt_trimmed.is_some()) {
            args.push("--".to_owned());
        }

        if let Some(id) = resume_id {
            args.push(id.to_owned());
        }

        if let Some(trimmed) = prompt_trimmed {
            args.push(trimmed.to_owned());
        }

        let mut env = BTreeMap::new();
        env.insert(
            "CODEX_HOME".to_owned(),
            isolated_codex_home.display().to_string(),
        );
        if let Some(auth_src) = auth_seed_path(self.user_codex_home.as_deref()) {
            env.insert(
                "MELLOS_CODEX_AUTH_SEED".to_owned(),
                auth_src.display().to_string(),
            );
        }

        let spec = LaunchSpec {
            agent: AgentKind::Codex,
            program,
            args,
            working_dir: request.working_dir.clone(),
            env,
            secret_env: Vec::new(),
            ephemeral_files: vec![
                EphemeralFile {
                    rel_path: config_rel,
                    content: build_codex_config_toml(&request.mellos_bin),
                },
                EphemeralFile {
                    rel_path: hooks_rel,
                    content: build_codex_hooks_json(&request.mellos_bin),
                },
            ],
            // Screenshots delivered natively via `-i <FILE>`.
            image_attachments_via_envelope: Vec::new(),
        };

        Ok(spec.with_mellos_env(
            &request.node_id,
            &request.mellos_session_id,
            &request.daemon_url,
            session_token,
        ))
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
            image_attachments_via_envelope: Vec::new(),
        })
    }
}
