use crate::data::node::{AgentKind, ManagedNode, NodeId};
use crate::data::paths::RelDirPath;
use crate::data::project::{ProjectConfig, SchemaVersion};
use crate::data::text::NonEmptyText;
use crate::parse::node_parser::render_node_toml;
use crate::parse::project_parser::render_project_toml;

pub const MELLOS_DIR_NAME: &str = ".mellos";
pub const AUDITOR_DIR_NAME: &str = "auditor";
pub const AUDITOR_DEFAULT_ID: &str = "auditor";
pub const AUDITOR_DEFAULT_DISPLAY_NAME: &str = "Auditor";
pub const PROJECT_TOML_FILE_NAME: &str = "project.toml";
pub const NODE_TOML_FILE_NAME: &str = "node.toml";
pub const CHARTER_FILE_NAME: &str = "CHARTER.md";
pub const INSTRUCTIONS_FILE_NAME: &str = "INSTRUCTIONS.md";
pub const CODEX_THREAD_FILE_NAME: &str = "codex-thread";
pub const AGY_CONVERSATION_FILE_NAME: &str = "agy-conversation";

const ROOT_UNIT_MISSION: &str = "Own the whole project: split it into units, give each unit its mission, and answer to the BOSS.";
pub const AUDITOR_UNIT_MISSION: &str = "Maintain the operating quality of this organization and correct every unit's behavior: inspect conversations, messages, tickets, charters, and screens across all units regardless of directory boundaries, spot faults, shortcuts, misunderstandings, or rule violations, and send direct corrective messages to the responsible units. Answer only to the BOSS in this terminal.";

/// The free texts a unit keeps in its `.mellos` directory.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum UnitText {
    /// What the unit is responsible for; the units below it are shown it too.
    Charter,
    /// What is asked of the unit itself; no other unit is shown it.
    Instructions,
}

impl UnitText {
    #[must_use]
    pub const fn file_name(self) -> &'static str {
        match self {
            Self::Charter => CHARTER_FILE_NAME,
            Self::Instructions => INSTRUCTIONS_FILE_NAME,
        }
    }

    #[must_use]
    pub fn is_file_name(name: &str) -> bool {
        matches!(name, CHARTER_FILE_NAME | INSTRUCTIONS_FILE_NAME)
    }
}

/// Whether `name` is one of the `.mellos` files that define the workspace or a unit's texts
/// (`project.toml`, `node.toml`, `CHARTER.md`, `INSTRUCTIONS.md`).
#[must_use]
pub fn is_workspace_config_file_name(name: &str) -> bool {
    matches!(name, PROJECT_TOML_FILE_NAME | NODE_TOML_FILE_NAME) || UnitText::is_file_name(name)
}

/// The text of the files in the `.mellos` directory of a unit.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnitFiles {
    pub node_toml: String,
    pub charter_md: String,
}

/// The text of the files in the `.mellos` directory of a new workspace's root.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkspaceFiles {
    pub project_toml: String,
    pub root: UnitFiles,
}

#[must_use]
pub fn unit_files(node: &ManagedNode, mission: &str) -> UnitFiles {
    UnitFiles {
        node_toml: render_node_toml(node),
        charter_md: format!("# {}\n\n{}\n", node.display_name(), mission.trim()),
    }
}

/// A workspace of one root unit that runs `root_agent`.
#[must_use]
pub fn new_workspace_files(name: &NonEmptyText, root_agent: AgentKind) -> WorkspaceFiles {
    let project = ProjectConfig {
        schema_version: SchemaVersion::V1,
        name: name.clone(),
    };
    let root = ManagedNode::new(
        NodeId::parse("root").expect("'root' is a valid node id"),
        name.clone(),
        RelDirPath::root(),
        root_agent,
    );
    WorkspaceFiles {
        project_toml: render_project_toml(&project),
        root: unit_files(&root, ROOT_UNIT_MISSION),
    }
}

/// Derives a canonical `NodeId` from a unit's directory path in lower-case kebab segments,
/// e.g. `Source/GameCore` gives `source/game-core`.
///
/// Returns `None` for the repository root, for paths with no ASCII letters or digits, or when the
/// resulting identifier exceeds `MAX_NODE_ID_LEN` (callers may then fall back to a generated id).
#[must_use]
pub fn derive_node_id_from_dir(dir: &RelDirPath) -> Option<NodeId> {
    let segments: Vec<String> = dir
        .segments()
        .map(slugify_segment)
        .filter(|segment| !segment.is_empty())
        .collect();
    if segments.is_empty() {
        return None;
    }
    NodeId::parse(&segments.join("/")).ok()
}

fn slugify_segment(seg: &str) -> String {
    let mut out = String::new();
    let mut prev_lower = false;
    for ch in seg.chars() {
        if ch.is_ascii_uppercase() {
            if prev_lower && !out.ends_with('-') {
                out.push('-');
            }
            out.push(ch.to_ascii_lowercase());
            prev_lower = false;
        } else if ch.is_ascii_alphanumeric() {
            out.push(ch);
            prev_lower = ch.is_ascii_lowercase();
        } else if !out.is_empty() && !out.ends_with('-') {
            out.push('-');
            prev_lower = false;
        }
    }
    out.trim_matches('-').to_owned()
}
