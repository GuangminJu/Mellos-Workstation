use std::collections::{BTreeMap, HashSet};

use thiserror::Error;

use crate::data::node::NodeId;
use crate::data::ticket::{Ticket, TicketActor, TicketId, TicketStatus};
use crate::data::tree::TreeTopology;

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum TicketRuleError {
    #[error("unit '{node_id}' does not exist in this workspace")]
    UnknownUnit { node_id: NodeId },
    #[error(
        "unit '{caller}' cannot assign a ticket to '{assignee}' (only self, direct subordinates, direct superior, or peers)"
    )]
    CannotAssign { caller: NodeId, assignee: NodeId },
    #[error(
        "unit '{caller}' cannot modify ticket #{number} (only its assignee, creator, or an ancestor of its assignee may update it)"
    )]
    CannotModify { caller: NodeId, number: u64 },
    #[error("parent ticket '{parent_id}' is cancelled and cannot accept child tickets")]
    ParentCancelled { parent_id: TicketId },
    #[error("setting parent '{parent_id}' would create a cycle in the ticket tree")]
    CircularParent { parent_id: TicketId },
}

/// Validates whether `actor` may assign a ticket to `assignee` in `topology`.
///
/// - The BOSS may assign any unit in the tree.
/// - A unit may assign itself, any direct subordinate, its direct superior, or a peer under the
///   same superior.
pub fn validate_ticket_assignment(
    topology: &TreeTopology,
    actor: &TicketActor,
    assignee: &NodeId,
) -> Result<(), TicketRuleError> {
    if topology.get(assignee).is_none() {
        return Err(TicketRuleError::UnknownUnit {
            node_id: assignee.clone(),
        });
    }
    let Some(caller) = actor.unit_id() else {
        return Ok(());
    };
    let allowed = caller == assignee
        || topology.parent_of(assignee) == Some(caller)
        || topology.parent_of(caller) == Some(assignee)
        || topology.peers_of(caller).contains(assignee);
    if allowed {
        Ok(())
    } else {
        Err(TicketRuleError::CannotAssign {
            caller: caller.clone(),
            assignee: assignee.clone(),
        })
    }
}

/// Validates whether `actor` may update `ticket` (and optionally reassign it to `next_assignee`).
pub fn validate_ticket_update(
    topology: &TreeTopology,
    actor: &TicketActor,
    ticket: &Ticket,
    next_assignee: Option<&NodeId>,
) -> Result<(), TicketRuleError> {
    if let Some(caller) = actor.unit_id() {
        let is_assignee = &ticket.assignee == caller;
        let is_creator = ticket.created_by.unit_id() == Some(caller);
        let is_superior_of_assignee = topology.ancestors_of(&ticket.assignee).contains(caller);
        if !is_assignee && !is_creator && !is_superior_of_assignee {
            return Err(TicketRuleError::CannotModify {
                caller: caller.clone(),
                number: ticket.number,
            });
        }
    }
    if let Some(assignee) = next_assignee {
        validate_ticket_assignment(topology, actor, assignee)?;
    }
    Ok(())
}

