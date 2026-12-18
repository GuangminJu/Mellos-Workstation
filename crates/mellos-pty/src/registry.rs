use std::collections::BTreeMap;
use std::sync::{Arc, RwLock};

use thiserror::Error;

use crate::protocol::PtyId;
use crate::session::{PtySession, PtySessionError};
use crate::shutdown::ShutdownClaim;
use crate::spawn::SpawnSpec;

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum PtyRegistryError {
    #[error("PTY session '{id}' already exists in registry")]
    DuplicateId { id: PtyId },
    #[error("PTY session '{id}' not found")]
    NotFound { id: PtyId },
}

/// Thread-safe registry of live ConPTY sessions shared across Studio, `--popup`, and `mellos attach`.
#[derive(Debug, Default)]
pub struct PtyRegistry {
    sessions: RwLock<BTreeMap<PtyId, Arc<PtySession>>>,
}

impl PtyRegistry {
    pub const fn new() -> Self {
        Self {
            sessions: RwLock::new(BTreeMap::new()),
        }
    }

    /// Spawns and registers a new PTY session under an auto-generated unique `PtyId`.
    pub fn spawn_session(&self, spec: &SpawnSpec) -> Result<Arc<PtySession>, PtySessionError> {
        let id = PtyId::next_generated();
        let session = PtySession::spawn(id.clone(), spec)?;
        let mut map = self
            .sessions
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        map.insert(id, Arc::clone(&session));
        Ok(session)
    }

    /// Inserts a pre-spawned `PtySession`, rejecting duplicate IDs.
    pub fn insert(&self, session: Arc<PtySession>) -> Result<(), PtyRegistryError> {
        let mut map = self
            .sessions
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let id = session.id().clone();
        if map.contains_key(&id) {
            return Err(PtyRegistryError::DuplicateId { id });
        }
        map.insert(id, session);
        Ok(())
    }

    pub fn get(&self, id: &PtyId) -> Option<Arc<PtySession>> {
        let map = self
            .sessions
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        map.get(id).cloned()
    }

    pub fn list_ids(&self) -> Vec<PtyId> {
        let map = self
            .sessions
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        map.keys().cloned().collect()
    }

    pub fn len(&self) -> usize {
        let map = self
            .sessions
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        map.len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Removes and returns a session without shutting it down.
    pub fn remove(&self, id: &PtyId) -> Option<Arc<PtySession>> {
        let mut map = self
            .sessions
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        map.remove(id)
    }

    /// Removes a session and idempotently shuts down its ConPTY + Job Object outside the map lock.
    pub fn shutdown_session(&self, id: &PtyId) -> Result<ShutdownClaim, PtyRegistryError> {
        let session = self
            .remove(id)
            .ok_or_else(|| PtyRegistryError::NotFound { id: id.clone() })?;
        Ok(session.shutdown())
    }

    /// Drains all registered sessions and shuts each down cleanly outside the registry lock.
    pub fn shutdown_all(&self) -> usize {
        let drained: Vec<Arc<PtySession>> = {
            let mut map = self
                .sessions
                .write()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let sessions = map.values().cloned().collect();
            map.clear();
            sessions
        };
        let count = drained.len();
        for session in drained {
            let _ = session.shutdown();
        }
        count
    }
}
