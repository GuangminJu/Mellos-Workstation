use std::collections::BTreeMap;
use std::path::PathBuf;

use mellos_core::data::node::AgentKind;

use crate::adapter::{
    AdapterError, AgentAdapter, HeadlessReviewRequest, LaunchRequest, LaunchSpec, SecretEnvVar,
    SessionStartMode,
};
use crate::capabilities::AdapterCapabilities;

/// Adapter for the `claude` CLI (flags checked against local `claude --help`):
/// `--permission-mode bypassPermissions` never prompts, `--continue` resumes the most recent
/// conversation in the current directory. Claude Code has no OS sandbox flag on Windows.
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
            fresh_session_starts_at_prompt: false,
            headless: true,
            sandbox: false,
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
        let mut args = vec![
            "--permission-mode".to_owned(),
            "bypassPermissions".to_owned(),
        ];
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
            ephemeral_files: Vec::new(),
        };
        Ok(spec.with_mellos_env(
            &request.node_id,
            &request.launch_id,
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
        })
    }
}
