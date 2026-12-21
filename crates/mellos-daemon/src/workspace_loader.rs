use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use mellos_core::data::node::{ManagedNode, NodeId};
use mellos_core::data::paths::{RelDirPath, RepoRoot};
use mellos_core::data::project::ProjectConfig;
use mellos_core::data::tree::TreeTopology;
use mellos_core::parse::node_parser::{parse_node_toml, render_node_toml};
use mellos_core::parse::project_parser::parse_project_toml;
use mellos_core::rules::path_ownership::resolve_dir_owner;
use mellos_core::rules::unit_files::{UnitFiles, unit_files};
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
    #[error("'{path}': {message}")]
    InvalidFile { path: String, message: String },
    #[error("the units do not form a tree: {message}")]
    InvalidTopology { message: String },
}

/// Everything Mellos reads from the `.mellos` directories of one repository.
#[derive(Debug, Clone)]
pub struct LoadedWorkspaceConfig {
    pub project: ProjectConfig,
    pub topology: TreeTopology,
    /// Units whose `CHARTER.md` is absent or blank have no entry.
    pub charters: BTreeMap<NodeId, String>,
    /// Units whose `INSTRUCTIONS.md` is absent or blank have no entry.
    pub instructions: BTreeMap<NodeId, String>,
    pub unmanaged_dirs: Vec<UnmanagedDirDto>,
}

#[derive(Default)]
struct ScannedUnits {
    nodes: Vec<ManagedNode>,
    charters: BTreeMap<NodeId, String>,
    instructions: BTreeMap<NodeId, String>,
    unmanaged_dirs: Vec<RelDirPath>,
}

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
    let project = parse_project_toml(&read_text(&project_path)?).map_err(|err| {
        WorkspaceLoadError::InvalidFile {
            path: project_path.display().to_string(),
            message: err.to_string(),
        }
    })?;

    let mut found = ScannedUnits::default();
    scan_directory_recursive(&root_path, &RelDirPath::root(), &mut found)?;

    let topology =
        TreeTopology::build(found.nodes).map_err(|err| WorkspaceLoadError::InvalidTopology {
            message: err.to_string(),
        })?;
    let unmanaged_dirs = found
        .unmanaged_dirs
        .into_iter()
        .map(|rel_dir| UnmanagedDirDto {
            owner_node_id: resolve_dir_owner(&topology, &rel_dir).owner_id,
            rel_dir,
        })
        .collect();

    Ok(LoadedWorkspaceConfig {
        project,
        topology,
        charters: found.charters,
        instructions: found.instructions,
        unmanaged_dirs,
    })
}

