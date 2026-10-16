//! Building and refreshing the index in the background, and asking the helper what the install has (`status`).
//! (C# `StockLibrary` "Index refresh" and "Status".)

use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use serde_json::{Map, Value};

use crate::error::StockError;
use crate::library::{StockEvent, StockLibrary, StockState, open_usable};
use crate::status::StockStatus;
use crate::sync::{CancelToken, lock};

/// Progress is reported at most this often.
pub const PROGRESS_INTERVAL: Duration = Duration::from_millis(250);

/// Lets one progress report through per [`PROGRESS_INTERVAL`]. The clock starts when the index does, so the first
/// event that comes sooner than that is dropped, as in 0.4.4.
#[derive(Debug, Clone, Copy)]
pub struct ProgressThrottle {
    last: Instant,
}

impl ProgressThrottle {
    pub fn new(now: Instant) -> Self {
        Self { last: now }
    }

    /// True when a report at `now` should be made (and then counts as the last).
    pub fn accept(&mut self, now: Instant) -> bool {
        if now.saturating_duration_since(self.last) < PROGRESS_INTERVAL {
            return false;
        }
        self.last = now;
        true
    }
}

/// "Indexing stock assets… 42%" (a first build) or "Refreshing stock assets… 42%".
pub fn progress_text(first_index: bool, fraction: f64) -> String {
    let percent = (fraction * 100.0).round();
    format!("{} stock assets… {percent:.0}%", if first_index { "Indexing" } else { "Refreshing" })
}

impl StockLibrary {
    /// Builds or refreshes the index in the background (cheap when nothing changed: the helper compares the
    /// fastfiles' fingerprints and writes nothing). Searches keep reading the old index until the refresh commits.
    ///
    /// With no index yet, building one reads every fastfile (minutes, gigabytes of memory), so it starts only when
    /// `user_asked` (Build index now, or opening a stock view), never silently at launch (AP-LIB-04).
    pub fn start_refresh(&self, user_asked: bool) {
        if self.backend().is_some() {
            return;
        }
        let (has_exe, has_db) = {
            let st = lock(&self.inner.st);
            (st.exe.is_some(), st.db.is_some())
        };
        if !has_exe {
            return;
        }
        if !has_db && !user_asked {
            let changed = {
                let mut st = lock(&self.inner.st);
                if !self.is_refreshing() && st.state != StockState::NeedsIndex {
                    st.state = StockState::NeedsIndex;
                    true
                } else {
                    false
                }
            };
            if changed {
                self.notify(StockEvent::Changed);
            }
            return;
        }
        {
            let mut running = lock(&self.inner.refreshing);
            if *running {
                return;
            }
            *running = true;
        }
        let token = CancelToken::new();
        *lock(&self.inner.index_cancel) = Some(token.clone());
        let me = self.clone();
        let spawned = std::thread::Builder::new().name("stock index".to_owned()).spawn(move || me.refresh(&token));
        if spawned.is_err() {
            self.finish_idle();
        }
    }

    /// Stops a running index or refresh (the helper drops it; what it has done is kept and resumes next time).
    pub fn cancel_index(&self) {
        let token = lock(&self.inner.index_cancel).clone();
        if let Some(token) = token {
            token.cancel();
        }
    }

    fn finish_idle(&self) {
        *lock(&self.inner.refreshing) = false;
        self.inner.idle.notify_all();
    }

