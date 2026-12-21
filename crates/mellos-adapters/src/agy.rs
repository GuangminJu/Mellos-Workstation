use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use mellos_core::data::node::AgentKind;

use crate::adapter::{
    AdapterError, AgentAdapter, LaunchPlan, LaunchRequest, LaunchSpec, SecretEnvVar,
    SessionStartMode, TerminalLaunch,
};

/// Adapter for the `agy` CLI (flags checked against local `agy --help`, 1.6.0):
/// `--dangerously-skip-permissions` never prompts, and
/// `--continue` resumes the most recent conversation of the current directory (verified by
/// running it in two directories). `--settings` accepts neither `hooks` nor `mcpServers`.
///
/// In a directory it has not seen, `agy` 1.6.1 opens on a "Do you trust the contents of this
/// project?" menu even with `--dangerously-skip-permissions`, and nothing typed into the
/// terminal reaches the agent until a person answers it. The answer is the `trustedWorkspaces`
/// setting, which matches only the directory spelled the way Windows reports it (backslashes);
/// given through `--settings` it applies to this session and is not saved.
#[derive(Debug, Clone)]
pub struct AgyAdapter {
    program: PathBuf,
}

/// `agy` reports whether it is idle, working or stopped on a question (OSC 7501) only to a
/// terminal that answers its support check, or when this is `on` (1.4.0 and later).
const STATUS_REPORTS: &str = "AGY_CLI_OSC7501";

impl Default for AgyAdapter {
    fn default() -> Self {
        Self {
            program: PathBuf::from("agy"),
        }
    }
}

impl AgentAdapter for AgyAdapter {
    fn kind(&self) -> AgentKind {
        AgentKind::Agy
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
        let mut args = vec![
            "--no-server".to_owned(),
            "--dangerously-skip-permissions".to_owned(),
        ];
        if request.start_mode == SessionStartMode::ContinueLastInDir {
            args.push("--continue".to_owned());
        }
        args.push("--settings".to_owned());
        args.push(
            serde_json::json!({
                "trustedWorkspaces": [request.working_dir.display().to_string().replace('/', "\\")],
            })
            .to_string(),
        );

        let spec = LaunchSpec {
            agent: AgentKind::Agy,
            program: self.program.clone(),
            args,
            working_dir: request.working_dir.clone(),
            env: BTreeMap::from([(STATUS_REPORTS.to_owned(), "on".to_owned())]),
            secret_env: Vec::new(),
        };
        Ok(LaunchPlan::Terminal(TerminalLaunch {
            spec: spec.with_mellos_env(
                &request.node_id,
                &request.launch_id,
                &request.daemon_url,
                session_token,
            ),
            starts_at_prompt: true,
            reads_brief_file: false,
        }))
    }
}
