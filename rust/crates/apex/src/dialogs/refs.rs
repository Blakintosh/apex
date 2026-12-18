//! The reference scan (C# `ReferenceCheck`), run off the UI thread for Rename and Delete: what in the whole corpus
//! names an asset. "Checking…" is said only once the scan passes 150 ms, and a cancelled scan says nothing.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use ap_model::record::RecordId;
use ap_model::refjob::ReferenceJob;
use titanium::prelude::*;

use crate::guard::GuardedSpawn as _;

/// How long a scan is quiet before it says it is working.
const SLOW: Duration = Duration::from_millis(150);

/// A scan in flight. Dropping it stops the scan and silences it.
pub struct ReferenceCheck {
    cancel: Arc<AtomicBool>,
    _work: Task<()>,
    _slow: Task<()>,
}

impl ReferenceCheck {
    /// Runs `job` on a background thread. `slow` runs if it takes longer than 150 ms; `done` gets the referrers.
    pub fn start<T: 'static>(
        job: ReferenceJob,
        window: &Window,
        cx: &mut Context<T>,
        slow: impl Fn(&mut T, &mut Window, &mut Context<T>) + 'static,
        done: impl Fn(&mut T, Vec<RecordId>, &mut Window, &mut Context<T>) + 'static,
    ) -> ReferenceCheck {
        let cancel = Arc::new(AtomicBool::new(false));
        let flag = cancel.clone();
        let work = cx.guarded_spawn(move || job.run(&flag));
        let finished = Arc::new(AtomicBool::new(false));
        let seen = finished.clone();
        let task = cx.spawn_in(window, async move |this, cx| {
            let Some(Some(found)) = work.await else { return };
            seen.store(true, Ordering::Relaxed);
            this.update_in(cx, |this, window, cx| done(this, found, window, cx)).ok();
        });
        let timer = cx.spawn_in(window, async move |this, cx| {
            cx.background_executor().timer(SLOW).await;
            if !finished.load(Ordering::Relaxed) {
                this.update_in(cx, |this, window, cx| slow(this, window, cx)).ok();
            }
        });
        ReferenceCheck { cancel, _work: task, _slow: timer }
    }
}

impl Drop for ReferenceCheck {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
    }
}