/// Ensures linking `child_id` (if updating an existing ticket) under `parent` is valid and acyclic.
pub fn validate_parent_link(
    child_id: Option<&TicketId>,
    parent: &Ticket,
    all_tickets: &BTreeMap<TicketId, Ticket>,
) -> Result<(), TicketRuleError> {
    if parent.status == TicketStatus::Cancelled {
        return Err(TicketRuleError::ParentCancelled {
            parent_id: parent.id.clone(),
        });
    }
    let Some(child_id) = child_id else {
        return Ok(());
    };
    if &parent.id == child_id {
        return Err(TicketRuleError::CircularParent {
            parent_id: parent.id.clone(),
        });
    }
    let mut visited = HashSet::new();
    let mut cursor = Some(&parent.id);
    while let Some(current_id) = cursor {
        if current_id == child_id || !visited.insert(current_id) {
            return Err(TicketRuleError::CircularParent {
                parent_id: parent.id.clone(),
            });
        }
        cursor = all_tickets
            .get(current_id)
            .and_then(|ticket| ticket.parent_id.as_ref());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::data::node::{AgentKind, ManagedNode};
    use crate::data::paths::RelDirPath;
    use crate::data::text::NonEmptyText;
    use crate::data::ticket::TicketPriority;
    use crate::data::timestamp::TimestampMs;
    use crate::data::workspace::WorkspaceId;

    fn sample_tree() -> TreeTopology {
        let mk = |dir: &str, id: &str| {
            ManagedNode::new(
                NodeId::parse(id).unwrap(),
                NonEmptyText::parse(id).unwrap(),
                RelDirPath::parse(dir).unwrap(),
                AgentKind::Claude,
            )
        };
        TreeTopology::build(vec![
            mk("", "root"),
            mk("source", "source"),
            mk("source/combat", "source/combat"),
            mk("source/ui", "source/ui"),
            mk("docs", "docs"),
        ])
        .unwrap()
    }

    fn make_ticket(
        id: &str,
        number: u64,
        parent: Option<&str>,
        assignee: &str,
        by: TicketActor,
    ) -> Ticket {
        Ticket {
            id: TicketId::parse(id).unwrap(),
            workspace_id: WorkspaceId::parse("ws_1").unwrap(),
            number,
            parent_id: parent.map(|raw| TicketId::parse(raw).unwrap()),
            title: NonEmptyText::parse("Fix issue").unwrap(),
            description: String::new(),
            status: TicketStatus::Open,
            priority: TicketPriority::Normal,
            assignee: NodeId::parse(assignee).unwrap(),
            created_by: by,
            created_at: TimestampMs::from_epoch_ms(1_700_000_000_000),
            updated_at: TimestampMs::from_epoch_ms(1_700_000_000_000),
            closed_at: None,
        }
    }

    #[test]
    fn enforces_assignment_hierarchy_for_units_and_boss() {
        let tree = sample_tree();
        let combat = TicketActor::Unit {
            node_id: NodeId::parse("source/combat").unwrap(),
        };
        let source = NodeId::parse("source").unwrap();
        let ui = NodeId::parse("source/ui").unwrap();
        let docs = NodeId::parse("docs").unwrap();

        assert!(validate_ticket_assignment(&tree, &TicketActor::Boss, &docs).is_ok());
        assert!(
            validate_ticket_assignment(&tree, &combat, &NodeId::parse("source/combat").unwrap())
                .is_ok()
        );
        assert!(validate_ticket_assignment(&tree, &combat, &source).is_ok());
        assert!(validate_ticket_assignment(&tree, &combat, &ui).is_ok());
        assert!(matches!(
            validate_ticket_assignment(&tree, &combat, &docs),
            Err(TicketRuleError::CannotAssign { .. })
        ));
    }

    #[test]
    fn allows_assignee_creator_and_ancestors_to_update_but_blocks_unrelated_unit() {
        let tree = sample_tree();
        let ticket = make_ticket("tkt_1", 1, None, "source/combat", TicketActor::Boss);

        let combat = TicketActor::Unit {
            node_id: NodeId::parse("source/combat").unwrap(),
        };
        let root = TicketActor::Unit {
            node_id: NodeId::parse("root").unwrap(),
        };
        let docs = TicketActor::Unit {
            node_id: NodeId::parse("docs").unwrap(),
        };

        assert!(validate_ticket_update(&tree, &TicketActor::Boss, &ticket, None).is_ok());
        assert!(validate_ticket_update(&tree, &combat, &ticket, None).is_ok());
        assert!(validate_ticket_update(&tree, &root, &ticket, None).is_ok());
        assert!(matches!(
            validate_ticket_update(&tree, &docs, &ticket, None),
            Err(TicketRuleError::CannotModify { .. })
        ));
    }

    #[test]
    fn rejects_cancelled_parent_and_parent_cycles() {
        let t1 = make_ticket("tkt_1", 1, None, "source", TicketActor::Boss);
        let t2 = make_ticket(
            "tkt_2",
            2,
            Some("tkt_1"),
            "source/combat",
            TicketActor::Boss,
        );
        let mut t3 = make_ticket("tkt_3", 3, None, "docs", TicketActor::Boss);
        t3.status = TicketStatus::Cancelled;

        let all: BTreeMap<_, _> = [t1.clone(), t2.clone(), t3.clone()]
            .into_iter()
            .map(|t| (t.id.clone(), t))
            .collect();

        assert!(validate_parent_link(None, &t1, &all).is_ok());
        assert!(matches!(
            validate_parent_link(None, &t3, &all),
            Err(TicketRuleError::ParentCancelled { .. })
        ));
        assert!(matches!(
            validate_parent_link(Some(&t1.id), &t2, &all),
            Err(TicketRuleError::CircularParent { .. })
        ));
    }
}
