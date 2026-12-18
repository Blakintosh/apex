//! The stock library of one install: finds the helper, opens `stock.db` read-only, runs `stocklib serve` for everything
//! the database cannot answer (dependencies, field reads, clones, undo) and refreshes the index in the background when
//! Apex starts. The helper's code is never loaded here; the contract is its protocol (docs/protocol.md).
//!
//! A [`StockLibrary`] is a handle: clones share one library, so a refresh thread, a preview and a view can each hold
//! one. State changes are announced to subscribers ([`StockEvent`]) on whichever thread made them.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;

use serde_json::{Map, Value};

use crate::backend::StockBackend;
use crate::cache::CacheRun;
use crate::db::StockDb;
use crate::error::StockError;
use crate::helper::{EventHandler, HelperSettings, StockHelper};
use crate::install_path::{StockEnv, canonical};
use crate::status::StockStatus;
use crate::sync::{CancelToken, lock};

/// Where the stock library stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum StockState {
    /// No install to index (mock data, or the install was not found).
    Unavailable,
    /// The helper (stocklib.exe) is not installed or not found: the library offers to install it.
    HelperMissing,
    /// The helper is there, no usable index exists, and none is being built: it starts when the user asks.
    NeedsIndex,
    /// The helper is there and the first index is being built.
    Indexing,
    /// stock.db can be searched. A refresh may still be running; the old index answers meanwhile.
    Ready,
    /// The helper could not run or the index failed (see [`StockLibrary::problem`]).
    Failed,
}

/// Something about the library changed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StockEvent {
    /// State, progress, the index or the status.
    Changed,
    /// Preview caches were written: a by-name index of them is out of date.
    CachesChanged,
}

type Listener = Arc<dyn Fn(StockEvent) + Send + Sync>;

pub(crate) struct State {
    pub(crate) exe: Option<PathBuf>,
    pub(crate) db: Option<Arc<StockDb>>,
    pub(crate) state: StockState,
    pub(crate) problem: String,
    pub(crate) progress: String,
    pub(crate) fraction: f64,
    pub(crate) status: StockStatus,
}

pub(crate) struct Inner {
    /// The install as the helper, Dragon and Blackbird resolve it ([`canonical`]).
    pub(crate) install: Option<String>,
    pub(crate) db_path: Option<PathBuf>,
    pub(crate) env: StockEnv,
    pub(crate) settings: HelperSettings,
    pub(crate) st: Mutex<State>,
    pub(crate) helper: Mutex<Option<Arc<StockHelper>>>,
    pub(crate) refreshing: Mutex<bool>,
    pub(crate) idle: Condvar,
    pub(crate) index_cancel: Mutex<Option<CancelToken>>,
    listeners: Mutex<Vec<(u64, Listener)>>,
    next_listener: AtomicU64,
    pub(crate) backend: Mutex<Option<Arc<dyn StockBackend>>>,
    pub(crate) status_gen: AtomicU64,
    pub(crate) cache_runs: Mutex<HashMap<String, Arc<CacheRun>>>,
}

/// The stock library of one install.
#[derive(Clone)]
pub struct StockLibrary {
    pub(crate) inner: Arc<Inner>,
}

impl std::fmt::Debug for StockLibrary {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("StockLibrary").field("state", &self.state()).field("install", &self.inner.install).finish_non_exhaustive()
    }
}

/// `stock.db` when it exists and has the schema this Apex reads; otherwise None, with the reason (newer or older
/// schema, damaged). Only the stock features go quiet: local assets never read stock.db.
pub(crate) fn open_usable(db_path: Option<&Path>) -> (Option<Arc<StockDb>>, Option<String>) {
    let Some(path) = db_path.filter(|p| p.is_file()) else {
        return (None, None);
    };
    let db = StockDb::new(path);
    match db.schema_problem() {
        Some(problem) => (None, Some(problem)),
        None => (Some(Arc::new(db)), None),
    }
}

impl StockLibrary {
    /// Opens the library of `bo3_root`: finds the helper (`configured_exe`, then `STOCKLIB_PATH` from `env`, then
    /// `<BO3>\bin\stocklib\stocklib.exe`) and checks the database (`db_path`, else the install's default one). This
    /// reads the disk (one small query), so call it where blocking is fine.
    pub fn open(bo3_root: Option<&Path>, configured_exe: Option<&str>, db_path: Option<&Path>, env: &StockEnv) -> Self {
        Self::open_with(bo3_root, configured_exe, db_path, env, HelperSettings::default())
    }