    fn refresh(&self, cancel: &CancelToken) {
        {
            let mut st = lock(&self.inner.st);
            if st.db.is_none() {
                st.state = StockState::Indexing;
                st.progress = "Indexing stock assets…".to_owned();
            }
        }
        self.notify(StockEvent::Changed);
        let throttle = Arc::new(std::sync::Mutex::new(ProgressThrottle::new(Instant::now())));
        let me = self.clone();
        let on_event: crate::helper::EventHandler = Arc::new(move |event: &Value| {
            if event.get("event").and_then(Value::as_str) != Some("zone") || !lock(&throttle).accept(Instant::now()) {
                return;
            }
            let done = event.get("bytes_done").and_then(Value::as_i64).unwrap_or(0);
            let total = event.get("bytes_total").and_then(Value::as_i64).unwrap_or(0);
            #[allow(clippy::cast_precision_loss)]
            let fraction = if total > 0 { (done as f64 / total as f64).min(1.0) } else { 0.0 };
            {
                let mut st = lock(&me.inner.st);
                st.fraction = fraction;
                st.progress = progress_text(st.db.is_none(), fraction);
            }
            me.notify(StockEvent::Changed);
        });
        let outcome = self.call("index", None, Some(on_event), cancel);
        let problem = match outcome {
            Ok(_) | Err(StockError::Cancelled) => String::new(),
            Err(error) => error.to_string(),
        };
        // The refresh may have made the database (or replaced it): a new reader forgets what the old one cached.
        let (db, schema_problem) = open_usable(self.inner.db_path.as_deref());
        {
            let mut st = lock(&self.inner.st);
            st.progress.clear();
            st.fraction = 0.0;
            st.problem = schema_problem.unwrap_or(problem);
            st.db = db;
            st.state = if st.db.is_some() {
                StockState::Ready
            } else if !st.problem.is_empty() || st.exe.is_none() {
                StockState::Failed
            } else {
                StockState::NeedsIndex
            };
        }
        self.finish_idle();
        self.notify(StockEvent::Changed);
        // a new index changes what may be used directly (Dragon accepts the schema, the helper's own entry)
        self.start_status_refresh();
    }

    // ── Status: what the install has, what each feature may do ───────────────

    /// Asks for `status` now, off the calling thread; [`StockEvent::Changed`] fires when it lands.
    pub fn start_status_refresh(&self) {
        let me = self.clone();
        let _ = std::thread::Builder::new().name("stock status".to_owned()).spawn(move || {
            me.refresh_status(None, &CancelToken::new());
        });
    }

    /// What the helper says about the install. With `project` (a map or mod name) the answer also carries that
    /// project's last-build warnings, and it is returned to the caller **only**: the library-wide
    /// [`StockLibrary::status`] stays what it was. 0.4.4 stored every answer there, so asking about the map a dialog
    /// had picked replaced the status every other view read with one about that map
    /// (`ap_lib_fix_a_project_status_does_not_replace_the_library_status`). Without `project` the answer is stored
    /// and [`StockEvent::Changed`] fires; of two library-wide asks the later one wins.
    pub fn refresh_status(&self, project: Option<&str>, cancel: &CancelToken) -> StockStatus {
        let generation = (project.is_none()).then(|| self.inner.status_gen.fetch_add(1, Ordering::AcqRel) + 1);
        let status = self.status_of(project, cancel).unwrap_or_else(|error| {
            StockStatus::unknown(
                &format!("The Stock Library helper did not answer: {error}"),
                "Check that stocklib.exe is the version that matches Apex",
            )
        });
        if let Some(generation) = generation
            && generation == self.inner.status_gen.load(Ordering::Acquire)
        {
            lock(&self.inner.st).status = status.clone();
            self.notify(StockEvent::Changed);
        }
        status
    }

    pub(crate) fn status_of(&self, project: Option<&str>, cancel: &CancelToken) -> Result<StockStatus, StockError> {
        if let Some(fake) = self.backend() {
            return fake.status(project, cancel);
        }
        if lock(&self.inner.st).exe.is_none() {
            return Ok(StockStatus::unknown("The Stock Library helper (stocklib.exe) is not installed.", "Install it from Components"));
        }
        let mut args = Map::new();
        if let Some(project) = project.filter(|p| !p.is_empty()) {
            args.insert("project".to_owned(), Value::String(project.to_owned()));
        }
        Ok(StockStatus::parse(&self.call("status", Some(args), None, cancel)?))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_first_report_inside_the_interval_is_dropped_then_one_per_interval() {
        let start = Instant::now();
        let mut throttle = ProgressThrottle::new(start);
        assert!(!throttle.accept(start + Duration::from_millis(100)));
        assert!(throttle.accept(start + Duration::from_millis(250)));
        assert!(!throttle.accept(start + Duration::from_millis(400)));
        assert!(throttle.accept(start + Duration::from_millis(500)));
    }

    #[test]
    fn progress_reads_like_0_4_4() {
        assert_eq!(progress_text(true, 0.42), "Indexing stock assets… 42%");
        assert_eq!(progress_text(false, 1.0), "Refreshing stock assets… 100%");
    }
}
