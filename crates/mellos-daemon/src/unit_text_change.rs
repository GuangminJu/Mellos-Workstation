//! What a running agent is told when a text it works under changes on disk: a charter, its
//! own or one above it, or the instructions written for it alone.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;

use mellos_core::data::node::NodeId;
use mellos_core::data::text::NonEmptyText;
use mellos_core::data::tree::TreeTopology;
use mellos_store::workspaces::WorkspaceId;

use crate::api_error::ApiError;
use crate::orchestrator::{Orchestrator, node_not_found};
use crate::runtime_files::atomic_write_bytes;
use crate::workspace_loader::{UnitText, node_mellos_dir};

/// The units whose text reads differently in `after`, gained one or lost it.
#[must_use]
pub fn changed_texts(
    before: &BTreeMap<NodeId, String>,
    after: &BTreeMap<NodeId, String>,
) -> BTreeSet<NodeId> {
    before
        .keys()
        .chain(after.keys())
        .filter(|id| before.get(*id) != after.get(*id))
        .cloned()
        .collect()
}

/// The notice for `unit`, which works under its own charter and those of the units above it;
/// `None` when none of them is in `changed`.
#[must_use]
pub fn charter_change_notice(
    tree: &TreeTopology,
    charters: &BTreeMap<NodeId, String>,
    unit: &NodeId,
    changed: &BTreeSet<NodeId>,
) -> Option<NonEmptyText> {
    let mut notice = String::new();
    if changed.contains(unit) {
        let _ = write!(
            notice,
            "Your charter was changed. It replaces the one you were given. It now reads:\n\n{}",
            charter_text(charters, unit)
        );
    }
    for above in tree.ancestors_of(unit) {
        if !changed.contains(&above) {
            continue;
        }
        if !notice.is_empty() {
            notice.push_str("\n\n");
        }
        let _ = write!(
            notice,
            "The charter of `{above}`, a unit above you, was changed. It now reads:\n\n{}",
            charter_text(charters, &above)
        );
    }
    NonEmptyText::parse(&notice).ok()
}

fn charter_text<'a>(charters: &'a BTreeMap<NodeId, String>, unit: &NodeId) -> &'a str {
    charters
        .get(unit)
        .map_or("(this unit has no charter now)", |charter| charter.trim())
}

/// The notice for `unit` when the instructions written for it are in `changed`.
#[must_use]
pub fn instructions_change_notice(
    instructions: &BTreeMap<NodeId, String>,
    unit: &NodeId,
    changed: &BTreeSet<NodeId>,
) -> Option<NonEmptyText> {
    if !changed.contains(unit) {
        return None;
    }
    let text = instructions
        .get(unit)
        .map_or("(there are none now)", |text| text.trim());
    NonEmptyText::parse(&format!(
        "The instructions written for you alone were changed. They replace the ones you were \
         given. They now read:\n\n{text}"
    ))
    .ok()
}

impl Orchestrator {
    /// Replaces one of the unit's texts on disk. The reload that follows tells the running
    /// agents that work under it.
    pub fn set_unit_text(
        &self,
        workspace_id: &WorkspaceId,
        node_id: &NodeId,
        which: UnitText,
        text: &str,
    ) -> Result<(), ApiError> {
        let file = self.with_workspace(workspace_id, |ws| {
            let node = ws
                .config
                .topology
                .get(node_id)
                .ok_or_else(|| node_not_found(node_id))?;
            Ok(node_mellos_dir(&ws.repo_root, node.dir()).join(which.file_name()))
        })?;
        atomic_write_bytes(&file, text.as_bytes()).map_err(|err| {
            ApiError::internal(format!("cannot write {}: {err}", which.file_name()))
        })?;
        self.reload_workspace(workspace_id)
    }
}

#[cfg(test)]
mod tests {
    use mellos_core::data::node::{AgentKind, ManagedNode};
    use mellos_core::data::paths::RelDirPath;

    use super::*;

    fn id(text: &str) -> NodeId {
        NodeId::parse(text).expect("node id")
    }

    fn tree() -> TreeTopology {
        let unit = |name: &str, dir: &str| {
            ManagedNode::new(
                id(name),
                NonEmptyText::parse(name).expect("name"),
                RelDirPath::parse(dir).expect("dir"),
                AgentKind::parse("claude").expect("agent"),
            )
        };
        TreeTopology::build(vec![
            unit("root", ""),
            unit("source", "Source"),
            unit("source/core", "Source/Core"),
            unit("docs", "Docs"),
        ])
        .expect("tree")
    }

    fn charters(entries: &[(&str, &str)]) -> BTreeMap<NodeId, String> {
        entries
            .iter()
            .map(|(unit, text)| (id(unit), (*text).to_owned()))
            .collect()
    }

    #[test]
    fn a_charter_that_reads_differently_appeared_or_went_is_changed() {
        let before = charters(&[("root", "a"), ("source", "b"), ("docs", "c")]);
        let after = charters(&[("root", "a"), ("source", "B"), ("source/core", "d")]);

        assert_eq!(
            changed_texts(&before, &after),
            BTreeSet::from([id("source"), id("source/core"), id("docs")])
        );
    }

    #[test]
    fn a_unit_is_told_of_its_own_charter_and_of_those_above_it_only() {
        let tree = tree();
        let now = charters(&[("source", "Keep the engine small.")]);
        let changed = BTreeSet::from([id("source")]);

        let own = charter_change_notice(&tree, &now, &id("source"), &changed).expect("notice");
        assert!(own.as_str().starts_with("Your charter was changed."));
        assert!(own.as_str().ends_with("Keep the engine small."));

        let below =
            charter_change_notice(&tree, &now, &id("source/core"), &changed).expect("notice");
        assert!(below.as_str().starts_with("The charter of `source`"));

        assert!(charter_change_notice(&tree, &now, &id("docs"), &changed).is_none());
        assert!(charter_change_notice(&tree, &now, &id("root"), &changed).is_none());
    }

    #[test]
    fn only_the_unit_itself_is_told_of_the_instructions_written_for_it() {
        let now = charters(&[("source", "Ask before renaming.")]);
        let changed = BTreeSet::from([id("source")]);

        let own = instructions_change_notice(&now, &id("source"), &changed).expect("notice");
        assert!(own.as_str().ends_with("Ask before renaming."));
        assert!(instructions_change_notice(&now, &id("source/core"), &changed).is_none());
    }

    #[test]
    fn a_unit_that_lost_its_charter_is_told_so() {
        let notice = charter_change_notice(
            &tree(),
            &BTreeMap::new(),
            &id("docs"),
            &BTreeSet::from([id("docs")]),
        )
        .expect("notice");
        assert!(notice.as_str().ends_with("(this unit has no charter now)"));
    }
}
