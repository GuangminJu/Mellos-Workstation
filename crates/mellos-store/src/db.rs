use std::path::Path;

use rusqlite::Connection;

use crate::error::StoreError;
use crate::migrations::apply_migrations;

/// Configured SQLite WAL connection handle passed by borrow to single-purpose repositories.
#[derive(Debug)]
pub struct StoreConnection {
    conn: Connection,
}

impl StoreConnection {
    /// Opens or creates a file-backed SQLite database in WAL mode and runs versioned migrations.
    pub fn open(path: &Path) -> Result<Self, StoreError> {
        let mut conn = Connection::open(path)?;
        conn.execute_batch(
            "PRAGMA journal_mode = WAL;
             PRAGMA synchronous = NORMAL;
             PRAGMA foreign_keys = ON;
             PRAGMA busy_timeout = 5000;",
        )?;
        apply_migrations(&mut conn)?;
        Ok(Self { conn })
    }

    /// Opens an in-memory SQLite database with foreign keys enabled and all migrations applied.
    pub fn open_in_memory() -> Result<Self, StoreError> {
        let mut conn = Connection::open_in_memory()?;
        conn.execute_batch(
            "PRAGMA foreign_keys = ON;
             PRAGMA busy_timeout = 5000;",
        )?;
        apply_migrations(&mut conn)?;
        Ok(Self { conn })
    }

    #[must_use]
    pub fn conn(&self) -> &Connection {
        &self.conn
    }

    /// Makes what `change` writes appear whole or not at all.
    pub fn atomically<T>(
        &self,
        change: impl FnOnce(&Self) -> Result<T, StoreError>,
    ) -> Result<T, StoreError> {
        let tx = self.conn.unchecked_transaction()?;
        let changed = change(self)?;
        tx.commit()?;
        Ok(changed)
    }

    #[must_use]
    pub fn conn_mut(&mut self) -> &mut Connection {
        &mut self.conn
    }

    pub fn journal_mode(&self) -> Result<String, StoreError> {
        let mode: String = self
            .conn
            .query_row("PRAGMA journal_mode", [], |row| row.get(0))?;
        Ok(mode)
    }

    pub fn schema_version(&self) -> Result<u32, StoreError> {
        let version: u32 = self.conn.query_row(
            "SELECT COALESCE(MAX(version), 0) FROM schema_migrations",
            [],
            |row| row.get(0),
        )?;
        Ok(version)
    }
}
