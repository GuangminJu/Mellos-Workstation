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

    /// Makes what `change` writes appear whole or not at all, including when nested.
    pub fn atomically<T>(
        &self,
        change: impl FnOnce(&Self) -> Result<T, StoreError>,
    ) -> Result<T, StoreError> {
        run_in_savepoint(&self.conn, || change(self))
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

pub(crate) fn run_in_savepoint<T>(
    conn: &Connection,
    change: impl FnOnce() -> Result<T, StoreError>,
) -> Result<T, StoreError> {
    let mut guard = SavepointGuard::begin(conn)?;
    let changed = change()?;
    guard.release()?;
    Ok(changed)
}

struct SavepointGuard<'conn> {
    conn: &'conn Connection,
    active: bool,
}

impl<'conn> SavepointGuard<'conn> {
    fn begin(conn: &'conn Connection) -> Result<Self, StoreError> {
        conn.execute_batch("SAVEPOINT mellos_sp;")?;
        Ok(Self { conn, active: true })
    }

    fn release(&mut self) -> Result<(), StoreError> {
        self.conn.execute_batch("RELEASE SAVEPOINT mellos_sp;")?;
        self.active = false;
        Ok(())
    }
}

impl Drop for SavepointGuard<'_> {
    fn drop(&mut self) {
        if self.active {
            let _ = self
                .conn
                .execute_batch("ROLLBACK TO SAVEPOINT mellos_sp; RELEASE SAVEPOINT mellos_sp;");
        }
    }
}
