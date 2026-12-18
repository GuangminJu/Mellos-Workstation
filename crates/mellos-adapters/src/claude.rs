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

/// Adapter for `claude` CLI (verified against local `2.1.312 (Claude Code)`).
///
/// Verified flags:
/// - Resume: `--resume <id>` / `--continue`
/// - Zero-pollution ephemeral injection: `--settings <file>`, `--mcp-config <file>`, `--append-system-prompt <text>`
/// - Hooks: `PreToolUse`, `UserPromptSubmit`, `PostToolUse`, `Stop`
/// - Headless read-only review: `--print --output-format json --json-schema <schema> --no-session-persistence --tools Read,Grep,Glob`
/// - Screenshots: no local `--image` flag (`--file` is remote file_id only) -> saved to temp file and referenced
///   by absolute path in the BOSS envelope (readable directly by Claude Code's native `Read` tool).
#[derive(Debug, Clone)]
pub struct ClaudeAdapter {
    program: PathBuf,
    disable_system_prompt_snapshot: bool,
}

impl Default for ClaudeAdapter {
    fn default() -> Self {
        Self {
            program: PathBuf::from("claude"),
            disable_system_prompt_snapshot: false,
        }
    }
}

impl ClaudeAdapter {
    #[must_use]
    pub const fn new(program: PathBuf, disable_system_prompt_snapshot: bool) -> Self {
        Self {
            program,
            disable_system_prompt_snapshot,
        }
    }
}

fn build_claude_settings_json(mellos_bin: &Path) -> String {
    let bin = mellos_bin.display();
    json!({
        "hooks": {
            "PreToolUse": [
                {
                    "matcher": "*",
                    "hooks": [
                        {
                            "type": "command",
                            "command": format!("\"{bin}\" hook --agent claude --event pre_tool_use")
                        }
                    ]
                }
            ],
            "UserPromptSubmit": [
                {
                    "hooks": [
                        {
                            "type": "command",
                            "command": format!("\"{bin}\" hook --agent claude --event user_prompt_submit")
                        }
                    ]
                }
            ],
            "PostToolUse": [
                {
                    "matcher": "*",
                    "hooks": [
                        {
                            "type": "command",
                            "command": format!("\"{bin}\" hook --agent claude --event post_tool_use")
                        }
                    ]
                }
            ],
            "Stop": [
                {
                    "hooks": [
                        {
                            "type": "command",
                            "command": format!("\"{bin}\" hook --agent claude --event stop")
                        }
                    ]
                }
            ]
        }
    })
    .to_string()
}

fn build_claude_mcp_json(mellos_bin: &Path) -> String {
    json!({
        "mcpServers": {
            "mellos": {
                "command": mellos_bin.display().to_string(),
                "args": ["mcp"]
            }
        }
    })
    .to_string()
}

impl AgentAdapter for ClaudeAdapter {
    fn kind(&self) -> AgentKind {
        AgentKind::Claude
    }

    fn capabilities(&self) -> AdapterCapabilities {
        AdapterCapabilities {
            hooks: true,
            mcp: true,
            ephemeral_config: true,
            resume: true,
            headless: true,
            image_flag: false,
            native_sandbox: false,
            hook_format: HookDecisionFormat::Exit2OrJson,
        }
    }

    fn build_interactive_launch(
        &self,
        request: &LaunchRequest,
        session_token: SecretEnvVar,
    ) -> Result<LaunchSpec, AdapterError> {
        let settings_rel = RelFilePath::parse("claude-settings.json").map_err(|err| {
            AdapterError::InvalidRuntimePath {
                reason: err.to_string(),
            }
        })?;
        let mcp_rel = RelFilePath::parse("claude-mcp.json").map_err(|err| {
            AdapterError::InvalidRuntimePath {
                reason: err.to_string(),
            }
        })?;
        let settings_abs = request.runtime_dir.join(settings_rel.as_str());
        let mcp_abs = request.runtime_dir.join(mcp_rel.as_str());

        let mut args = vec![
            "--settings".to_owned(),
            settings_abs.display().to_string(),
            "--mcp-config".to_owned(),
            mcp_abs.display().to_string(),
        ];

        if self.disable_system_prompt_snapshot {
            args.push("--system-prompt-snapshot".to_owned());
            args.push("off".to_owned());
        }

        if let Some(appendix) = &request.system_prompt_appendix {
            let trimmed = appendix.trim();
            if !trimmed.is_empty() {
                args.push("--append-system-prompt".to_owned());
                args.push(trimmed.to_owned());
            }
        }

        if let Some(model) = &request.model_override {
            args.push("--model".to_owned());
            args.push(model.as_str().to_owned());
        }

        if !request.additional_dirs.is_empty() {
            args.push("--add-dir".to_owned());
            for extra_dir in &request.additional_dirs {
                args.push(extra_dir.display().to_string());
            }
        }

        match &request.start_mode {
            SessionStartMode::Fresh => {}
            SessionStartMode::ResumeById(session_id) => {
                args.push("--resume".to_owned());
                args.push(session_id.as_str().to_owned());
            }
            SessionStartMode::ResumeLast => {
                args.push("--continue".to_owned());
            }
        }

        if let Some(prompt) = &request.initial_prompt {
            let trimmed = prompt.trim();
            if !trimmed.is_empty() {
                // `--add-dir <directories...>` is variadic; emit `--` before positional `[prompt]`
                // so a Fresh session with `--add-dir` never consumes the prompt as a directory.
                if !request.additional_dirs.is_empty()
                    && matches!(request.start_mode, SessionStartMode::Fresh)
                {
                    args.push("--".to_owned());
                }
                args.push(trimmed.to_owned());
            }
        }

        let spec = LaunchSpec {
            agent: AgentKind::Claude,
            program: self.program.clone(),
            args,
            working_dir: request.working_dir.clone(),
            env: BTreeMap::new(),
            secret_env: Vec::new(),
            ephemeral_files: vec![
                EphemeralFile {
                    rel_path: settings_rel,
                    content: build_claude_settings_json(&request.mellos_bin),
                },
                EphemeralFile {
                    rel_path: mcp_rel,
                    content: build_claude_mcp_json(&request.mellos_bin),
                },
            ],
            // Claude Code Read tool inspects local screenshot paths delivered in BOSS envelope.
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
        let mut args = vec![
            "--print".to_owned(),
            "--output-format".to_owned(),
            "json".to_owned(),
            "--json-schema".to_owned(),
            request.json_schema.as_str().to_owned(),
            "--no-session-persistence".to_owned(),
            "--tools".to_owned(),
            "Read,Grep,Glob".to_owned(),
        ];

        if let Some(model) = &request.model_override {
            args.push("--model".to_owned());
            args.push(model.as_str().to_owned());
        }

        args.push(request.prompt.as_str().to_owned());

        Ok(LaunchSpec {
            agent: AgentKind::Claude,
            program: self.program.clone(),
            args,
            working_dir: request.working_dir.clone(),
            env: BTreeMap::new(),
            secret_env: Vec::new(),
            ephemeral_files: Vec::new(),
            image_attachments_via_envelope: Vec::new(),
        })
    }
}
