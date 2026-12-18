use std::sync::Mutex;

use thiserror::Error;

/// Strict three-phase shutdown lifecycle (`Running -> Stopping -> Stopped`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ShutdownPhase {
    Running,
    Stopping,
    Stopped,
}

/// Explicit outcome of attempting to claim shutdown ownership.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ShutdownClaim {
    /// Caller won the single transition `Running -> Stopping` and must perform cleanup.
    Acquired,
    /// Another caller is currently running cleanup.
    AlreadyStopping,
    /// Cleanup already completed; no-op.
    AlreadyStopped,
}

impl ShutdownClaim {
    pub const fn is_acquired(self) -> bool {
        matches!(self, Self::Acquired)
    }
}

/// Pure, lock-free state machine enforcing at-most-once shutdown transitions.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ShutdownState {
    phase: ShutdownPhase,
}

impl ShutdownState {
    pub const fn new() -> Self {
        Self {
            phase: ShutdownPhase::Running,
        }
    }

    pub const fn phase(self) -> ShutdownPhase {
        self.phase
    }

    pub const fn is_running(self) -> bool {
        matches!(self.phase, ShutdownPhase::Running)
    }

    pub const fn is_stopped(self) -> bool {
        matches!(self.phase, ShutdownPhase::Stopped)
    }

    pub const fn try_begin(&mut self) -> ShutdownClaim {
        match self.phase {
            ShutdownPhase::Running => {
                self.phase = ShutdownPhase::Stopping;
                ShutdownClaim::Acquired
            }
            ShutdownPhase::Stopping => ShutdownClaim::AlreadyStopping,
            ShutdownPhase::Stopped => ShutdownClaim::AlreadyStopped,
        }
    }

    /// Completes `Stopping -> Stopped`. Returns `true` only on the valid transition.
    pub const fn mark_stopped(&mut self) -> bool {
        if matches!(self.phase, ShutdownPhase::Stopping) {
            self.phase = ShutdownPhase::Stopped;
            true
        } else {
            false
        }
    }
}

impl Default for ShutdownState {
    fn default() -> Self {
        Self::new()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
pub enum ShutdownGateError {
    #[error("pty session is already stopping or stopped ({phase:?})")]
    NotRunning { phase: ShutdownPhase },
}

#[derive(Debug)]
struct GateInner<T> {
    state: ShutdownState,
    resource: Option<T>,
}

/// Synchronized idempotent shutdown gate guarding a resource (such as ConPTY + Job Object)
/// so teardown runs strictly once and never double-closes native handles.
#[derive(Debug)]
pub struct ShutdownGate<T> {
    inner: Mutex<GateInner<T>>,
}

impl<T> ShutdownGate<T> {
    pub const fn new(resource: T) -> Self {
        Self {
            inner: Mutex::new(GateInner {
                state: ShutdownState::new(),
                resource: Some(resource),
            }),
        }
    }

    pub fn phase(&self) -> ShutdownPhase {
        let guard = self
            .inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        guard.state.phase()
    }

    pub fn is_running(&self) -> bool {
        self.phase() == ShutdownPhase::Running
    }

    /// Borrows the live resource strictly while in `Running` phase.
    pub fn with_running<R>(&self, f: impl FnOnce(&T) -> R) -> Result<R, ShutdownGateError> {
        let guard = self
            .inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if !guard.state.is_running() {
            return Err(ShutdownGateError::NotRunning {
                phase: guard.state.phase(),
            });
        }
        let resource = guard
            .resource
            .as_ref()
            .expect("Running phase always holds its live resource");
        Ok(f(resource))
    }

    /// Claims shutdown ownership at most once, runs `cleanup` outside the mutex to prevent
    /// deadlocks with reader/waiter threads, then transitions `Stopping -> Stopped`.
    pub fn shutdown_with(&self, cleanup: impl FnOnce(T)) -> ShutdownClaim {
        let (claim, taken) = {
            let mut guard = self
                .inner
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let claim = guard.state.try_begin();
            let taken = if claim.is_acquired() {
                guard.resource.take()
            } else {
                None
            };
            (claim, taken)
        };

        if let Some(resource) = taken {
            struct FinishGuard<'a, U>(&'a ShutdownGate<U>);
            impl<U> Drop for FinishGuard<'_, U> {
                fn drop(&mut self) {
                    let mut guard = self
                        .0
                        .inner
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner);
                    let _ = guard.state.mark_stopped();
                }
            }

            let _finish = FinishGuard(self);
            cleanup(resource);
        }

        claim
    }
}
