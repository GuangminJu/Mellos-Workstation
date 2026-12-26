use std::collections::BTreeMap;

use mellos_core::data::node::NodeId;
use mellos_core::data::text::NonEmptyText;
use mellos_core::data::ticket::{
    Ticket, TicketActor, TicketComment, TicketCommentId, TicketId, TicketPriority, TicketStatus,
};
use mellos_core::data::workspace::WorkspaceId;
use rusqlite::{Connection, OptionalExtension, Row, params};

use crate::error::StoreError;

#[derive(Debug, Clone, Default)]
pub struct TicketFilter<'a> {
    pub assignee: Option<&'a NodeId>,
    pub status: Option<TicketStatus>,
    pub parent_id: Option<&'a TicketId>,
}

const TICKET_COLUMNS: &str = "id, workspace_id, number, parent_id, title, description, status, \
    priority, assignee, created_by, created_at_ms, updated_at_ms, closed_at_ms";

const COMMENT_COLUMNS: &str = "id, ticket_id, author, body, created_at_ms";

#[derive(Debug)]
pub struct TicketRepository<'conn> {
    conn: &'conn Connection,
}

impl<'conn> TicketRepository<'conn> {
    #[must_use]
    pub const fn new(conn: &'conn Connection) -> Self {
        Self { conn }
    }

    pub fn next_number(&self, workspace_id: &WorkspaceId) -> Result<u64, StoreError> {
        let next: i64 = self.conn.query_row(
            "SELECT COALESCE(MAX(number), 0) + 1 FROM tickets WHERE workspace_id = ?1",
            [workspace_id.as_str()],
            |row| row.get(0),
        )?;
        u64::try_from(next).map_err(|_| StoreError::CorruptRecord {
            table: "tickets",
            column: "number",
            detail: format!("negative ticket number {next}"),
        })
    }