    /// [`StockLibrary::open`] with the helper's limits given (tests shorten them).
    pub fn open_with(
        bo3_root: Option<&Path>,
        configured_exe: Option<&str>,
        db_path: Option<&Path>,
        env: &StockEnv,
        settings: HelperSettings,
    ) -> Self {
        // The real path, as the helper, Dragon and Blackbird resolve it: every call names the same install and stock.db.
        let install = bo3_root.map(canonical);
        let db_path = db_path.map(Path::to_path_buf).or_else(|| install.as_deref().and_then(|i| env.default_db_path(i)));
        let exe = Self::locate(bo3_root, configured_exe, env);
        let (db, problem) = open_usable(db_path.as_deref());
        let problem = problem.unwrap_or_default();
        let state = if bo3_root.is_none() && db.is_none() {
            StockState::Unavailable
        } else if db.is_some() {
            StockState::Ready
        } else if !problem.is_empty() && exe.is_none() {
            StockState::Failed
        } else if exe.is_none() {
            StockState::HelperMissing
        } else {
            StockState::NeedsIndex
        };
        Self {
            inner: Arc::new(Inner {
                install,
                db_path,
                env: env.clone(),
                settings,
                st: Mutex::new(State { exe, db, state, problem, progress: String::new(), fraction: 0.0, status: StockStatus::unknown("", "") }),
                helper: Mutex::new(None),
                refreshing: Mutex::new(false),
                idle: Condvar::new(),
                index_cancel: Mutex::new(None),
                listeners: Mutex::new(Vec::new()),
                next_listener: AtomicU64::new(0),
                backend: Mutex::new(None),
                status_gen: AtomicU64::new(0),
                cache_runs: Mutex::new(HashMap::new()),
            }),
        }
    }

    /// A library with no install behind it (mock data): nothing to search, nothing to offer.
    pub fn none() -> Self {
        Self::open(None, None, None, &StockEnv::default())
    }

    /// A library that answers from a database and a backend given to it (checks).
    pub fn for_database(db_path: &Path, backend: Option<Arc<dyn StockBackend>>, bo3_root: Option<&Path>) -> Self {
        let library = Self::open(bo3_root, None, Some(db_path), &StockEnv::default());
        library.set_backend(backend);
        library
    }

    // ── Finding the helper ──────────────────────────────────────────────────

    /// stocklib.exe: the path in the settings, then `STOCKLIB_PATH` (a file, or a folder holding it), then the default
    /// install location `<BO3>\bin\stocklib\stocklib.exe`. None when none of them exists.
    pub fn locate(bo3_root: Option<&Path>, configured: Option<&str>, env: &StockEnv) -> Option<PathBuf> {
        let mut candidates: Vec<PathBuf> = Vec::new();
        for raw in [configured, env.stocklib_path.as_deref()].into_iter().flatten() {
            let path = raw.trim().trim_matches('"');
            if path.trim().is_empty() {
                continue;
            }
            let path = PathBuf::from(path);
            candidates.push(if path.is_dir() { path.join("stocklib.exe") } else { path });
        }
        if let Some(root) = bo3_root {
            candidates.push(root.join("bin").join("stocklib").join("stocklib.exe"));
        }
        candidates.into_iter().find(|c| c.is_file())
    }

    // ── What the library knows ──────────────────────────────────────────────

    /// The BO3 install this library belongs to, canonical.
    pub fn install(&self) -> Option<&str> {
        self.inner.install.as_deref()
    }

    pub fn db_path(&self) -> Option<&Path> {
        self.inner.db_path.as_deref()
    }

    pub fn exe_path(&self) -> Option<PathBuf> {
        lock(&self.inner.st).exe.clone()
    }

    /// The database, when there is a usable one. A refresh that finishes replaces it with a new reader.
    pub fn db(&self) -> Option<Arc<StockDb>> {
        lock(&self.inner.st).db.clone()
    }

    pub fn state(&self) -> StockState {
        lock(&self.inner.st).state
    }

    /// Why the helper failed (shown in the library's note); empty otherwise.
    pub fn problem(&self) -> String {
        lock(&self.inner.st).problem.clone()
    }

    /// "Indexing stock assets… 42%" while a refresh runs; empty otherwise.
    pub fn progress(&self) -> String {
        lock(&self.inner.st).progress.clone()
    }

    /// 0..1 while a refresh runs and knows its size; otherwise 0.
    pub fn progress_fraction(&self) -> f64 {
        lock(&self.inner.st).fraction
    }

    pub fn is_refreshing(&self) -> bool {
        *lock(&self.inner.refreshing)
    }

    /// The helper is writing into the install (a clone, an undo, a sound copy): closing Apex should wait or ask.
    pub fn is_writing(&self) -> bool {
        lock(&self.inner.helper).as_ref().is_some_and(|h| h.is_writing())
    }

    /// An index exists to search.
    pub fn can_search(&self) -> bool {
        self.db().is_some_and(|db| db.exists())
    }

    /// True when the dependencies, a clone or the fields can be asked for: a backend is set, or the helper is installed.
    pub fn can_ask(&self) -> bool {
        self.backend().is_some() || lock(&self.inner.st).exe.is_some()
    }

