use mellos_core::data::node::NodeId;
use mellos_core::data::workspace::WorkspaceId;
use rusqlite::{Connection, params};

use crate::db::run_in_savepoint;
use crate::error::StoreError;

/// The place of one message in the inboxes; a later message has a higher one.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct InboxSeq(i64);

/// A message kept until the unit's agent has read it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InboxMessage {
    /// The unit that sent it; `None` for the BOSS and for Mellos.
    pub from_unit: Option<NodeId>,
    /// Whether it is kept from its reader while the emergency stop is on.
    pub waits_out_stop: bool,
    /// The text as its reader is to see it.
    pub rendered: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InboxEntry {
    pub seq: InboxSeq,
    pub message: InboxMessage,
}

#[derive(Debug)]
pub struct InboxRepository<'conn> {
    conn: &'conn Connection,
}

impl<'conn> InboxRepository<'conn> {
    #[must_use]
    pub const fn new(conn: &'conn Connection) -> Self {
        Self { conn }
    }

    pub fn add(
        &self,
        workspace_id: &WorkspaceId,
        node_id: &NodeId,
        message: &InboxMessage,
    ) -> Result<InboxSeq, StoreError> {
        self.conn.execute(
            "INSERT INTO inbox (workspace_id, node_id, from_unit, waits_out_stop, rendered)
             VALUES (?1, ?2, ?3, ?4, ?5)",
            params![
                workspace_id.as_str(),
                node_id.as_str(),
                message.from_unit.as_ref().map(NodeId::as_str),
                message.waits_out_stop,
                message.rendered
            ],
        )?;
        Ok(InboxSeq(self.conn.last_insert_rowid()))
    }

    /// What waits for the unit, oldest first.
    pub fn list(
        &self,
        workspace_id: &WorkspaceId,
        node_id: &NodeId,
    ) -> Result<Vec<InboxEntry>, StoreError> {
        let mut stmt = self.conn.prepare(
            "SELECT seq, from_unit, waits_out_stop, rendered FROM inbox
             WHERE workspace_id = ?1 AND node_id = ?2
             ORDER BY seq",
        )?;
        let rows = stmt.query_map(params![workspace_id.as_str(), node_id.as_str()], |row| {
            Ok((
                InboxSeq(row.get(0)?),
                row.get::<_, Option<String>>(1)?,
                row.get(2)?,
                row.get(3)?,
            ))
        })?;
        let mut entries = Vec::new();
        for row in rows {
            let (seq, from_unit, waits_out_stop, rendered) = row?;
            entries.push(InboxEntry {
                seq,
                message: InboxMessage {
                    from_unit: from_unit
                        .map(|raw| parse_unit(&raw, "from_unit"))
                        .transpose()?,
                    waits_out_stop,
                    rendered,
                },
            });
        }
        Ok(entries)
    }

    /// The units something waits for.
    pub fn recipients(&self, workspace_id: &WorkspaceId) -> Result<Vec<NodeId>, StoreError> {
        let mut stmt = self
            .conn
            .prepare("SELECT DISTINCT node_id FROM inbox WHERE workspace_id = ?1")?;
        let rows = stmt.query_map([workspace_id.as_str()], |row| row.get::<_, String>(0))?;
        let mut units = Vec::new();
        for row in rows {
            units.push(parse_unit(&row?, "node_id")?);
        }
        Ok(units)
    }

    /// Takes out messages their reader now has.
    pub fn remove(&self, read: &[InboxSeq]) -> Result<(), StoreError> {
        if read.is_empty() {
            return Ok(());
        }
        run_in_savepoint(self.conn, || {
            let mut stmt = self.conn.prepare("DELETE FROM inbox WHERE seq = ?1")?;
            for seq in read {
                stmt.execute([seq.0])?;
            }
            Ok(())
        })
    }
}

fn parse_unit(raw: &str, column: &'static str) -> Result<NodeId, StoreError> {
    NodeId::parse(raw).map_err(|err| StoreError::CorruptRecord {
        table: "inbox",
        column,
        detail: err.to_string(),
    })
}