    pub fn insert(&self, ticket: &Ticket) -> Result<(), StoreError> {
        let number = i64::try_from(ticket.number).map_err(|_| StoreError::CorruptRecord {
            table: "tickets",
            column: "number",
            detail: format!("ticket number overflow {}", ticket.number),
        })?;
        self.conn.execute(
            "INSERT INTO tickets (
                id, workspace_id, number, parent_id, title, description, status,
                priority, assignee, created_by, created_at_ms, updated_at_ms, closed_at_ms
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)",
            params![
                ticket.id.as_str(),
                ticket.workspace_id.as_str(),
                number,
                ticket.parent_id.as_ref().map(TicketId::as_str),
                ticket.title.as_str(),
                ticket.description.as_str(),
                ticket.status.as_str(),
                ticket.priority.as_str(),
                ticket.assignee.as_str(),
                ticket.created_by.to_storage(),
                StoreError::encode_timestamp(ticket.created_at, "tickets", "created_at_ms")?,
                StoreError::encode_timestamp(ticket.updated_at, "tickets", "updated_at_ms")?,
                ticket
                    .closed_at
                    .map(|ts| StoreError::encode_timestamp(ts, "tickets", "closed_at_ms"))
                    .transpose()?,
            ],
        )?;
        Ok(())
    }

    pub fn update(&self, ticket: &Ticket) -> Result<(), StoreError> {
        let affected = self.conn.execute(
            "UPDATE tickets
             SET parent_id = ?1,
                 title = ?2,
                 description = ?3,
                 status = ?4,
                 priority = ?5,
                 assignee = ?6,
                 updated_at_ms = ?7,
                 closed_at_ms = ?8
             WHERE workspace_id = ?9 AND id = ?10",
            params![
                ticket.parent_id.as_ref().map(TicketId::as_str),
                ticket.title.as_str(),
                ticket.description.as_str(),
                ticket.status.as_str(),
                ticket.priority.as_str(),
                ticket.assignee.as_str(),
                StoreError::encode_timestamp(ticket.updated_at, "tickets", "updated_at_ms")?,
                ticket
                    .closed_at
                    .map(|ts| StoreError::encode_timestamp(ts, "tickets", "closed_at_ms"))
                    .transpose()?,
                ticket.workspace_id.as_str(),
                ticket.id.as_str(),
            ],
        )?;
        if affected == 0 {
            return Err(StoreError::NotFound { table: "tickets" });
        }
        Ok(())
    }

    pub fn get(
        &self,
        workspace_id: &WorkspaceId,
        id: &TicketId,
    ) -> Result<Option<Ticket>, StoreError> {
        let mut stmt = self.conn.prepare(&format!(
            "SELECT {TICKET_COLUMNS} FROM tickets WHERE workspace_id = ?1 AND id = ?2"
        ))?;
        let raw = stmt
            .query_row(
                params![workspace_id.as_str(), id.as_str()],
                parse_ticket_row,
            )
            .optional()?;
        raw.transpose()
    }

    pub fn get_by_number(
        &self,
        workspace_id: &WorkspaceId,
        number: u64,
    ) -> Result<Option<Ticket>, StoreError> {
        let Ok(number_i64) = i64::try_from(number) else {
            return Ok(None);
        };
        let mut stmt = self.conn.prepare(&format!(
            "SELECT {TICKET_COLUMNS} FROM tickets WHERE workspace_id = ?1 AND number = ?2"
        ))?;
        let raw = stmt
            .query_row(params![workspace_id.as_str(), number_i64], parse_ticket_row)
            .optional()?;
        raw.transpose()
    }

    /// Resolves either a numeric reference (`12`, `#12`) or a canonical `TicketId` (`tkt_...`).
    pub fn resolve(
        &self,
        workspace_id: &WorkspaceId,
        raw: &str,
    ) -> Result<Option<Ticket>, StoreError> {
        let trimmed = raw.trim();
        if let Some(num) = trimmed
            .strip_prefix('#')
            .unwrap_or(trimmed)
            .parse::<u64>()
            .ok()
            .filter(|n| *n > 0)
            && let Some(found) = self.get_by_number(workspace_id, num)?
        {
            return Ok(Some(found));
        }
        let Ok(id) = TicketId::parse(trimmed) else {
            return Ok(None);
        };
        self.get(workspace_id, &id)
    }

    pub fn list_all(&self, workspace_id: &WorkspaceId) -> Result<Vec<Ticket>, StoreError> {
        self.list(workspace_id, &TicketFilter::default())
    }

    pub fn list(
        &self,
        workspace_id: &WorkspaceId,
        filter: &TicketFilter<'_>,
    ) -> Result<Vec<Ticket>, StoreError> {
        let mut stmt = self.conn.prepare(&format!(
            "SELECT {TICKET_COLUMNS} FROM tickets
             WHERE workspace_id = ?1
               AND (?2 IS NULL OR assignee = ?2)
               AND (?3 IS NULL OR status = ?3)
               AND (?4 IS NULL OR parent_id = ?4)
             ORDER BY updated_at_ms DESC, number DESC"
        ))?;
        let rows = stmt.query_map(
            params![
                workspace_id.as_str(),
                filter.assignee.map(NodeId::as_str),
                filter.status.map(TicketStatus::as_str),
                filter.parent_id.map(TicketId::as_str),
            ],
            parse_ticket_row,
        )?;
        collect(rows)
    }

    pub fn insert_comment(
        &self,
        workspace_id: &WorkspaceId,
        comment: &TicketComment,
    ) -> Result<(), StoreError> {
        self.conn.execute(
            "INSERT INTO ticket_comments (
                id, workspace_id, ticket_id, author, body, created_at_ms
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![
                comment.id.as_str(),
                workspace_id.as_str(),
                comment.ticket_id.as_str(),
                comment.author.to_storage(),
                comment.body.as_str(),
                StoreError::encode_timestamp(
                    comment.created_at,
                    "ticket_comments",
                    "created_at_ms",
                )?,
            ],
        )?;
        Ok(())
    }

    pub fn list_comments(
        &self,
        workspace_id: &WorkspaceId,
        ticket_id: &TicketId,
    ) -> Result<Vec<TicketComment>, StoreError> {
        let mut stmt = self.conn.prepare(&format!(
            "SELECT {COMMENT_COLUMNS} FROM ticket_comments
             WHERE workspace_id = ?1 AND ticket_id = ?2
             ORDER BY seq ASC"
        ))?;
        let rows = stmt.query_map(
            params![workspace_id.as_str(), ticket_id.as_str()],
            parse_comment_row,
        )?;
        collect(rows)
    }

    pub fn comment_counts(
        &self,
        workspace_id: &WorkspaceId,
    ) -> Result<BTreeMap<TicketId, usize>, StoreError> {
        let mut stmt = self.conn.prepare(
            "SELECT ticket_id, COUNT(*) FROM ticket_comments
             WHERE workspace_id = ?1
             GROUP BY ticket_id",
        )?;
        let rows = stmt.query_map([workspace_id.as_str()], |row| {
            let raw_id: String = row.get(0)?;
            let count: i64 = row.get(1)?;
            Ok((raw_id, count))
        })?;
        let mut out = BTreeMap::new();
        for row in rows {
            let (raw_id, count) = row?;
            let id = TicketId::parse(&raw_id)
                .map_err(|e| corrupt("ticket_comments", "ticket_id", &e))?;
            let count_usize = usize::try_from(count).unwrap_or(0);
            out.insert(id, count_usize);
        }
        Ok(out)
    }
}

