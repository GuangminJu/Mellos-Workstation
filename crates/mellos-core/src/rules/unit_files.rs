use crate::data::node::{AgentKind, ManagedNode, NodeId};
use crate::data::paths::RelDirPath;
use crate::data::project::{ProjectConfig, SchemaVersion};
use crate::data::text::NonEmptyText;
use crate::parse::node_parser::render_node_toml;
use crate::parse::project_parser::render_project_toml;

const ROOT_UNIT_MISSION: &str = "Own the whole project: split it into units, give each unit its mission, and answer to the BOSS.";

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
