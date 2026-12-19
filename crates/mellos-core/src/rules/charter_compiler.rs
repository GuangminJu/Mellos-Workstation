use std::fmt::Write;

use thiserror::Error;

use crate::data::boss_profile::BossProfile;
use crate::data::node::{ManagedNode, NodeId};
use crate::data::text::NonEmptyText;
use crate::data::tree::TreeTopology;

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum BriefError {
    #[error("unit '{node_id}' is not in the tree")]
    NodeNotFound { node_id: NodeId },
}

#[derive(Debug, Clone)]
pub struct BriefInput {
    pub project_name: NonEmptyText,
    pub node_id: NodeId,
    pub node_charter: Option<String>,
    /// Charters of the units above, nearest superior first; units without a charter are left out.
    pub superior_charters: Vec<(NodeId, String)>,
    /// How the agent invokes the `mellos` command, e.g. its absolute path in quotes.
    pub mellos_command: String,
    pub boss: BossProfile,
}

fn describe_unit(node: &ManagedNode) -> String {
    format!("`{}` ({})", node.id(), node.display_name())
}

fn write_identity(out: &mut String, tree: &TreeTopology, node: &ManagedNode, project: &str) {
    let _ = writeln!(out, "## Who you are\n");
    let _ = writeln!(
        out,
        "You are the agent of unit {} in project {project}.",
        describe_unit(node)
    );
    if node.dir().is_root() {
        let _ = writeln!(out, "Your directory is the project root.");
    } else {
        let _ = writeln!(out, "Your directory is `{}`.", node.dir());
    }
    match tree.parent_of(node.id()).and_then(|id| tree.get(id)) {
        Some(superior) => {
            let _ = writeln!(out, "Your superior is unit {}.", describe_unit(superior));
        }
        None => {
            let _ = writeln!(
                out,
                "You are the root unit. Your superior is the BOSS, the person who runs this project."
            );
        }
    }
    let subordinates: Vec<String> = tree
        .children_of(node.id())
        .iter()
        .filter_map(|id| tree.get(id))
        .map(|child| format!("{} in `{}`", describe_unit(child), child.dir()))
        .collect();
    if subordinates.is_empty() {
        let _ = writeln!(out, "You have no subordinates.");
    } else {
        let _ = writeln!(
            out,
            "Your direct subordinates are: {}.",
            subordinates.join("; ")
        );
    }
}

fn write_charters(out: &mut String, input: &BriefInput) {
    let _ = writeln!(out, "\n## Your charter\n");
    match input.node_charter.as_deref().map(str::trim) {
        Some(charter) if !charter.is_empty() => {
            let _ = writeln!(out, "{charter}");
        }
        _ => {
            let _ = writeln!(out, "This unit has no charter yet.");
        }
    }
    if input.superior_charters.is_empty() {
        return;
    }
    let _ = writeln!(out, "\n## Charters of the units above you");
    for (node_id, charter) in &input.superior_charters {
        let _ = writeln!(out, "\n### `{node_id}`\n\n{}", charter.trim());
    }
}

fn write_conventions(out: &mut String, is_root: bool, has_subordinates: bool, mellos: &str) {
    let _ = writeln!(
        out,
        "\n## Files\n\n\
         A file belongs to the nearest unit at or above its directory. Change only your own \
         files. When a file of another unit has to change, do not edit it: tell the unit that \
         owns it, through your superior or your subordinate."
    );

    let _ = writeln!(out, "\n## How to talk\n");
    if is_root {
        let _ = writeln!(
            out,
            "- You have no superior unit. Ask the BOSS and report to the BOSS in this terminal."
        );
    } else {
        let _ = writeln!(
            out,
            "- `{mellos} tell-superior --body \"...\"` sends a question or a result to your superior."
        );
    }
    if has_subordinates {
        let _ = writeln!(
            out,
            "- `{mellos} tell-subordinate --to <unit> --body \"...\"` sends a plan or an assignment to one of your direct subordinates. A subordinate that is not running is started by the message; each one is a whole agent that costs memory and usage, so start only the ones the work needs now."
        );
    }
    let _ = writeln!(
        out,
        "- When you are asked something you can answer, answer it yourself. Pass up what you \
         cannot answer, and attach your own view of it."
    );
    let _ = writeln!(
        out,
        "- `{mellos} report-status --summary \"...\" --state working|waiting` records what you \
         are doing. Call it every time what you are doing changes."
    );
    let _ = writeln!(
        out,
        "- `{mellos} create-unit` makes a directory under your own directory a unit that \
         reports to you; `{mellos} get-tree` shows every unit; `{mellos} tools` lists every \
         command with its arguments."
    );
}

pub fn compile_session_brief(
    tree: &TreeTopology,
    input: &BriefInput,
) -> Result<String, BriefError> {
    let node = tree
        .get(&input.node_id)
        .ok_or_else(|| BriefError::NodeNotFound {
            node_id: input.node_id.clone(),
        })?;
    let is_root = tree.parent_of(node.id()).is_none();
    let has_subordinates = !tree.children_of(node.id()).is_empty();

    let mut out = String::from("# Mellos session brief\n\n");
    write_identity(&mut out, tree, node, input.project_name.as_str());
    write_charters(&mut out, input);
    write_conventions(&mut out, is_root, has_subordinates, &input.mellos_command);

    let boss_lines = input.boss.agent_instructions();
    if !boss_lines.is_empty() {
        let _ = writeln!(out, "\n## The BOSS\n");
        for line in boss_lines {
            let _ = writeln!(out, "- {line}");
        }
    }

    let _ = writeln!(
        out,
        "\n## Emergency stop\n\n\
         When a message says the emergency stop is on, stop what you are doing at once, change \
         nothing more, and wait for the BOSS."
    );
    let _ = writeln!(
        out,
        "\n## The mellos command\n\n\
         The `mellos` command is at {}. Messages for you arrive in this terminal under a \
         `[MELLOS MESSAGE | FROM: ...]` header, and their `[REPLY: ...]` line says how to answer.",
        input.mellos_command
    );
    Ok(out)
}
