use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::fs;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::{Path, PathBuf};

use mellos_core::data::node::{AgentKind, DirectoryMode, ManagedNode, NodeId};
use mellos_core::data::paths::{RelDirPath, RepoRoot};
use mellos_core::data::project::{ProjectConfig, VoiceConfig};
use mellos_core::data::tree::TreeTopology;
use mellos_core::data::waiver::Waiver;
use mellos_core::parse::node_parser::parse_node_toml;
use mellos_core::parse::project_parser::parse_project_toml;
use mellos_core::rules::path_ownership::resolve_dir_owner;
use thiserror::Error;

use crate::dto::UnmanagedDirDto;
use crate::runtime_files::{RuntimeFileError, atomic_write_bytes};

const IGNORED_SCAN_DIRS: &[&str] = &[
    ".git",
    ".mellos",
    "target",
    "node_modules",
    ".next",
    "dist",
    "build",
    "Intermediate",
    "Binaries",
    "DerivedDataCache",
    "Saved",
    ".vs",
    ".idea",
];

#[derive(Debug, Error)]
pub enum WorkspaceLoadError {
    #[error("workspace missing required .mellos/project.toml at '{path}'")]
    MissingProjectToml { path: String },
    #[error("failed reading '{path}': {source}")]
    ReadFailed {
        path: String,
        #[source]
        source: std::io::Error,
    },
    #[error("invalid .mellos/project.toml: {message}")]
    InvalidProjectToml { message: String },
    #[error("invalid '{file}': {message}")]
    InvalidNodeToml { file: String, message: String },
    #[error("topology validation failed: {message}")]
    InvalidTopology { message: String },
}

/// Per-node governance markdown documents read from `<dir>/.mellos/`.
#[derive(Debug, Clone, Default)]
pub struct NodeDocs {
    pub charter_md: String,
    pub decisions_md: String,
    pub handoff_md: Option<String>,
}

/// Complete, validated workspace configuration produced atomically by `load_workspace_from_disk`.
#[derive(Debug, Clone)]
pub struct LoadedWorkspaceConfig {
    pub project: ProjectConfig,
    pub topology: TreeTopology,
    pub standards_md: String,
    /// Digest of every governance file read (`project.toml`, `STANDARDS.md`, each `node.toml`
    /// and `CHARTER.md`), so on-disk edits can be told apart from the applied configuration.
    pub governance_digest: u64,
    pub node_docs: BTreeMap<NodeId, NodeDocs>,
    pub unmanaged_dirs: Vec<UnmanagedDirDto>,
}

/// Transactional Verify -> Prepare loader: parses `.mellos/project.toml`, `STANDARDS.md`,
/// `waivers.toml`, and every `<dir>/.mellos/node.toml` into a valid-by-construction snapshot.
/// Never mutates live state on failure.
pub fn load_workspace_from_disk(
    repo_root: &RepoRoot,
) -> Result<LoadedWorkspaceConfig, WorkspaceLoadError> {
    let root_path = PathBuf::from(repo_root.as_str());
    let project_path = root_path.join(".mellos").join("project.toml");
    if !project_path.exists() {
        return Err(WorkspaceLoadError::MissingProjectToml {
            path: project_path.display().to_string(),
        });
    }

    let mut digest = DefaultHasher::new();
    let project_raw = read_text(&project_path)?;
    project_raw.hash(&mut digest);
    let project =
        parse_project_toml(&project_raw).map_err(|err| WorkspaceLoadError::InvalidProjectToml {
            message: err.to_string(),
        })?;

    let standards_path = root_path.join(".mellos").join("STANDARDS.md");
    let standards_md = read_optional_text(&standards_path)?;
    standards_md.hash(&mut digest);

    let mut nodes = Vec::new();
    let mut node_docs = BTreeMap::new();
    let mut raw_unmanaged_dirs = Vec::new();

    scan_directory_recursive(
        &root_path,
        &RelDirPath::root(),
        &mut nodes,
        &mut node_docs,
        &mut raw_unmanaged_dirs,
        &mut digest,
    )?;

    let topology =
        TreeTopology::build(nodes).map_err(|err| WorkspaceLoadError::InvalidTopology {
            message: err.to_string(),
        })?;

    let mut unmanaged_dirs = Vec::with_capacity(raw_unmanaged_dirs.len());
    for rel_dir in raw_unmanaged_dirs {
        let resolved = resolve_dir_owner(&topology, &rel_dir);
        unmanaged_dirs.push(UnmanagedDirDto {
            rel_dir: rel_dir.as_str().to_owned(),
            owner_node_id: resolved.owner_id,
        });
    }
    unmanaged_dirs.sort_by(|a, b| a.rel_dir.cmp(&b.rel_dir));

    Ok(LoadedWorkspaceConfig {
        project,
        topology,
        standards_md,
        governance_digest: digest.finish(),
        node_docs,
        unmanaged_dirs,
    })
}

