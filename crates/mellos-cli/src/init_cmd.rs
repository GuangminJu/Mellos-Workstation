use std::path::{Path, PathBuf};

use mellos_core::data::node::{AgentKind, AgentKindError, GitMode};
use mellos_core::data::paths::RelDirPath;
use mellos_core::data::text::{NonEmptyText, TextError};
use mellos_core::data::tree::{TreeError, TreeTopology};
use mellos_core::parse::node_parser::{NodeParseError, parse_node_toml};
use mellos_core::parse::project_parser::{ProjectParseError, parse_project_toml};
use mellos_core::parse::waiver_parser::{WaiverParseError, parse_waivers_toml};
use serde::Serialize;
use thiserror::Error;

#[derive(Debug, Error)]
pub enum InitError {
    #[error("target workspace directory '{path}' does not exist or is not a directory")]
    TargetNotDirectory { path: PathBuf },
    #[error("invalid project name: {0}")]
    InvalidName(#[from] TextError),
    #[error("invalid default agent '{raw}': {source}")]
    InvalidAgent { raw: String, source: AgentKindError },
    #[error("invalid git_mode '{raw}' (expected 'single_worktree' or 'per_node_worktree')")]
    InvalidGitMode { raw: String },
    #[error("workspace already contains '{path}' (pass --force to overwrite)")]
    AlreadyInitialized { path: PathBuf },
    #[error("generated project.toml failed validation: {0}")]
    GeneratedProjectInvalid(#[from] ProjectParseError),
    #[error("generated node.toml failed validation: {0}")]
    GeneratedNodeInvalid(#[from] NodeParseError),
    #[error("generated waivers.toml failed validation: {0}")]
    GeneratedWaiversInvalid(#[from] WaiverParseError),
    #[error("generated root topology failed validation: {0}")]
    GeneratedTopologyInvalid(#[from] TreeError),
    #[error("filesystem write error at '{path}': {detail}")]
    Io { path: PathBuf, detail: String },
    #[error("cannot run git (is it installed and on PATH?): {detail}")]
    GitUnavailable { detail: String },
    #[error("`git {command}` failed: {detail}")]
    GitFailed { command: String, detail: String },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InitOptions {
    pub path: PathBuf,
    pub name: Option<String>,
    pub agent: String,
    pub git_mode: String,
    pub force: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct InitOutcome {
    pub workspace_root: PathBuf,
    pub mellos_dir: PathBuf,
    pub written_files: Vec<PathBuf>,
}

pub const DEFAULT_INIT_AGENT: &str = "agy";
pub const DEFAULT_INIT_GIT_MODE: &str = "single_worktree";

impl InitOptions {
    /// What `mellos init <path>` means with no further arguments.
    #[must_use]
    pub fn with_defaults(path: PathBuf) -> Self {
        Self {
            path,
            name: None,
            agent: DEFAULT_INIT_AGENT.to_owned(),
            git_mode: DEFAULT_INIT_GIT_MODE.to_owned(),
            force: false,
        }
    }
}

struct PreparedInitFiles {
    project_toml: String,
    node_toml: String,
    waivers_toml: String,
    standards_md: String,
    charter_md: String,
}

/// Initializes a minimal, valid-by-construction `.mellos/` governance root using Verify -> Prepare -> Commit.
pub fn run_init_command(options: &InitOptions) -> Result<InitOutcome, InitError> {
    if !options.path.is_dir() {
        return Err(InitError::TargetNotDirectory {
            path: options.path.clone(),
        });
    }

    let derived_name = options
        .name
        .clone()
        .or_else(|| {
            options
                .path
                .file_name()
                .and_then(|s| s.to_str())
                .map(str::to_owned)
        })
        .unwrap_or_else(|| "Workspace".to_owned());
    let project_name = NonEmptyText::parse(&derived_name)?;

    let agent = AgentKind::parse(&options.agent).map_err(|source| InitError::InvalidAgent {
        raw: options.agent.clone(),
        source,
    })?;
    let Some(git_mode @ (GitMode::SingleWorktree | GitMode::PerNodeWorktree)) =
        GitMode::parse(&options.git_mode)
    else {
        return Err(InitError::InvalidGitMode {
            raw: options.git_mode.clone(),
        });
    };

    let mellos_dir = options.path.join(".mellos");
    let project_toml_path = mellos_dir.join("project.toml");
    if !options.force && project_toml_path.exists() {
        return Err(InitError::AlreadyInitialized {
            path: project_toml_path,
        });
    }

    // Phase 1 & 2 (Verify + Prepare): build templates and parse them back through mellos-core
    // before touching disk so malformed governance configs are unrepresentable.
    let prepared = prepare_and_verify_templates(&project_name, &agent, git_mode)?;

    // Phase 3 (Commit): write verified governance files.
    std::fs::create_dir_all(&mellos_dir).map_err(|err| InitError::Io {
        path: mellos_dir.clone(),
        detail: err.to_string(),
    })?;

    let targets: [(&str, &str); 5] = [
        ("project.toml", &prepared.project_toml),
        ("node.toml", &prepared.node_toml),
        ("waivers.toml", &prepared.waivers_toml),
        ("STANDARDS.md", &prepared.standards_md),
        ("CHARTER.md", &prepared.charter_md),
    ];

    let mut written_files = Vec::with_capacity(targets.len());
    for (filename, content) in targets {
        let dest = mellos_dir.join(filename);
        write_file(&dest, content)?;
        written_files.push(dest);
    }

    ensure_repository_with_commit(&options.path)?;

    Ok(InitOutcome {
        workspace_root: options.path.clone(),
        mellos_dir,
        written_files,
    })
}

/// The daemon opens a workspace only in a git repository that has a commit, so a folder that
/// is not one yet becomes one, with the governance files as its first commit.
fn ensure_repository_with_commit(root: &Path) -> Result<(), InitError> {
    if !run_git(root, &["rev-parse", "--is-inside-work-tree"])?
        .status
        .success()
    {
        require_git(root, &["init"])?;
    }
    if !run_git(root, &["rev-parse", "--verify", "--quiet", "HEAD"])?
        .status
        .success()
    {
        require_git(root, &["add", ".mellos"])?;
        // This tool wrote the files, so it signs the commit: a machine where git was never
        // configured has no identity to commit with.
        require_git(
            root,
            &[
                "-c",
                "user.name=Mellos Workstation",
                "-c",
                "user.email=mellos@localhost",
                "commit",
                "-m",
                "Initialize Mellos workspace",
                "--",
                ".mellos",
            ],
        )?;
    }
    Ok(())
}

fn run_git(root: &Path, args: &[&str]) -> Result<std::process::Output, InitError> {
    std::process::Command::new("git")
        .current_dir(root)
        .args(args)
        .output()
        .map_err(|err| InitError::GitUnavailable {
            detail: err.to_string(),
        })
}

fn require_git(root: &Path, args: &[&str]) -> Result<(), InitError> {
    let output = run_git(root, args)?;
    if output.status.success() {
        return Ok(());
    }
    Err(InitError::GitFailed {
        command: args.join(" "),
        detail: String::from_utf8_lossy(&output.stderr).trim().to_owned(),
    })
}

fn prepare_and_verify_templates(
    project_name: &NonEmptyText,
    agent: &AgentKind,
    git_mode: GitMode,
) -> Result<PreparedInitFiles, InitError> {
    let escaped_name = escape_toml_string(project_name.as_str());
    let agent_str = agent.as_str();
    let git_mode_str = git_mode.as_str();

    let fallbacks: Vec<&str> = ["agy", "codex", "claude"]
        .into_iter()
        .filter(|candidate| *candidate != agent_str)
        .collect();
    let fallback_list = fallbacks
        .iter()
        .map(|f| format!("\"{f}\""))
        .collect::<Vec<_>>()
        .join(", ");

    let project_toml = format!(
        r#"schema_version = 1
name = "{escaped_name}"

[git]
default_mode = "{git_mode_str}"
auto_push = false

[governance]
max_order_rounds = 3
soft_pause_on_red = true
max_recommended_depth = 3
default_participation = "lead"

[concurrency]
max_active_agents = 4
wake_policy = "lru_evict"
idle_sleep_minutes = 30

[build]
singleflight = true

[voice]
enabled = true
announce_policy = "red_and_watched"
tts_provider = "winrt"
asr_provider = "none"
ptt_hotkey = "Alt+Space"

[metrics]
languages = []
"#
    );

    let node_toml = format!(
        r#"schema_version = 1
id = "root"
display_name = "{escaped_name}"
mode = "manager"
agent = "{agent_str}"
fallback_agents = [{fallback_list}]
git_mode = "inherit"
watch_voice = false
"#
    );

    let waivers_toml = "schema_version = 1\nwaivers = []\n".to_owned();

    let standards_md = format!(
        r#"# {name} Engineering Standards

1. **Parse at the Boundary**: validate all external inputs once into strong domain types; never log or serialize secrets.
2. **Valid by Construction**: make illegal states unrepresentable instead of scattering runtime guards.
3. **Functional Core, Imperative Shell**: isolate pure rules from I/O and test them deterministically.
4. **No Demo / Hardcode / Special-Case Rot**: if a workaround or special-case patch recurs >= 2 times, raise `share_thought(level="red")` immediately instead of silently decaying generality.
5. **Respect Directory Boundaries**: write only the files you own (those whose nearest node directory is yours) and never reference `mode = "sandbox"` directories from formal code.
"#,
        name = project_name.as_str()
    );

    let charter_md = format!(
        r"# {name} Root Manager Charter

## Core Mission
Own the files of the project root that no child node's directory contains (build manifests, top-level configuration, documentation), and coordinate top-level directory boundaries, module charters, contracts, and release verification for {name}.

## Non-Goals
Never edit files inside a child node's directory; they belong to that node, so delegate via structured work orders.

## Public Contracts & Invariants
Maintain clean acyclic dependencies across managed modules and enforce strict isolation of any `sandbox` directories.

## Escalation Red Lines
Raise a `yellow` or `red` thought whenever architecture generality erodes, special-case patches accumulate, or cross-module contracts require BOSS arbitration.
",
        name = project_name.as_str()
    );

    // Self-verify all generated TOML through mellos-core boundary parsers and TreeTopology.
    let _parsed_project = parse_project_toml(&project_toml)?;
    let root_node = parse_node_toml(RelDirPath::root(), &node_toml)?;
    let _parsed_waivers = parse_waivers_toml(&waivers_toml)?;
    let _topology = TreeTopology::build(vec![root_node])?;

    Ok(PreparedInitFiles {
        project_toml,
        node_toml,
        waivers_toml,
        standards_md,
        charter_md,
    })
}

fn escape_toml_string(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for ch in raw.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            other => out.push(other),
        }
    }
    out
}

fn write_file(path: &Path, content: &str) -> Result<(), InitError> {
    std::fs::write(path, content).map_err(|err| InitError::Io {
        path: path.to_path_buf(),
        detail: err.to_string(),
    })
}
