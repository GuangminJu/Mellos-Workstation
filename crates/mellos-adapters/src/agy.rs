use std::collections::BTreeMap;
use std::path::PathBuf;

use mellos_core::data::node::AgentKind;
use mellos_core::data::paths::RelFilePath;
use serde_json::json;

use crate::adapter::{
    AdapterError, AgentAdapter, EphemeralFile, HeadlessReviewRequest, LaunchRequest, LaunchSpec,
    SecretEnvVar, SessionStartMode,
};
use crate::capabilities::{AdapterCapabilities, HookDecisionFormat};

/// Adapter for `agy` CLI (verified against local `agy.exe 1.6.0`).
///
/// Verified flags:
/// - `--conversation <id>` (aliases `-r`, `--resume`) / `-c` (`--continue`)
/// - `-i` / `--prompt-interactive` (NOTE: `-i` is interactive prompt, NOT image!)
/// - `--settings <file-or-json>` (ephemeral, session-only, never persisted)
/// - `--add-dir <dir>` (repeatable), `--sandbox`, `--mode <accept-edits|auto|plan>`
/// - `--server` / `--no-server`
/// - `-p` / `--print --output-format json --json-schema <file>` for headless read-only review
///
/// Fallback rules:
/// - `PreToolUse` is fail-open: hook MUST exit 0 and write `{"decision":"deny","reason":"..."}` to stdout.
/// - No CLI `--image` flag: pasted screenshots are passed via `[IMAGE_ATTACHMENT: <abs_path>]` in envelope.
#[derive(Debug, Clone)]
pub struct AgyAdapter {
    program: PathBuf,
    attach_shared_server: bool,
}

impl Default for AgyAdapter {
    fn default() -> Self {
        Self {
            program: PathBuf::from("agy"),
            attach_shared_server: false,
        }
    }
}

impl AgyAdapter {
    #[must_use]
    pub const fn new(program: PathBuf, attach_shared_server: bool) -> Self {
        Self {
            program,
            attach_shared_server,
        }
    }
}

fn build_agy_ephemeral_settings(mellos_bin: &std::path::Path) -> String {
    let hook_cmd = format!("\"{}\" hook --agent agy", mellos_bin.display());
    let mcp_cmd = mellos_bin.display().to_string();
    json!({
        "hooks": {
            "PreToolUse": [
                {
                    "matcher": "*",
                    "hooks": [
                        {
                            "type": "command",
                            "command": hook_cmd
                        }
                    ]
                }
            ],
            "UserPromptSubmit": [
                {
                    "hooks": [
                        {
                            "type": "command",
                            "command": format!("\"{}\" hook --agent agy --event user_prompt_submit", mellos_bin.display())
                        }
                    ]
                }
            ]
        },
        "mcpServers": {
            "mellos": {
                "command": mcp_cmd,
                "args": ["mcp"]
            }
        }
    })
    .to_string()
}

impl AgentAdapter for AgyAdapter {
    fn kind(&self) -> AgentKind {
        AgentKind::Agy
    }

    fn capabilities(&self) -> AdapterCapabilities {
        AdapterCapabilities {
            hooks: true,
            mcp: true,
            ephemeral_config: true,
            resume: true,
            headless: true,
            image_flag: false,
            native_sandbox: true,
            hook_format: HookDecisionFormat::AgyExit0Json,
        }
    }

    fn build_interactive_launch(
        &self,
        request: &LaunchRequest,
        session_token: SecretEnvVar,
    ) -> Result<LaunchSpec, AdapterError> {
        let settings_rel =
            RelFilePath::parse("agy-settings.json").map_err(|err| AdapterError::InvalidRuntimePath {
                reason: err.to_string(),
            })?;
        let settings_abs = request.runtime_dir.join(settings_rel.as_str());

        let mut args = Vec::new();
        if self.attach_shared_server {
            args.push("--server".to_owned());
        } else {
            args.push("--no-server".to_owned());
        }

        args.push("--settings".to_owned());
        args.push(settings_abs.display().to_string());

        if request.use_native_sandbox {
            args.push("--sandbox".to_owned());
        }

        if let Some(model) = &request.model_override {
            args.push("--model".to_owned());
            args.push(model.as_str().to_owned());
        }

        for extra_dir in &request.additional_dirs {
            args.push("--add-dir".to_owned());
            args.push(extra_dir.display().to_string());
        }

        match &request.start_mode {
            SessionStartMode::Fresh => {}
            SessionStartMode::ResumeById(conv_id) => {
                args.push("--conversation".to_owned());
                args.push(conv_id.as_str().to_owned());
            }
            SessionStartMode::ResumeLast => {
                args.push("--continue".to_owned());
            }
        }

        if let Some(prompt) = &request.initial_prompt {
            let trimmed = prompt.trim();
            if !trimmed.is_empty() {
                args.push("--prompt-interactive".to_owned());
                args.push(trimmed.to_owned());
            }
        }

        let spec = LaunchSpec {
            agent: AgentKind::Agy,
            program: self.program.clone(),
            args,
            working_dir: request.working_dir.clone(),
            env: BTreeMap::new(),
            secret_env: Vec::new(),
            ephemeral_files: vec![EphemeralFile {
                rel_path: settings_rel,
                content: build_agy_ephemeral_settings(&request.mellos_bin),
            }],
            image_attachments_via_envelope: request.image_attachments.clone(),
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
        let schema_rel = RelFilePath::parse("agy-review-schema.json").map_err(|err| {
            AdapterError::InvalidRuntimePath {
                reason: err.to_string(),
            }
        })?;
        let schema_abs = request.runtime_dir.join(schema_rel.as_str());

        let mut args = vec![
            "--no-server".to_owned(),
            "--mode".to_owned(),
            "plan".to_owned(),
            "--sandbox".to_owned(),
            "--output-format".to_owned(),
            "json".to_owned(),
            "--json-schema".to_owned(),
            schema_abs.display().to_string(),
            "--disable-slash-commands".to_owned(),
        ];

        if let Some(model) = &request.model_override {
            args.push("--model".to_owned());
            args.push(model.as_str().to_owned());
        }

        args.push("--print".to_owned());
        args.push(request.prompt.as_str().to_owned());

        Ok(LaunchSpec {
            agent: AgentKind::Agy,
            program: self.program.clone(),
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