fn scan_directory_recursive(
    abs_dir: &Path,
    rel_dir: &RelDirPath,
    nodes: &mut Vec<ManagedNode>,
    docs: &mut BTreeMap<NodeId, NodeDocs>,
    unmanaged_dirs: &mut Vec<RelDirPath>,
    digest: &mut DefaultHasher,
) -> Result<(), WorkspaceLoadError> {
    let mellos_dir = abs_dir.join(".mellos");
    let node_toml_path = mellos_dir.join("node.toml");

    if node_toml_path.exists() {
        let raw = read_text(&node_toml_path)?;
        rel_dir.as_str().hash(digest);
        raw.hash(digest);
        let node = parse_node_toml(rel_dir.clone(), &raw).map_err(|err| {
            WorkspaceLoadError::InvalidNodeToml {
                file: node_toml_path.display().to_string(),
                message: err.to_string(),
            }
        })?;

        let charter_md = read_optional_text(&mellos_dir.join("CHARTER.md"))?;
        charter_md.hash(digest);
        let decisions_md = read_optional_text(&mellos_dir.join("DECISIONS.md"))?;
        let handoff_text = read_optional_text(&mellos_dir.join("HANDOFF.md"))?;
        let handoff_md = (!handoff_text.trim().is_empty()).then_some(handoff_text);

        docs.insert(
            node.id().clone(),
            NodeDocs {
                charter_md,
                decisions_md,
                handoff_md,
            },
        );
        nodes.push(node);
    } else if !rel_dir.is_root() {
        unmanaged_dirs.push(rel_dir.clone());
    }

    let entries = match fs::read_dir(abs_dir) {
        Ok(rd) => rd,
        Err(source) => {
            return Err(WorkspaceLoadError::ReadFailed {
                path: abs_dir.display().to_string(),
                source,
            });
        }
    };

    let mut subdirs: Vec<(String, PathBuf)> = Vec::new();
    for entry in entries {
        let entry = entry.map_err(|source| WorkspaceLoadError::ReadFailed {
            path: abs_dir.display().to_string(),
            source,
        })?;
        let ft = entry
            .file_type()
            .map_err(|source| WorkspaceLoadError::ReadFailed {
                path: entry.path().display().to_string(),
                source,
            })?;
        if !ft.is_dir() {
            continue;
        }
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with('.') || IGNORED_SCAN_DIRS.contains(&name.as_str()) {
            continue;
        }
        subdirs.push((name, entry.path()));
    }
    subdirs.sort_by(|a, b| a.0.cmp(&b.0));

    for (name, child_abs) in subdirs {
        let child_rel_str = if rel_dir.is_root() {
            name
        } else {
            format!("{}/{name}", rel_dir.as_str())
        };
        // A directory whose name is not a valid repository path (e.g. contains `:`) cannot be
        // a node, and nothing in it can be addressed by node scopes either.
        if let Ok(child_rel) = RelDirPath::parse(&child_rel_str) {
            scan_directory_recursive(&child_abs, &child_rel, nodes, docs, unmanaged_dirs, digest)?;
        }
    }

    Ok(())
}

fn read_text(path: &Path) -> Result<String, WorkspaceLoadError> {
    fs::read_to_string(path).map_err(|source| WorkspaceLoadError::ReadFailed {
        path: path.display().to_string(),
        source,
    })
}

/// Reads a governance file that may be absent; any other read failure is an error.
fn read_optional_text(path: &Path) -> Result<String, WorkspaceLoadError> {
    match fs::read_to_string(path) {
        Ok(text) => Ok(text),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(String::new()),
        Err(source) => Err(WorkspaceLoadError::ReadFailed {
            path: path.display().to_string(),
            source,
        }),
    }
}

