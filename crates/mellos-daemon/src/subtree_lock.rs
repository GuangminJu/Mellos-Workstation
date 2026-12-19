use std::sync::{Arc, Mutex};

use mellos_core::data::paths::RelDirPath;
use tokio::sync::Notify;

/// Non-overlapping subtree lock for `single_worktree` repositories (e.g. heavy C++ UE/CMake repos).
///
/// Concurrent sibling writes (`Source/GameCore` and `Source/Rendering`) proceed in parallel,
/// while identical or ancestor/descendant subtrees serialize cleanly.
#[derive(Debug, Default)]
pub struct SubtreeWriteLock {
    state: Arc<LockInner>,
}

#[derive(Debug, Default)]
struct LockInner {
    held: Mutex<Vec<RelDirPath>>,
    notify: Notify,
}

/// RAII guard releasing the held subtree lock on drop.
#[derive(Debug)]
pub struct SubtreeWriteGuard {
    inner: Arc<LockInner>,
    dir: RelDirPath,
}

impl Drop for SubtreeWriteGuard {
    fn drop(&mut self) {
        let mut guard = self
            .inner
            .held
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(pos) = guard.iter().position(|held| held == &self.dir) {
            guard.swap_remove(pos);
        }
        drop(guard);
        self.inner.notify.notify_waiters();
    }
}

impl SubtreeWriteLock {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Acquires an exclusive lock on `dir` once no overlapping subtree is active.
    pub async fn acquire(&self, dir: RelDirPath) -> SubtreeWriteGuard {
        loop {
            let notified = self.state.notify.notified();
            {
                let mut guard = self
                    .state
                    .held
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                if !guard.iter().any(|active| subtrees_overlap(active, &dir)) {
                    guard.push(dir.clone());
                    return SubtreeWriteGuard {
                        inner: Arc::clone(&self.state),
                        dir,
                    };
                }
            }
            notified.await;
        }
    }

    /// Non-blocking lock check used by tests and diagnostics.
    #[must_use]
    pub fn try_acquire(&self, dir: RelDirPath) -> Option<SubtreeWriteGuard> {
        let mut guard = self
            .state
            .held
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if guard.iter().any(|active| subtrees_overlap(active, &dir)) {
            return None;
        }
        guard.push(dir.clone());
        Some(SubtreeWriteGuard {
            inner: Arc::clone(&self.state),
            dir,
        })
    }
}

#[must_use]
pub fn subtrees_overlap(left: &RelDirPath, right: &RelDirPath) -> bool {
    left == right || left.is_ancestor_of(right) || right.is_ancestor_of(left)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sibling_subtrees_acquire_concurrently_while_ancestors_block() {
        let lock = SubtreeWriteLock::new();
        let game = RelDirPath::parse("Source/GameCore").expect("game");
        let render = RelDirPath::parse("Source/Rendering").expect("render");
        let source = RelDirPath::parse("Source").expect("source");
        let combat = RelDirPath::parse("Source/GameCore/Combat").expect("combat");

        let g1 = lock.try_acquire(game.clone()).expect("game lock");
        let g2 = lock
            .try_acquire(render)
            .expect("sibling rendering lock should proceed concurrently");

        assert!(lock.try_acquire(source.clone()).is_none());
        assert!(lock.try_acquire(combat).is_none());
        assert!(lock.try_acquire(game).is_none());

        drop(g1);
        drop(g2);

        let _g3 = lock
            .try_acquire(source)
            .expect("ancestor acquires after children release");
    }
}
