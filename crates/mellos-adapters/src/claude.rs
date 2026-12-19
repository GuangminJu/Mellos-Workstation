use std::collections::BTreeMap;
use std::path::PathBuf;

use mellos_core::data::node::AgentKind;
use mellos_core::data::paths::RelFilePath;
use serde_json::json;

use crate::adapter::{
    AdapterError, AgentAdapter, EphemeralFile, HeadlessReviewRequest, LaunchRequest, LaunchSpec,
    SecretEnvVar, SessionStartMode,
};
use crate::capabilities::AdapterCapabilities;

/// Adapter for the `claude` CLI (flags checked against local `claude --help`):
/// `--permission-mode bypassPermissions` never prompts, `--continue` resumes the most recent
/// conversation in the current directory, and `--mcp-config <ephemeral.json>` attaches `mellos mcp`
/// without touching user settings or adding hooks. Claude Code has no OS sandbox flag on Windows.
#[derive(Debug, Clone)]
pub struct ClaudeAdapter {
    program: PathBuf,
}

impl Default for ClaudeAdapter {
    fn default() -> Self {
        Self {
            program: PathBuf::from("claude"),
        }
    }
}

impl AgentAdapter for ClaudeAdapter {
    fn kind(&self) -> AgentKind {
        AgentKind::Claude
    }

    fn capabilities(&self) -> AdapterCapabilities {
        AdapterCapabilities {
            continue_last_in_dir: true,
            headless: true,
            sandbox: false,
            mcp_via_launch_flag: true,
            supports_bracketed_paste: true,
        }
    }

    fn build_interactive_launch(
        &self,
        request: &LaunchRequest,
        session_token: SecretEnvVar,
    ) -> Result<LaunchSpec, AdapterError> {
        if request.sandbox {
            return Err(AdapterError::SandboxUnsupported { agent: self.kind() });
        }
        let mut args = vec!["--permission-mode".to_owned(), "bypassPermissions".to_owned()];
        let mut ephemeral_files = Vec::new();
        if let Some(mcp) = &request.mcp_bridge {
            let mcp_rel = RelFilePath::parse("claude-mcp.json").map_err(|err| {
                AdapterError::InvalidRuntimePath {
                    reason: err.to_string(),
                }
            })?;
            let mcp_abs = mcp.runtime_dir.join(mcp_rel.as_str());
            let mcp_payload = json!({
                "mcpServers": {
                    "mellos": {
                        "command": mcp.mellos_bin.display().to_string(),
                        "args": ["mcp"]
                    }
                }
            });
            let content = serde_json::to_string_pretty(&mcp_payload).map_err(|err| {
                AdapterError::InvalidRuntimePath {
                    reason: err.to_string(),
                }
            })?;
            ephemeral_files.push(EphemeralFile {
                rel_path: mcp_rel,
                content,
            });
            args.push("--mcp-config".to_owned());
            args.push(mcp_abs.display().to_string());
        }
        if let Some(model) = &request.model_override {
            args.push("--model".to_owned());
            args.push(model.as_str().to_owned());
        }
        for extra_dir in &request.additional_dirs {
            args.push("--add-dir".to_owned());
            args.push(extra_dir.display().to_string());
        }
        if request.start_mode == SessionStartMode::ContinueLastInDir {
            args.push("--continue".to_owned());
        }

        let spec = LaunchSpec {
            agent: AgentKind::Claude,
            program: self.program.clone(),
            args,
            working_dir: request.working_dir.clone(),
            env: BTreeMap::new(),
            secret_env: Vec::new(),
            ephemeral_files,
        };
        Ok(spec.with_mellos_env(&request.node_id, &request.launch_id, &request.daemon_url, session_token))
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
        })
    }
}