/// Initializes minimal `.mellos/` governance files at `repo_root` when opening a fresh repo.
pub fn initialize_minimal_workspace(
    repo_root: &RepoRoot,
    project_name: &str,
    default_agent: &AgentKind,
) -> Result<(), RuntimeFileError> {
    let root_path = PathBuf::from(repo_root.as_str());
    let mellos_dir = root_path.join(".mellos");

    let project_toml = format!(
        "schema_version = 1\n\
         name = {name}\n\n\
         [git]\n\
         default_mode = \"single_worktree\"\n\
         sparse_worktree = true\n\
         auto_push = false\n\n\
         [governance]\n\
         max_order_rounds = 3\n\
         soft_pause_on_red = true\n\
         max_recommended_depth = 3\n\
         default_participation = \"lead\"\n\n\
         [concurrency]\n\
         max_active_agents = 4\n\
         wake_policy = \"lru_evict\"\n\
         idle_sleep_minutes = 30\n\n\
         [voice]\n\
         enabled = true\n\
         announce_policy = \"red_and_watched\"\n\
         tts_provider = \"winrt\"\n\
         asr_provider = \"none\"\n\
         ptt_hotkey = \"Alt+Space\"\n",
        name = toml_string(project_name),
    );
    atomic_write_bytes(&mellos_dir.join("project.toml"), project_toml.as_bytes())?;

    let root_node_toml = format!(
        "schema_version = 1\n\
         id = \"root\"\n\
         display_name = {name}\n\
         mode = \"manager\"\n\
         agent = {agent}\n\
         git_mode = \"inherit\"\n\
         own_writable_globs = []\n",
        name = toml_string(project_name),
        agent = toml_string(default_agent.as_str()),
    );
    atomic_write_bytes(&mellos_dir.join("node.toml"), root_node_toml.as_bytes())?;

    let standards_path = mellos_dir.join("STANDARDS.md");
    if !standards_path.exists() {
        let standards = "# Global Engineering Standards\n\n\
            - Zero demo placeholders, fake stubs, or silent fallback hardcodes.\n\
            - Escalate generality erosion via `share_thought(level=\"yellow\"|\"red\")`.\n\
            - Respect directory boundaries strictly; coordinate cross-node edits via work orders.\n";
        atomic_write_bytes(&standards_path, standards.as_bytes())?;
    }

    let charter_path = mellos_dir.join("CHARTER.md");
    if !charter_path.exists() {
        let charter = format!(
            "# Root Manager Charter — {project_name}\n\n\
             ## Mission\n\
             Own top-level architecture, directory boundaries, and cross-module coordination.\n\n\
             ## Non-Goals\n\
             Never edit implementation code inside managed child subtrees.\n"
        );
        atomic_write_bytes(&charter_path, charter.as_bytes())?;
    }

    let waivers_path = mellos_dir.join("waivers.toml");
    if !waivers_path.exists() {
        atomic_write_bytes(&waivers_path, b"schema_version = 1\nwaivers = []\n")?;
    }

    Ok(())
}

/// Atomically writes `<dir>/.mellos/node.toml` for a validated `ManagedNode`.
pub fn write_node_toml(repo_root: &RepoRoot, node: &ManagedNode) -> Result<(), RuntimeFileError> {
    let mellos_dir = node_mellos_dir(repo_root, node.dir());
    let mut out = String::new();
    let _ = writeln!(out, "schema_version = 1");
    let _ = writeln!(out, "id = {}", toml_string(node.id().as_str()));
    let _ = writeln!(
        out,
        "display_name = {}",
        toml_string(node.display_name().as_str())
    );
    let _ = writeln!(out, "mode = {}", toml_string(node.mode().kind_name()));
    if let Some(agent) = node.agent() {
        let _ = writeln!(out, "agent = {}", toml_string(agent.as_str()));
    }
    if !node.fallback_agents().is_empty() {
        let list = node
            .fallback_agents()
            .iter()
            .map(|a| toml_string(a.as_str()))
            .collect::<Vec<_>>()
            .join(", ");
        let _ = writeln!(out, "fallback_agents = [{list}]");
    }
    let _ = writeln!(out, "git_mode = {}", toml_string(node.git_mode().as_str()));
    if node.agent_sandbox() {
        let _ = writeln!(out, "agent_sandbox = true");
    }
    if node.watch_voice() {
        let _ = writeln!(out, "watch_voice = true");
    }

    match node.mode() {
        DirectoryMode::Manager { own_writable_globs } => {
            let list = own_writable_globs
                .iter()
                .map(|g| toml_string(g.as_str()))
                .collect::<Vec<_>>()
                .join(", ");
            let _ = writeln!(out, "own_writable_globs = [{list}]");
        }
        DirectoryMode::Leaf {
            allowed_deps,
            public_api_globs,
        } => {
            let deps = allowed_deps
                .iter()
                .map(|d| toml_string(d.as_str()))
                .collect::<Vec<_>>()
                .join(", ");
            let _ = writeln!(out, "allowed_deps = [{deps}]");
            if !public_api_globs.is_empty() {
                let globs = public_api_globs
                    .iter()
                    .map(|g| toml_string(g.as_str()))
                    .collect::<Vec<_>>()
                    .join(", ");
                let _ = writeln!(out, "public_api_globs = [{globs}]");
            }
        }
        DirectoryMode::Contract {
            allowed_readers,
            approver,
            public_api_globs,
        } => {
            let readers = allowed_readers
                .iter()
                .map(|r| toml_string(r.as_str()))
                .collect::<Vec<_>>()
                .join(", ");
            let _ = writeln!(out, "allowed_readers = [{readers}]");
            let _ = writeln!(out, "approver = {}", toml_string(approver.as_str()));
            if !public_api_globs.is_empty() {
                let globs = public_api_globs
                    .iter()
                    .map(|g| toml_string(g.as_str()))
                    .collect::<Vec<_>>()
                    .join(", ");
                let _ = writeln!(out, "public_api_globs = [{globs}]");
            }
        }
        DirectoryMode::Frozen => {}
        DirectoryMode::Sandbox { expires_at } => {
            if let Some(ts) = expires_at {
                let _ = writeln!(out, "expires_at = {}", toml_string(&ts.to_rfc3339()));
            }
        }
    }

    atomic_write_bytes(&mellos_dir.join("node.toml"), out.as_bytes())
}

