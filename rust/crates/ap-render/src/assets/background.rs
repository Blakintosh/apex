//! Something made on a worker thread and handed to the render thread when it is ready (AP-RND-36): a model's GPU copy.
//!
//! The device is free-threaded, so buffers, shaders and textures can be created on any thread; what isn't is the
//! immediate context and the engine's own `Rc` bookkeeping. A value made here is therefore built with state of its own
//! (see [`super::GpuModel::create_detached`]) that is gone before the value is handed over, and is only ever touched by
//! the thread that holds it.

use std::sync::{Arc, Mutex, PoisonError};

use anyhow::Result;

use crate::renderer::Waker;

/// A value made on one thread and given to another.
struct Handoff<T>(T);

// SAFETY: `T` is built by `Pending::spawn`'s closure on the worker, which must return a value that nothing else on the
// worker still references (its `Rc`s are owned by the value alone; any cache that shared them has been dropped). The
// value then sits in the mutex-guarded slot, untouched, until the taker moves it out, and from then on only the taker's
// thread uses it. The mutex orders the worker's writes before the taker's reads.
unsafe impl<T> Send for Handoff<T> {}

type Slot<T> = Arc<Mutex<Option<std::result::Result<Handoff<T>, String>>>>;

/// A value being made on a worker.
pub struct Pending<T> {
    slot: Slot<T>,
}

impl<T: 'static> Pending<T> {
    /// Runs `make` on a worker thread (rayon's pool) and calls `wake` when it is done. `make` must return a value that
    /// shares no non-atomic state with anything left on the worker (see the module docs).
    pub fn spawn(make: impl FnOnce() -> Result<T> + Send + 'static, wake: Option<Waker>) -> Pending<T> {
        let slot: Slot<T> = Arc::default();
        let put = slot.clone();
        rayon::spawn(move || {
            let result = match std::panic::catch_unwind(std::panic::AssertUnwindSafe(make)) {
                Ok(r) => r.map(Handoff).map_err(|e| format!("{e:#}")),
                Err(_) => Err("making it panicked".to_owned()),
            };
            *put.lock().unwrap_or_else(PoisonError::into_inner) = Some(result);
            if let Some(wake) = wake {
                wake();
            }
        });
        Pending { slot }
    }

    /// Whether the worker has finished (the result may still be waiting to be taken).
    pub fn is_done(&self) -> bool {
        self.slot.lock().unwrap_or_else(PoisonError::into_inner).is_some()
    }

    /// The result, once: `None` while the worker is still at it.
    pub fn take(&self) -> Option<std::result::Result<T, String>> {
        self.slot.lock().unwrap_or_else(PoisonError::into_inner).take().map(|r| r.map(|h| h.0))
    }
}

#[cfg(test)]
mod tests {
    use std::rc::Rc;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::time::{Duration, Instant};

    use super::*;

    fn wait_for_it<T: 'static>(p: &Pending<T>) -> std::result::Result<T, String> {
        let start = Instant::now();
        loop {
            if let Some(r) = p.take() {
                return r;
            }
            assert!(start.elapsed() < Duration::from_secs(20), "the worker never finished");
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    #[test]
    fn ap_rnd_36_a_value_made_on_a_worker_arrives_on_this_thread_and_wakes_it() {
        let woken = Arc::new(AtomicBool::new(false));
        let w = woken.clone();
        let here = std::thread::current().id();
        // An `Rc` value: not `Send`, as a GPU model isn't.
        let p = Pending::spawn(
            move || {
                assert_ne!(std::thread::current().id(), here, "made on a worker");
                Ok(Rc::new(7))
            },
            Some(Arc::new(move || w.store(true, Ordering::SeqCst))),
        );
        let made = wait_for_it(&p).expect("made");
        assert_eq!(*made, 7);
        assert!(woken.load(Ordering::SeqCst));
        assert!(p.take().is_none(), "taken once");
    }

    #[test]
    fn ap_rnd_36_a_failure_or_a_panic_on_the_worker_comes_back_as_text() {
        let p: Pending<u8> = Pending::spawn(|| anyhow::bail!("no shader"), None);
        assert_eq!(wait_for_it(&p).err().as_deref(), Some("no shader"));
        let p: Pending<u8> = Pending::spawn(|| panic!("boom"), None);
        assert!(wait_for_it(&p).is_err());
    }
}