fn collect<T>(
    rows: impl Iterator<Item = rusqlite::Result<Result<T, StoreError>>>,
) -> Result<Vec<T>, StoreError> {
    let mut out = Vec::new();
    for row in rows {
        out.push(row??);
    }
    Ok(out)
}

fn corrupt(
    table: &'static str,
    column: &'static str,
    detail: &dyn std::fmt::Display,
) -> StoreError {
    StoreError::CorruptRecord {
        table,
        column,
        detail: detail.to_string(),
    }
}

fn parse_ticket_row(row: &Row<'_>) -> rusqlite::Result<Result<Ticket, StoreError>> {
    let raw_id: String = row.get(0)?;
    let raw_ws: String = row.get(1)?;
    let raw_number: i64 = row.get(2)?;
    let raw_parent: Option<String> = row.get(3)?;
    let raw_title: String = row.get(4)?;
    let description: String = row.get(5)?;
    let raw_status: String = row.get(6)?;
    let raw_priority: String = row.get(7)?;
    let raw_assignee: String = row.get(8)?;
    let raw_created_by: String = row.get(9)?;
    let created_ms: i64 = row.get(10)?;
    let updated_ms: i64 = row.get(11)?;
    let closed_ms: Option<i64> = row.get(12)?;

    let parsed = (|| -> Result<Ticket, StoreError> {
        let number = u64::try_from(raw_number).map_err(|_| {
            corrupt(
                "tickets",
                "number",
                &format_args!("invalid number {raw_number}"),
            )
        })?;
        let parent_id = raw_parent
            .as_deref()
            .map(|raw| TicketId::parse(raw).map_err(|e| corrupt("tickets", "parent_id", &e)))
            .transpose()?;
        let status = TicketStatus::parse(&raw_status).ok_or_else(|| {
            corrupt(
                "tickets",
                "status",
                &format_args!("unknown status '{raw_status}'"),
            )
        })?;
        let priority = TicketPriority::parse(&raw_priority).ok_or_else(|| {
            corrupt(
                "tickets",
                "priority",
                &format_args!("unknown priority '{raw_priority}'"),
            )
        })?;
        let created_by = TicketActor::parse_storage(&raw_created_by).ok_or_else(|| {
            corrupt(
                "tickets",
                "created_by",
                &format_args!("invalid actor '{raw_created_by}'"),
            )
        })?;
        Ok(Ticket {
            id: TicketId::parse(&raw_id).map_err(|e| corrupt("tickets", "id", &e))?,
            workspace_id: WorkspaceId::parse(&raw_ws)
                .map_err(|e| corrupt("tickets", "workspace_id", &e))?,
            number,
            parent_id,
            title: NonEmptyText::parse(&raw_title).map_err(|e| corrupt("tickets", "title", &e))?,
            description,
            status,
            priority,
            assignee: NodeId::parse(&raw_assignee)
                .map_err(|e| corrupt("tickets", "assignee", &e))?,
            created_by,
            created_at: StoreError::decode_timestamp(created_ms, "tickets", "created_at_ms")?,
            updated_at: StoreError::decode_timestamp(updated_ms, "tickets", "updated_at_ms")?,
            closed_at: closed_ms
                .map(|ms| StoreError::decode_timestamp(ms, "tickets", "closed_at_ms"))
                .transpose()?,
        })
    })();
    Ok(parsed)
}