/// Atomically writes `<dir>/.mellos/CHARTER.md` from mission & non-goals.
pub fn write_charter_md(
    repo_root: &RepoRoot,
    dir: &RelDirPath,
    display_name: &str,
    mission: Option<&str>,
    non_goals: Option<&str>,
) -> Result<(), RuntimeFileError> {
    let mellos_dir = node_mellos_dir(repo_root, dir);
    let mut out = format!("# Charter — {display_name}\n\n");
    if let Some(m) = mission.map(str::trim).filter(|s| !s.is_empty()) {
        let _ = writeln!(out, "## Mission\n{m}\n");
    }
    if let Some(ng) = non_goals.map(str::trim).filter(|s| !s.is_empty()) {
        let _ = writeln!(out, "## Non-Goals\n{ng}\n");
    }
    atomic_write_bytes(&mellos_dir.join("CHARTER.md"), out.as_bytes())
}

/// Appends a single timestamped decision entry to `<dir>/.mellos/DECISIONS.md`.
pub fn append_decision_md(
    repo_root: &RepoRoot,
    dir: &RelDirPath,
    entry_line: &str,
) -> Result<(), RuntimeFileError> {
    let mellos_dir = node_mellos_dir(repo_root, dir);
    let path = mellos_dir.join("DECISIONS.md");
    let mut existing = fs::read_to_string(&path).unwrap_or_else(|_| "# Decisions\n\n".to_owned());
    if !existing.ends_with('\n') {
        existing.push('\n');
    }
    let _ = writeln!(existing, "- {entry_line}");
    atomic_write_bytes(&path, existing.as_bytes())
}

/// Persists all approved waivers atomically to `.mellos/waivers.toml`.
pub fn write_waivers_toml(
    repo_root: &RepoRoot,
    waivers: &[Waiver],
) -> Result<(), RuntimeFileError> {
    let path = PathBuf::from(repo_root.as_str())
        .join(".mellos")
        .join("waivers.toml");
    let mut out = String::from("schema_version = 1\n");
    if waivers.is_empty() {
        out.push_str("waivers = []\n");
    } else {
        for waiver in waivers {
            out.push_str("\n[[waivers]]\n");
            let _ = writeln!(out, "id = {}", toml_string(waiver.id().as_str()));
            let _ = writeln!(out, "node_id = {}", toml_string(waiver.node_id().as_str()));
            let _ = writeln!(out, "rule = {}", toml_string(waiver.rule().as_str()));
            let _ = writeln!(out, "reason = {}", toml_string(waiver.reason().as_str()));
            let scope = waiver
                .scope_files()
                .iter()
                .map(|p| toml_string(p.as_str()))
                .collect::<Vec<_>>()
                .join(", ");
            let _ = writeln!(out, "scope_files = [{scope}]");
            let _ = writeln!(out, "approved_by_boss = true");
            let _ = writeln!(
                out,
                "approved_at = {}",
                toml_string(&waiver.approved_at().to_rfc3339())
            );
            let _ = writeln!(
                out,
                "approval_rationale = {}",
                toml_string(waiver.approval_rationale().as_str())
            );
            let _ = writeln!(
                out,
                "expires_at = {}",
                toml_string(&waiver.expires_at().to_rfc3339())
            );
        }
    }
    atomic_write_bytes(&path, out.as_bytes())
}

