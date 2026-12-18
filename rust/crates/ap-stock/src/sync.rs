//! The small synchronisation pieces the library shares: poison-tolerant locking, a latch that opens once, and the
//! cancel token every blocking call takes (the stand-in for C#'s `CancellationToken`, which the callers' UI threads
//! trigger from another thread).

use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

/// Locks `mutex`, treating a poisoned lock as held: a panic on another thread must not take the library with it.
pub(crate) fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// A flag that goes from closed to open once and can be waited on with a time limit (a process that exited, a pipe that
/// reached its end).
#[derive(Debug, Default)]
pub(crate) struct Latch {
    open: Mutex<bool>,
    changed: Condvar,
}

impl Latch {
    pub(crate) fn open(&self) {
        *lock(&self.open) = true;
        self.changed.notify_all();
    }

    pub(crate) fn is_open(&self) -> bool {
        *lock(&self.open)
    }

    /// Waits until the latch opens or `limit` passes; true when it is open.
    pub(crate) fn wait(&self, limit: Duration) -> bool {
        let deadline = Instant::now() + limit;
        let mut open = lock(&self.open);
        while !*open {
            let now = Instant::now();
            if now >= deadline {
                return false;
            }
            open = self.changed.wait_timeout(open, deadline - now).unwrap_or_else(PoisonError::into_inner).0;
        }
        true
    }
}

type Hook = Box<dyn FnOnce() + Send>;

#[derive(Default)]
struct TokenState {
    cancelled: bool,
    next: u64,
    hooks: Vec<(u64, Hook)>,
}

/// Cancels the calls it is passed to. Cheap to clone; every clone is the same token. Cancelling stops the *wait* of a
/// call (and tells the helper to drop the request where the protocol allows it); it never undoes work the helper
/// already did.
#[derive(Clone, Default)]
pub struct CancelToken {
    state: Arc<Mutex<TokenState>>,
}

impl std::fmt::Debug for CancelToken {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CancelToken").field("cancelled", &self.is_cancelled()).finish()
    }
}

impl CancelToken {
    /// A token that has not been cancelled.
    pub fn new() -> Self {
        Self::default()
    }

    /// Cancels: every registered hook runs now (on this thread), and later registrations run at once.
    pub fn cancel(&self) {
        let hooks = {
            let mut state = lock(&self.state);
            state.cancelled = true;
            std::mem::take(&mut state.hooks)
        };
        for (_, hook) in hooks {
            hook();
        }
    }

    pub fn is_cancelled(&self) -> bool {
        lock(&self.state).cancelled
    }

    /// Runs `hook` when the token is cancelled (at once, if it already is). Dropping the returned registration
    /// withdraws the hook.
    pub(crate) fn on_cancel(&self, hook: impl FnOnce() + Send + 'static) -> CancelRegistration {
        {
            let mut state = lock(&self.state);
            if !state.cancelled {
                state.next += 1;
                let id = state.next;
                state.hooks.push((id, Box::new(hook)));
                return CancelRegistration { token: self.clone(), id };
            }
        }
        hook();
        CancelRegistration { token: self.clone(), id: 0 }
    }
}

/// Keeps a cancel hook registered; dropping it withdraws the hook.
pub(crate) struct CancelRegistration {
    token: CancelToken,
    id: u64,
}

impl Drop for CancelRegistration {
    fn drop(&mut self) {
        if self.id != 0 {
            lock(&self.token.state).hooks.retain(|(id, _)| *id != self.id);
        }
    }
}