fn parse_comment_row(row: &Row<'_>) -> rusqlite::Result<Result<TicketComment, StoreError>> {
    let raw_id: String = row.get(0)?;
    let raw_ticket: String = row.get(1)?;
    let raw_author: String = row.get(2)?;
    let raw_body: String = row.get(3)?;
    let created_ms: i64 = row.get(4)?;

    let parsed = (|| -> Result<TicketComment, StoreError> {
        let author = TicketActor::parse_storage(&raw_author).ok_or_else(|| {
            corrupt(
                "ticket_comments",
                "author",
                &format_args!("invalid actor '{raw_author}'"),
            )
        })?;
        Ok(TicketComment {
            id: TicketCommentId::parse(&raw_id)
                .map_err(|e| corrupt("ticket_comments", "id", &e))?,
            ticket_id: TicketId::parse(&raw_ticket)
                .map_err(|e| corrupt("ticket_comments", "ticket_id", &e))?,
            author,
            body: NonEmptyText::parse(&raw_body)
                .map_err(|e| corrupt("ticket_comments", "body", &e))?,
            created_at: StoreError::decode_timestamp(
                created_ms,
                "ticket_comments",
                "created_at_ms",
            )?,
        })
    })();
    Ok(parsed)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::StoreConnection;
    use crate::workspaces::{WorkspaceRecord, WorkspaceRepository};
    use mellos_core::data::paths::RepoRoot;
    use mellos_core::data::timestamp::TimestampMs;

    fn open_with_workspace() -> (StoreConnection, WorkspaceId) {
        let store = StoreConnection::open_in_memory().unwrap();
        let ws = WorkspaceId::parse("ws_tickets").unwrap();
        WorkspaceRepository::new(store.conn())
            .upsert(&WorkspaceRecord {
                id: ws.clone(),
                name: NonEmptyText::parse("Test").unwrap(),
                repo_root: RepoRoot::parse("C:/Projects/Test").unwrap(),
                emergency_brake_active: false,
                emergency_brake_reason: None,
                created_at: TimestampMs::from_epoch_ms(1_700_000_000_000),
                updated_at: TimestampMs::from_epoch_ms(1_700_000_000_000),
            })
            .unwrap();
        (store, ws)
    }

    #[test]
    fn crud_resolution_filters_and_comments_round_trip() {
        let (store, ws) = open_with_workspace();
        let repo = TicketRepository::new(store.conn());
        let t0 = TimestampMs::from_epoch_ms(1_700_000_000_000);

        assert_eq!(repo.next_number(&ws).unwrap(), 1);
        let parent = Ticket {
            id: TicketId::parse("tkt_parent").unwrap(),
            workspace_id: ws.clone(),
            number: 1,
            parent_id: None,
            title: NonEmptyText::parse("Build ticket system").unwrap(),
            description: "End-to-end work orders".to_owned(),
            status: TicketStatus::InProgress,
            priority: TicketPriority::High,
            assignee: NodeId::parse("root").unwrap(),
            created_by: TicketActor::Boss,
            created_at: t0,
            updated_at: t0,
            closed_at: None,
        };
        repo.insert(&parent).unwrap();

        assert_eq!(repo.next_number(&ws).unwrap(), 2);
        let child = Ticket {
            id: TicketId::parse("tkt_child").unwrap(),
            workspace_id: ws.clone(),
            number: 2,
            parent_id: Some(parent.id.clone()),
            title: NonEmptyText::parse("Add SQLite tables").unwrap(),
            description: String::new(),
            status: TicketStatus::Open,
            priority: TicketPriority::Normal,
            assignee: NodeId::parse("crates/mellos-store").unwrap(),
            created_by: TicketActor::Unit {
                node_id: NodeId::parse("root").unwrap(),
            },
            created_at: t0,
            updated_at: TimestampMs::from_epoch_ms(1_700_000_001_000),
            closed_at: None,
        };
        repo.insert(&child).unwrap();

        assert_eq!(repo.resolve(&ws, "1").unwrap().as_ref(), Some(&parent));
        assert_eq!(repo.resolve(&ws, "#2").unwrap().as_ref(), Some(&child));
        assert_eq!(
            repo.resolve(&ws, "tkt_child").unwrap().as_ref(),
            Some(&child)
        );

        let children = repo
            .list(
                &ws,
                &TicketFilter {
                    parent_id: Some(&parent.id),
                    ..TicketFilter::default()
                },
            )
            .unwrap();
        assert_eq!(children, vec![child.clone()]);

        let comment = TicketComment {
            id: TicketCommentId::parse("tcmt_1").unwrap(),
            ticket_id: child.id.clone(),
            author: TicketActor::Unit {
                node_id: NodeId::parse("crates/mellos-store").unwrap(),
            },
            body: NonEmptyText::parse("Schema v8 migration ready").unwrap(),
            created_at: TimestampMs::from_epoch_ms(1_700_000_002_000),
        };
        repo.insert_comment(&ws, &comment).unwrap();
        assert_eq!(repo.list_comments(&ws, &child.id).unwrap(), vec![comment]);
        assert_eq!(repo.comment_counts(&ws).unwrap().get(&child.id), Some(&1));

        let mut done_child = child;
        done_child.status = TicketStatus::Done;
        done_child.closed_at = Some(TimestampMs::from_epoch_ms(1_700_000_003_000));
        repo.update(&done_child).unwrap();
        assert_eq!(repo.get(&ws, &done_child.id).unwrap(), Some(done_child));
    }
}