/// Persists updated `ProjectConfig` (e.g. after voice config update) back to `.mellos/project.toml`.
pub fn write_project_toml(
    repo_root: &RepoRoot,
    project: &ProjectConfig,
) -> Result<(), RuntimeFileError> {
    let path = PathBuf::from(repo_root.as_str())
        .join(".mellos")
        .join("project.toml");
    let mut out = String::new();
    let _ = writeln!(out, "schema_version = 1");
    let _ = writeln!(out, "name = {}", toml_string(project.name.as_str()));

    let _ = writeln!(out, "\n[git]");
    let _ = writeln!(
        out,
        "default_mode = {}",
        toml_string(project.git.default_mode().as_str())
    );
    let _ = writeln!(out, "sparse_worktree = {}", project.git.sparse_worktree());
    let _ = writeln!(out, "auto_push = false");

    let _ = writeln!(out, "\n[governance]");
    let _ = writeln!(
        out,
        "max_order_rounds = {}",
        project.governance.max_order_rounds.get()
    );
    let _ = writeln!(
        out,
        "soft_pause_on_red = {}",
        project.governance.soft_pause_on_red
    );
    let _ = writeln!(
        out,
        "max_recommended_depth = {}",
        project.governance.max_recommended_depth.get()
    );
    let _ = writeln!(
        out,
        "default_participation = {}",
        toml_string(project.governance.default_participation.as_str())
    );

    let _ = writeln!(out, "\n[concurrency]");
    let _ = writeln!(
        out,
        "max_active_agents = {}",
        project.concurrency.max_active_agents.get()
    );
    let _ = writeln!(
        out,
        "wake_policy = {}",
        toml_string(project.concurrency.wake_policy.as_str())
    );
    let _ = writeln!(
        out,
        "idle_sleep_minutes = {}",
        project.concurrency.idle_sleep_minutes
    );

    let _ = writeln!(out, "\n[build]");
    if let Some(cmd) = &project.build.build_cmd {
        let _ = writeln!(out, "build_cmd = {}", toml_string(cmd.as_str()));
    }
    if let Some(cmd) = &project.build.test_cmd {
        let _ = writeln!(out, "test_cmd = {}", toml_string(cmd.as_str()));
    }
    let _ = writeln!(out, "singleflight = {}", project.build.singleflight);

    append_voice_toml(&mut out, &project.voice);

    if !project.metrics.languages.is_empty()
        || project.metrics.cpp_compile_commands.is_some()
        || project.metrics.anti_demo_reviewer_agent.is_some()
    {
        let _ = writeln!(out, "\n[metrics]");
        let langs = project
            .metrics
            .languages
            .iter()
            .map(|l| {
                let s = match l {
                    mellos_core::data::project::LanguageKind::Cpp => "cpp",
                    mellos_core::data::project::LanguageKind::Rust => "rust",
                    mellos_core::data::project::LanguageKind::TypeScript => "typescript",
                    mellos_core::data::project::LanguageKind::Python => "python",
                };
                toml_string(s)
            })
            .collect::<Vec<_>>()
            .join(", ");
        let _ = writeln!(out, "languages = [{langs}]");
        if let Some(cc) = &project.metrics.cpp_compile_commands {
            let _ = writeln!(out, "cpp_compile_commands = {}", toml_string(cc.as_str()));
        }
        if let Some(agent) = &project.metrics.anti_demo_reviewer_agent {
            let _ = writeln!(
                out,
                "anti_demo_reviewer_agent = {}",
                toml_string(agent.as_str())
            );
        }
    }

    atomic_write_bytes(&path, out.as_bytes())
}

