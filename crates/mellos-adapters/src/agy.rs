use std::collections::BTreeMap;
use std::path::PathBuf;

use mellos_core::data::node::AgentKind;
use mellos_core::data::paths::RelFilePath;

use crate::adapter::{
    AdapterError, AgentAdapter, EphemeralFile, HeadlessReviewRequest, LaunchRequest, LaunchSpec,
    SecretEnvVar, SessionStartMode,
};
use crate::capabilities::AdapterCapabilities;

/// Adapter for the `agy` CLI (flags checked against local `agy --help`, 1.6.0):
/// `--dangerously-skip-permissions` never prompts, `--sandbox` restricts the terminal, and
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

    fn capabilities(&self) -> AdapterCapabilities {
        AdapterCapabilities {
            continue_last_in_dir: true,
            fresh_session_starts_at_prompt: true,
            headless: true,
            sandbox: true,
        }
    }

    fn build_interactive_launch(
        &self,
        request: &LaunchRequest,
        session_token: SecretEnvVar,
    ) -> Result<LaunchSpec, AdapterError> {
        let mut args = vec![
            "--no-server".to_owned(),
            "--dangerously-skip-permissions".to_owned(),
        ];
        if request.sandbox {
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
        })
    }
}