fn scan_directory_recursive(
    abs_dir: &Path,
    rel_dir: &RelDirPath,
    found: &mut ScannedUnits,
) -> Result<(), WorkspaceLoadError> {
    let mellos_dir = abs_dir.join(".mellos");
    let node_toml_path = mellos_dir.join("node.toml");

    if node_toml_path.exists() {
        let node =
            parse_node_toml(rel_dir.clone(), &read_text(&node_toml_path)?).map_err(|err| {
                WorkspaceLoadError::InvalidFile {
                    path: node_toml_path.display().to_string(),
                    message: err.to_string(),
                }
            })?;
        if let Some(charter) = read_unit_text(&mellos_dir.join(UnitText::Charter.file_name()))? {
            found.charters.insert(node.id().clone(), charter);
        }
        if let Some(instructions) =
            read_unit_text(&mellos_dir.join(UnitText::Instructions.file_name()))?
        {
            found.instructions.insert(node.id().clone(), instructions);
        }
        found.nodes.push(node);
    } else if !rel_dir.is_root() {
        found.unmanaged_dirs.push(rel_dir.clone());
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
        // a unit.
        if let Ok(child_rel) = RelDirPath::parse(&child_rel_str) {
            scan_directory_recursive(&child_abs, &child_rel, found)?;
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

/// The free texts a unit keeps in its `.mellos` directory.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UnitText {
    /// What the unit is responsible for; the units below it are shown it too.
    Charter,
    /// What is asked of the unit itself; no other unit is shown it.
    Instructions,
}

impl UnitText {
    #[must_use]
    pub fn file_name(self) -> &'static str {
        match self {
            Self::Charter => "CHARTER.md",
            Self::Instructions => "INSTRUCTIONS.md",
        }
    }

    #[must_use]
    pub fn is_file_name(name: &str) -> bool {
        [Self::Charter, Self::Instructions]
            .iter()
            .any(|text| text.file_name() == name)
    }
}

fn read_unit_text(path: &Path) -> Result<Option<String>, WorkspaceLoadError> {
    match fs::read_to_string(path) {
        Ok(text) => Ok(Some(text).filter(|text| !text.trim().is_empty())),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(source) => Err(WorkspaceLoadError::ReadFailed {
            path: path.display().to_string(),
            source,
        }),
    }
}

/// Writes `<unit dir>/.mellos/node.toml` and `CHARTER.md`, creating the directory when needed.
pub fn write_unit_files(
    repo_root: &RepoRoot,
    node: &ManagedNode,
    mission: &str,
) -> Result<(), RuntimeFileError> {
    write_unit_files_to(
        &node_mellos_dir(repo_root, node.dir()),
        &unit_files(node, mission),
    )
}

/// Replaces `<unit dir>/.mellos/node.toml` with what `node` says now.
pub fn write_node_toml(repo_root: &RepoRoot, node: &ManagedNode) -> Result<(), RuntimeFileError> {
    atomic_write_bytes(
        &node_mellos_dir(repo_root, node.dir()).join("node.toml"),
        render_node_toml(node).as_bytes(),
    )
}

fn write_unit_files_to(mellos_dir: &Path, files: &UnitFiles) -> Result<(), RuntimeFileError> {
    atomic_write_bytes(&mellos_dir.join("node.toml"), files.node_toml.as_bytes())?;
    atomic_write_bytes(
        &mellos_dir.join(UnitText::Charter.file_name()),
        files.charter_md.as_bytes(),
    )
}

pub fn node_mellos_dir(repo_root: &RepoRoot, dir: &RelDirPath) -> PathBuf {
    let base = PathBuf::from(repo_root.as_str());
    if dir.is_root() {
        base.join(".mellos")
    } else {
        base.join(dir.as_str()).join(".mellos")
    }
}

#[must_use]
pub fn node_abs_dir(repo_root: &RepoRoot, dir: &RelDirPath) -> PathBuf {
    let base = PathBuf::from(repo_root.as_str());
    if dir.is_root() {
        base
    } else {
        base.join(dir.as_str())
    }
}

#[cfg(test)]
mod tests {
    use mellos_core::data::node::AgentKind;
    use mellos_core::data::text::NonEmptyText;
    use mellos_core::rules::unit_files::new_workspace_files;

    use super::*;

    #[test]
    fn initialize_and_load_workspace_round_trip() {
        let dir = std::env::temp_dir().join(crate::id_gen::generate_prefixed_id("mellos_ws_load"));
        fs::create_dir_all(dir.join("Source/GameCore")).expect("create dirs");
        let root = RepoRoot::parse(&dir.display().to_string()).expect("repo root");

        let name = NonEmptyText::parse("AGame").expect("name");
        let files = new_workspace_files(&name, AgentKind::Agy);
        let mellos_dir = node_mellos_dir(&root, &RelDirPath::root());
        atomic_write_bytes(
            &mellos_dir.join("project.toml"),
            files.project_toml.as_bytes(),
        )
        .expect("project.toml");
        write_unit_files_to(&mellos_dir, &files.root).expect("root unit files");
        let loaded = load_workspace_from_disk(&root).expect("load workspace");
        assert_eq!(loaded.project.name.as_str(), "AGame");
        assert_eq!(loaded.topology.root_id().as_str(), "root");
        assert!(loaded.charters.contains_key(loaded.topology.root_id()));
        assert!(
            loaded
                .unmanaged_dirs
                .iter()
                .any(|u| u.rel_dir.as_str() == "Source/GameCore")
        );

        let _ = fs::remove_dir_all(&dir);
    }
}