fn append_voice_toml(out: &mut String, voice: &VoiceConfig) {
    let _ = writeln!(out, "\n[voice]");
    let _ = writeln!(out, "enabled = {}", voice.enabled);
    let _ = writeln!(
        out,
        "announce_policy = {}",
        toml_string(voice.announce_policy.as_str())
    );
    let _ = writeln!(
        out,
        "tts_provider = {}",
        toml_string(voice.tts_provider.as_str())
    );
    let _ = writeln!(
        out,
        "asr_provider = {}",
        toml_string(voice.asr_provider.as_str())
    );
    let _ = writeln!(
        out,
        "ptt_hotkey = {}",
        toml_string(voice.ptt_hotkey.as_str())
    );

    if let Some(tts) = &voice.tts_http {
        let _ = writeln!(out, "\n[voice.tts_http]");
        let _ = writeln!(
            out,
            "endpoint_url = {}",
            toml_string(tts.endpoint_url.as_str())
        );
        if let Some(v) = &tts.voice_id {
            let _ = writeln!(out, "voice_id = {}", toml_string(v.as_str()));
        }
        if let Some(k) = &tts.api_key_env {
            let _ = writeln!(out, "api_key_env = {}", toml_string(k.as_str()));
        }
    }
    if let Some(asr) = &voice.asr_http {
        let _ = writeln!(out, "\n[voice.asr_http]");
        let _ = writeln!(
            out,
            "endpoint_url = {}",
            toml_string(asr.endpoint_url.as_str())
        );
        if let Some(m) = &asr.model {
            let _ = writeln!(out, "model = {}", toml_string(m.as_str()));
        }
        if let Some(k) = &asr.api_key_env {
            let _ = writeln!(out, "api_key_env = {}", toml_string(k.as_str()));
        }
    }
}

/// Resolves `<repo_root>/<dir>/.mellos` cleanly.
#[must_use]
pub fn node_mellos_dir(repo_root: &RepoRoot, dir: &RelDirPath) -> PathBuf {
    let base = PathBuf::from(repo_root.as_str());
    if dir.is_root() {
        base.join(".mellos")
    } else {
        base.join(dir.as_str()).join(".mellos")
    }
}

/// Resolves `<repo_root>/<dir>` cleanly.
#[must_use]
pub fn node_abs_dir(repo_root: &RepoRoot, dir: &RelDirPath) -> PathBuf {
    let base = PathBuf::from(repo_root.as_str());
    if dir.is_root() {
        base
    } else {
        base.join(dir.as_str())
    }
}

/// Inspects a directory on disk to determine whether it is empty and count contained files.
pub fn inspect_directory_contents(abs_dir: &Path) -> Result<(bool, u64), std::io::Error> {
    if !abs_dir.exists() {
        return Ok((true, 0));
    }
    let mut has_any_entry = false;
    let mut file_count = 0u64;
    count_recursive(abs_dir, &mut has_any_entry, &mut file_count)?;
    Ok((!has_any_entry, file_count))
}

fn count_recursive(
    dir: &Path,
    has_any_entry: &mut bool,
    file_count: &mut u64,
) -> Result<(), std::io::Error> {
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        *has_any_entry = true;
        let ft = entry.file_type()?;
        if ft.is_dir() {
            count_recursive(&entry.path(), has_any_entry, file_count)?;
        } else {
            *file_count = file_count.saturating_add(1);
        }
    }
    Ok(())
}

/// Extracts up to `max_entries` recent non-empty decision bullet lines from `DECISIONS.md`.
#[must_use]
pub fn recent_decision_lines(decisions_md: &str, max_entries: usize) -> Vec<String> {
    let lines: Vec<String> = decisions_md
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .map(|l| l.strip_prefix("- ").unwrap_or(l).to_owned())
        .collect();
    if lines.len() <= max_entries {
        lines
    } else {
        lines[lines.len() - max_entries..].to_vec()
    }
}

fn toml_string(value: &str) -> String {
    serde_json::to_string(value).unwrap_or_else(|_| "\"\"".to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn initialize_and_load_workspace_round_trip() {
        let dir = std::env::temp_dir().join(crate::id_gen::generate_prefixed_id("mellos_ws_load"));
        fs::create_dir_all(dir.join("Source/GameCore")).expect("create dirs");
        let root = RepoRoot::parse(&dir.display().to_string()).expect("repo root");

        initialize_minimal_workspace(&root, "AGame", &AgentKind::Agy).expect("init workspace");
        let loaded = load_workspace_from_disk(&root).expect("load workspace");
        assert_eq!(loaded.project.name.as_str(), "AGame");
        assert_eq!(loaded.topology.root().id().as_str(), "root");
        assert!(
            loaded
                .unmanaged_dirs
                .iter()
                .any(|u| u.rel_dir == "Source/GameCore")
        );

        let _ = fs::remove_dir_all(&dir);
    }
}
