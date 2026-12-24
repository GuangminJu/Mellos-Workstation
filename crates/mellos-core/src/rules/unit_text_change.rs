//! What a running agent is told when a text it works under changes on disk: a charter, its
//! own or one above it, or the instructions written for it alone.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;

use crate::data::node::NodeId;
use crate::data::text::NonEmptyText;
use crate::data::tree::TreeTopology;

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
