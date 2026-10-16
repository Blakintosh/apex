//! Preview caches (AP-LIB-12): the helper writes them into the `toolsgfx` folder beside `stock.db` on the first view of
//! an asset, and everything after reads them from there. Asking again while a request runs waits for that one.

use std::path::PathBuf;
use std::sync::{Arc, Condvar, Mutex, PoisonError};

use serde_json::{Map, Value};

use crate::error::StockError;
use crate::library::{StockEvent, StockLibrary};
use crate::models::StockCacheResult;
use crate::sync::{CancelToken, lock};
use crate::types;

type Outcome = Result<StockCacheResult, StockError>;

/// One `cache` request shared by every preview of the asset; cancelled when none waits any more.
pub(crate) struct CacheRun {
    done: Mutex<Option<Outcome>>,
    changed: Condvar,
    cancel: CancelToken,
    waiters: Mutex<usize>,
}

impl CacheRun {
    fn finish(&self, outcome: Outcome) {
        *lock(&self.done) = Some(outcome);
        self.changed.notify_all();
    }

    fn is_complete(&self) -> bool {
        lock(&self.done).is_some()
    }
}

impl StockLibrary {
    /// The `toolsgfx` folder the helper writes preview caches into (next to `stock.db`; the layout is the helper's
    /// `docs/cache-contract.md`). Previews read it as the last layer, behind everything the install and the GDTs have.
    pub fn cache_root(&self) -> Option<PathBuf> {
        self.db_path().map(|db| db.parent().map(PathBuf::from).unwrap_or_default().join("toolsgfx"))
    }

    /// The kinds that have a preview cache.
    pub fn has_preview_cache(kind: &str) -> bool {
        matches!(kind, "xmodel" | "material" | "image")
    }

    /// The manifest of an asset's cache (it exists once the asset and everything its preview needs is cached).
    pub fn manifest_path(&self, engine_type: &str, name: &str) -> Option<PathBuf> {
        let root = self.cache_root()?;
        let file = format!("{}.json", types::manifest_file_name(types::bare_name(engine_type, name)));
        Some(root.join("manifest").join(types::kind_of_engine(engine_type)).join(file))
    }

    /// True when the asset's preview caches are there: no helper is needed to show it.
    pub fn is_cached(&self, engine_type: &str, name: &str) -> bool {
        self.manifest_path(engine_type, name).is_some_and(|p| p.is_file())
    }

    /// Makes sure the asset's preview caches exist: nothing to do when its manifest is there, else one `cache`
    /// request to the helper (the first view of an asset reads the game's files; later ones, in any session, read the
    /// caches). Asking again while a request runs waits for that one. Cancelling stops the wait; when no preview waits
    /// any more, the helper is told to drop the request.
    pub fn cache(&self, engine_type: &str, name: &str, cancel: &CancelToken) -> Outcome {
        let kind = types::kind_of_engine(engine_type);
        if !Self::has_preview_cache(&kind) {
            return Err(StockError::helper(format!("There is no preview for {} assets.", types::noun(&kind))));
        }
        if self.is_cached(engine_type, name) {
            return Ok(StockCacheResult::already_there());
        }
        if self.backend().is_some() {
            return Err(StockError::helper("The check backend writes no preview caches."));
        }
        let key = format!("{kind}\0{}", name.to_lowercase());
        let run = {
            let mut runs = lock(&self.inner.cache_runs);
            let run = match runs.get(&key).filter(|r| !r.is_complete()) {
                Some(existing) => Arc::clone(existing),
                None => {
                    let run = Arc::new(CacheRun {
                        done: Mutex::new(None),
                        changed: Condvar::new(),
                        cancel: CancelToken::new(),
                        waiters: Mutex::new(0),
                    });
                    runs.insert(key.clone(), Arc::clone(&run));
                    self.start_cache_run(&run, &kind, name);
                    run
                }
            };
            *lock(&run.waiters) += 1;
            run
        };
        let outcome = wait_for(&run, cancel);
        let mut runs = lock(&self.inner.cache_runs);
        let remaining = {
            let mut waiters = lock(&run.waiters);
            *waiters -= 1;
            *waiters
        };
        // the last preview waiting for it went away: the helper drops the request (protocol "cancel")
        if remaining == 0 && !run.is_complete() {
            run.cancel.cancel();
        }
        if (run.is_complete() || remaining == 0) && runs.get(&key).is_some_and(|current| Arc::ptr_eq(current, &run)) {
            runs.remove(&key);
        }
        outcome
    }

    fn start_cache_run(&self, run: &Arc<CacheRun>, kind: &str, name: &str) {
        let me = self.clone();
        let run = Arc::clone(run);
        let (kind, name) = (kind.to_owned(), name.to_owned());
        let spawned = std::thread::Builder::new().name("stock cache".to_owned()).spawn({
            let run = Arc::clone(&run);
            move || {
                let mut args = Map::new();
                args.insert("type".to_owned(), Value::String(kind));
                args.insert("name".to_owned(), Value::String(name));
                let outcome = me
                    .call("cache", Some(args), None, &run.cancel)
                    .and_then(|answer| StockCacheResult::parse(&answer));
                // Images written since a by-name index of them was built are not in it.
                me.notify(StockEvent::CachesChanged);
                run.finish(outcome);
            }
        });
        if let Err(error) = spawned {
            run.finish(Err(StockError::helper(error.to_string())));
        }
    }
}

fn wait_for(run: &Arc<CacheRun>, cancel: &CancelToken) -> Outcome {
    let shared = Arc::clone(run);
    let _registration = cancel.on_cancel(move || {
        let _held = lock(&shared.done);
        shared.changed.notify_all();
    });
    let mut done = lock(&run.done);
    loop {
        if let Some(outcome) = done.clone() {
            return outcome;
        }
        if cancel.is_cancelled() {
            return Err(StockError::Cancelled);
        }
        done = run.changed.wait(done).unwrap_or_else(PoisonError::into_inner);
    }
}
