//! Background work that can't take the app down (BB-BOOT-04, as Blackbird's `guard`): a panic in plain GPUI background
//! work ends the process, so the app's background work runs through [`GuardedSpawn::guarded_spawn`], which catches
//! it. The work stops and answers `None`; the panic hook has already logged it as an unobserved task (AP-BOOT-11) and nothing
//! is shown.

use std::panic::{AssertUnwindSafe, catch_unwind};

use titanium::prelude::*;

pub trait GuardedSpawn {
    /// Runs `work` on a background thread; `None` when it panicked.
    fn guarded_spawn<R: Send + 'static>(&self, work: impl FnOnce() -> R + Send + 'static) -> Task<Option<R>>;
}

impl GuardedSpawn for App {
    #[allow(clippy::disallowed_methods, reason = "the one place plain background spawning is wrapped")]
    fn guarded_spawn<R: Send + 'static>(&self, work: impl FnOnce() -> R + Send + 'static) -> Task<Option<R>> {
        self.background_spawn(async move { catch_unwind(AssertUnwindSafe(|| crate::chrome::crash::background(work))).ok() })
    }
}
