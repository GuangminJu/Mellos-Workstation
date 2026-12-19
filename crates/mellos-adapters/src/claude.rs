use std::collections::BTreeMap;
use std::path::PathBuf;

use mellos_core::data::node::AgentKind;

use crate::adapter::{
    AdapterError, AgentAdapter, LaunchRequest, LaunchSpec, SecretEnvVar, SessionStartMode,
};
use crate::capabilities::AdapterCapabilities;

/// Adapter for the `claude` CLI (flags checked against local `claude --help`):
/// `--permission-mode bypassPermissions` never prompts, `--continue` resumes the most recent
/// conversation in the current directory.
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
        }
    }

    fn build_interactive_launch(
        &self,
        request: &LaunchRequest,
        session_token: SecretEnvVar,
    ) -> Result<LaunchSpec, AdapterError> {
        let mut args = vec![
            "--permission-mode".to_owned(),
            "bypassPermissions".to_owned(),
        ];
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
        };
        Ok(spec.with_mellos_env(
            &request.node_id,
            &request.launch_id,
            &request.daemon_url,
            session_token,
        ))
    }
}
