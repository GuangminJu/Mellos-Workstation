use mellos_core::data::message::{Message, MessageContent, MessageDirection, MessageId};
use mellos_core::data::node::NodeId;
use mellos_core::data::text::NonEmptyText;
use rusqlite::{Connection, Row, params};

use crate::error::StoreError;
use crate::workspaces::WorkspaceId;

/// Whether a stored message has reached its recipient's terminal queue, or waits for the
/// emergency stop to be released.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MessageDelivery {
    Delivered,
    Held,
}

#[derive(Debug)]
pub struct MessageRepository<'conn> {
    conn: &'conn Connection,
}

const MESSAGE_COLUMNS: &str = "id, from_node, to_node, direction, body, created_at_ms";

impl<'conn> MessageRepository<'conn> {
    #[must_use]
    pub const fn new(conn: &'conn Connection) -> Self {
        Self { conn }
    }

    pub fn insert(
        &self,
        workspace_id: &WorkspaceId,
        message: &Message,
        delivery: MessageDelivery,
    ) -> Result<(), StoreError> {
        self.conn.execute(
            "INSERT INTO messages (
                id, workspace_id, from_node, to_node, direction, body, created_at_ms, held
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            params![
                message.id().as_str(),
                workspace_id.as_str(),
                message.from_node().as_str(),
                message.to_node().as_str(),
                message.direction().as_str(),
                message.body().as_str(),
                StoreError::encode_timestamp(message.created_at(), "messages", "created_at_ms")?,
                i64::from(delivery == MessageDelivery::Held),
            ],
        )?;
        Ok(())
    }

    /// Newest first. `node` limits the list to messages from or to that unit.
    pub fn list_recent(
        &self,
        workspace_id: &WorkspaceId,
        node: Option<&NodeId>,
        limit: u32,
    ) -> Result<Vec<Message>, StoreError> {
        let mut stmt = self.conn.prepare(&format!(
            "SELECT {MESSAGE_COLUMNS} FROM messages
             WHERE workspace_id = ?1 AND (?2 IS NULL OR from_node = ?2 OR to_node = ?2)
             ORDER BY seq DESC
             LIMIT ?3"
        ))?;
        let rows = stmt.query_map(
            params![workspace_id.as_str(), node.map(NodeId::as_str), limit],
            parse_message_row,
        )?;
        collect(rows)
    }

    /// Returns the held messages oldest first and marks them delivered.
    pub fn release_held(&self, workspace_id: &WorkspaceId) -> Result<Vec<Message>, StoreError> {
        let mut stmt = self.conn.prepare(&format!(
            "UPDATE messages SET held = 0
             WHERE workspace_id = ?1 AND held = 1
             RETURNING seq, {MESSAGE_COLUMNS}"
        ))?;
        let rows = stmt.query_map([workspace_id.as_str()], |row| {
            let seq: i64 = row.get(0)?;
            let message = parse_message_columns(row, 1)?;
            Ok(message.map(|message| (seq, message)))
        })?;
        let mut released = collect(rows)?;
        released.sort_by_key(|(seq, _)| *seq);
        Ok(released.into_iter().map(|(_, message)| message).collect())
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

fn corrupt(column: &'static str, detail: &dyn std::fmt::Display) -> StoreError {
    StoreError::CorruptRecord {
        table: "messages",
        column,
        detail: detail.to_string(),
    }
}

fn parse_message_row(row: &Row<'_>) -> rusqlite::Result<Result<Message, StoreError>> {
    parse_message_columns(row, 0)
}

fn parse_message_columns(
    row: &Row<'_>,
    first: usize,
) -> rusqlite::Result<Result<Message, StoreError>> {
    let raw_id: String = row.get(first)?;
    let raw_from: String = row.get(first + 1)?;
    let raw_to: String = row.get(first + 2)?;
    let raw_direction: String = row.get(first + 3)?;
    let raw_body: String = row.get(first + 4)?;
    let created_ms: i64 = row.get(first + 5)?;

    let parsed = (|| -> Result<Message, StoreError> {
        let content = MessageContent {
            id: MessageId::parse(&raw_id).map_err(|e| corrupt("id", &e))?,
            body: NonEmptyText::parse(&raw_body).map_err(|e| corrupt("body", &e))?,
            created_at: StoreError::decode_timestamp(created_ms, "messages", "created_at_ms")?,
        };
        Ok(Message::from_stored(
            NodeId::parse(&raw_from).map_err(|e| corrupt("from_node", &e))?,
            NodeId::parse(&raw_to).map_err(|e| corrupt("to_node", &e))?,
            MessageDirection::parse(&raw_direction).ok_or_else(|| {
                corrupt(
                    "direction",
                    &format_args!("unknown direction '{raw_direction}'"),
                )
            })?,
            content,
        ))
    })();
    Ok(parsed)
}