    /// The helper's last library-wide `status` answer; "unknown" until the first one lands, or when the helper is
    /// missing or fails. Features read the verdicts (`use_directly`) and show the reason and fix when they are off.
    pub fn status(&self) -> StockStatus {
        lock(&self.inner.st).status.clone()
    }

    /// Answers deps / extract / undo / describe instead of the helper (checks); None: the helper.
    pub fn set_backend(&self, backend: Option<Arc<dyn StockBackend>>) {
        *lock(&self.inner.backend) = backend;
    }

    pub(crate) fn backend(&self) -> Option<Arc<dyn StockBackend>> {
        lock(&self.inner.backend).clone()
    }

    /// Calls `listener` on every change, on the thread that made it; the id unsubscribes it.
    pub fn subscribe(&self, listener: impl Fn(StockEvent) + Send + Sync + 'static) -> u64 {
        let id = self.inner.next_listener.fetch_add(1, Ordering::AcqRel) + 1;
        lock(&self.inner.listeners).push((id, Arc::new(listener)));
        id
    }

    pub fn unsubscribe(&self, id: u64) {
        lock(&self.inner.listeners).retain(|(i, _)| *i != id);
    }

    pub(crate) fn notify(&self, event: StockEvent) {
        let listeners: Vec<Listener> = lock(&self.inner.listeners).iter().map(|(_, l)| Arc::clone(l)).collect();
        for listener in listeners {
            listener(event);
        }
    }

    /// Points the library at another helper (the settings field): re-reads where things stand and refreshes.
    pub fn use_helper(&self, exe: Option<&str>) {
        let located = Self::locate(self.inner.install.as_deref().map(Path::new), exe, &self.inner.env);
        if let Some(old) = lock(&self.inner.helper).take() {
            old.close();
        }
        {
            let mut st = lock(&self.inner.st);
            st.exe = located.clone();
            st.problem.clear();
            st.state = if st.db.is_some() {
                StockState::Ready
            } else if located.is_none() {
                StockState::HelperMissing
            } else {
                StockState::NeedsIndex
            };
        }
        self.notify(StockEvent::Changed);
        if located.is_some() {
            self.start_refresh(false);
        }
    }

    // ── The helper process ──────────────────────────────────────────────────

    fn ensure_helper(&self) -> Option<Arc<StockHelper>> {
        let mut slot = lock(&self.inner.helper);
        if let Some(helper) = slot.as_ref().filter(|h| h.is_running()) {
            return Some(Arc::clone(helper));
        }
        if let Some(old) = slot.take() {
            old.close();
        }
        let (exe, has_db) = {
            let st = lock(&self.inner.st);
            (st.exe.clone()?, st.db.is_some())
        };
        match StockHelper::start(&exe, self.inner.install.as_deref(), self.inner.db_path.as_deref(), self.inner.settings) {
            Ok(helper) => {
                let helper = Arc::new(helper);
                *slot = Some(Arc::clone(&helper));
                Some(helper)
            }
            Err(error) => {
                let mut st = lock(&self.inner.st);
                st.problem = if error.is_empty() { "the helper did not start".to_owned() } else { error };
                st.state = if has_db { StockState::Ready } else { StockState::Failed };
                None
            }
        }
    }

    /// One request to the helper, started on demand: waits for its ready event, then for the answer.
    pub(crate) fn call(
        &self,
        method: &str,
        params: Option<Map<String, Value>>,
        on_event: Option<EventHandler>,
        cancel: &CancelToken,
    ) -> Result<Value, StockError> {
        let Some(helper) = self.ensure_helper() else {
            let (has_exe, problem) = {
                let st = lock(&self.inner.st);
                (st.exe.is_some(), st.problem.clone())
            };
            return Err(StockError::helper(if !has_exe {
                "The stock helper is not installed.".to_owned()
            } else if problem.is_empty() {
                "The stock helper could not start.".to_owned()
            } else {
                format!("The stock helper could not start: {problem}")
            }));
        };
        helper.wait_ready(self.inner.settings.ready_timeout, cancel)?;
        helper.call(method, params, on_event, cancel)
    }

    /// Closes the helper (it finishes a clone or undo it is in the middle of) and stops waiting on caches.
    pub fn close(&self) {
        if let Some(helper) = lock(&self.inner.helper).take() {
            helper.close();
        }
    }

    /// Waits until no refresh is running (or `limit` passes); true when idle.
    pub fn wait_idle(&self, limit: Duration) -> bool {
        let deadline = std::time::Instant::now() + limit;
        let mut running = lock(&self.inner.refreshing);
        while *running {
            let now = std::time::Instant::now();
            if now >= deadline {
                return false;
            }
            running = self.inner.idle.wait_timeout(running, deadline - now).unwrap_or_else(std::sync::PoisonError::into_inner).0;
        }
        true
    }

    /// The helper currently running, for tests that watch its process.
    pub fn helper(&self) -> Option<Arc<StockHelper>> {
        lock(&self.inner.helper).clone()
    }
}
