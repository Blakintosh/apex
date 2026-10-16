//! Read-only live watcher over the GDT roots (C# `GdtWatcher`, AP-DATA-29, AP-DATA-30, AP-BRW-48, AP-BRW-49).
//!
//! One recursive `notify` watcher (`ReadDirectoryChangesW` on Windows) per root sees `*.gdt` and `*.gdtx`, and every
//! event is coalesced into one batch: it is raised 500 ms after the last event, never more than 2000 ms after the
//! burst's first, on the watcher's own thread, one batch at a time and in order. A 300-file sync is one batch, not 300
//! callbacks. It never writes anything and degrades gracefully: a missing root is skipped, an overflow ("too many
//! changes at once", or the directory going away) rescans that root against a snapshot of its files' write times, and
//! a consumer that panics does not take the watcher down.
//!
//! What the port adds to 0.4.4:
//!
//! * a changed file arrives with its [`GdtStamp`] (length and content hash), so the caller can tell Apex's own write
//!   from someone else's by comparing hashes (the C# consumer hashed the file again);
//! * a file that can't be read yet (another program is still writing it) is retried on the next batch, up to
//!   [`WatchTiming::max_retries`] times, then reported as abandoned instead of forever
//!   (`ap_data_fix_a_permanently_locked_file_is_given_up_on`);
//! * the first snapshot of a root is taken on its own thread and the flush never waits for it
//!   (`ap_data_fix_a_slow_first_snapshot_does_not_hold_up_the_flush`); 0.4.4 blocked the flush thread on the task.
//!
//! The one thing that differs from the C# is the event buffer: `notify` sizes `ReadDirectoryChangesW`'s buffer itself
//! (16 KB, not 64 KB). A burst that overflows it is the overflow case above, which rescans, so nothing is lost.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver};
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant, SystemTime};

use notify::{EventKind, RecursiveMode, Watcher as _};

use crate::backup::SIDECAR_EXTENSION;
use crate::stamp::GdtStamp;

/// How the watcher batches.
#[derive(Clone, Copy, Debug)]
pub struct WatchTiming {
    /// Quiet time after the last event before a batch is raised.
    pub debounce: Duration,
    /// Upper bound from a burst's first event, so a steady trickle still flushes.
    pub max_delay: Duration,
    /// How many times a file that can't be read is tried before it is given up on.
    pub max_retries: u32,
}

impl Default for WatchTiming {
    fn default() -> Self {
        Self { debounce: Duration::from_millis(500), max_delay: Duration::from_millis(2000), max_retries: 20 }
    }
}

/// A file that changed and what it holds now.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GdtChange {
    /// The path, as the event spelled it.
    pub path: PathBuf,
    /// Its content stamp (length and hash) as read for this batch.
    pub stamp: GdtStamp,
}

/// One settled burst of on-disk changes.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct GdtChangeBatch {
    /// `.gdt` and `.gdtx` paths that exist and changed.
    pub changed: Vec<GdtChange>,
    /// Paths that no longer exist.
    pub deleted: Vec<PathBuf>,
    /// Paths that could not be read after every retry: they stay as they were until they change again.
    pub abandoned: Vec<PathBuf>,
}

impl GdtChangeBatch {
    fn is_empty(&self) -> bool {
        self.changed.is_empty() && self.deleted.is_empty() && self.abandoned.is_empty()
    }
}

fn key(path: &Path) -> String {
    path.to_string_lossy().to_lowercase()
}

fn is_gdt(path: &Path) -> bool {
    let s = path.to_string_lossy();
    let ends = |ext: &str| {
        s.len() >= ext.len()
            && s.is_char_boundary(s.len() - ext.len())
            && s[s.len() - ext.len()..].eq_ignore_ascii_case(ext)
    };
    ends(".gdt") || ends(SIDECAR_EXTENSION)
}

// ---------------------------------------------------------------------------------------------------------------
// The batching clock: what is pending and when it is due.

#[derive(Debug, Default)]
struct Batcher {
    pending: Vec<PathBuf>,
    pending_keys: HashSet<String>,
    overflowed: Vec<usize>,
    abandoned: Vec<PathBuf>,
    burst_start: Option<Instant>,
    last_event: Option<Instant>,
}

impl Batcher {
    fn arm(&mut self, now: Instant) {
        self.burst_start.get_or_insert(now);
        self.last_event = Some(now);
    }

    fn push(&mut self, path: &Path, now: Instant) {
        if !is_gdt(path) {
            return;
        }
        if self.pending_keys.insert(key(path)) {
            self.pending.push(path.to_path_buf());
        }
        self.arm(now);
    }

    fn overflow(&mut self, root: usize, now: Instant) {
        if !self.overflowed.contains(&root) {
            self.overflowed.push(root);
        }
        self.arm(now);
    }

    fn abandon(&mut self, path: &Path, now: Instant) {
        self.abandoned.push(path.to_path_buf());
        self.arm(now);
    }

    /// When the next batch is due: the debounce after the last event, capped at the max delay after the first.
    fn due(&self, timing: &WatchTiming) -> Option<Instant> {
        let (start, last) = (self.burst_start?, self.last_event?);
        Some((last + timing.debounce).min(start + timing.max_delay))
    }

    fn take(&mut self) -> Taken {
        self.pending_keys.clear();
        self.burst_start = None;
        self.last_event = None;
        Taken {
            paths: std::mem::take(&mut self.pending),
            overflowed: std::mem::take(&mut self.overflowed),
            abandoned: std::mem::take(&mut self.abandoned),
        }
    }
}

struct Taken {
    paths: Vec<PathBuf>,
    overflowed: Vec<usize>,
    abandoned: Vec<PathBuf>,
}

/// Failed reads per path since the path last changed.
#[derive(Debug, Default)]
struct Retries(HashMap<String, u32>);

impl Retries {
    /// Counts a failed read; true while the path may be tried again, false (and forgotten) once it is given up on.
    fn fail(&mut self, path: &Path, max: u32) -> bool {
        let n = self.0.entry(key(path)).or_insert(0);
        *n += 1;
        if *n >= max {
            self.0.remove(&key(path));
            return false;
        }
        true
    }

    fn clear(&mut self, path: &Path) {
        self.0.remove(&key(path));
    }
}

// ---------------------------------------------------------------------------------------------------------------
// A watched root and its snapshot.

type Files = HashMap<String, (PathBuf, SystemTime)>;
type Snapshotter = Arc<dyn Fn(&Path) -> Files + Send + Sync>;

enum SnapshotState {
    /// Still being walked on its own thread; what the flushes learn meanwhile waits in `overlay`.
    Pending {
        rx: Receiver<Files>,
        overlay: HashMap<String, (PathBuf, Option<SystemTime>)>,
    },
    Ready(Files),
}

struct Root {
    dir: PathBuf,
    prefix: String,
    snapshot: SnapshotState,
    snapshotter: Snapshotter,
}

fn walk(dir: &Path) -> Files {
    let mut files = Files::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&d) else { continue };
        for entry in entries.flatten() {
            let path = entry.path();
            match entry.file_type() {
                Ok(t) if t.is_dir() => stack.push(path),
                Ok(t) if t.is_file() && is_gdt(&path) => {
                    if let Ok(time) = std::fs::metadata(&path).and_then(|m| m.modified()) {
                        files.insert(key(&path), (path, time));
                    }
                }
                _ => {}
            }
        }
    }
    files
}

impl Root {
    fn new(dir: &Path, snapshotter: Snapshotter) -> Self {
        let mut prefix = key(dir);
        while prefix.ends_with(['\\', '/']) {
            prefix.pop();
        }
        prefix.push('\\');
        let (tx, rx) = mpsc::channel();
        let (walker, d) = (Arc::clone(&snapshotter), dir.to_path_buf());
        let spawned = std::thread::Builder::new().name("apex-gdt-snapshot".into()).spawn(move || {
            let _ = tx.send(walker(&d));
        });
        let snapshot = if spawned.is_ok() {
            SnapshotState::Pending { rx, overlay: HashMap::new() }
        } else {
            SnapshotState::Ready(Files::new())
        };
        Self { dir: dir.to_path_buf(), prefix, snapshot, snapshotter }
    }

    fn contains(&self, path: &Path) -> bool {
        key(path).starts_with(&self.prefix)
    }

    /// The snapshot, if its first walk has finished (never waits for it).
    fn ready(&mut self) -> Option<&mut Files> {
        if let SnapshotState::Pending { rx, overlay } = &mut self.snapshot {
            match rx.try_recv() {
                Ok(mut files) => {
                    for (k, (path, time)) in overlay.drain() {
                        match time {
                            Some(t) => files.insert(k, (path, t)),
                            None => files.remove(&k),
                        };
                    }
                    self.snapshot = SnapshotState::Ready(files);
                }
                Err(mpsc::TryRecvError::Empty) => {}
                Err(mpsc::TryRecvError::Disconnected) => self.snapshot = SnapshotState::Ready(Files::new()),
            }
        }
        match &mut self.snapshot {
            SnapshotState::Ready(files) => Some(files),
            SnapshotState::Pending { .. } => None,
        }
    }

    /// Notes a flushed path's current state so a later rescan doesn't report it again.
    fn record(&mut self, path: &Path, written: Option<SystemTime>) {
        let k = key(path);
        if let Some(files) = self.ready() {
            match written {
                Some(t) => files.insert(k, (path.to_path_buf(), t)),
                None => files.remove(&k),
            };
        } else if let SnapshotState::Pending { overlay, .. } = &mut self.snapshot {
            overlay.insert(k, (path.to_path_buf(), written));
        }
    }

    /// Adds every new, modified or vanished file under the root to `pending`. With no first snapshot yet there is
    /// nothing to compare with, so every file now present counts as changed (the caller's hash check drops the ones
    /// that did not) and what was walked becomes the snapshot.
    fn rescan(&mut self, pending: &mut Vec<PathBuf>, seen: &mut HashSet<String>) {
        let now = (self.snapshotter)(&self.dir);
        let mut add = |p: &Path| {
            if seen.insert(key(p)) {
                pending.push(p.to_path_buf());
            }
        };
        match self.ready() {
            Some(before) => {
                for (k, (path, time)) in &now {
                    if before.get(k).is_none_or(|(_, old)| old != time) {
                        add(path);
                    }
                }
                for (k, (path, _)) in before.iter() {
                    if !now.contains_key(k) {
                        add(path);
                    }
                }
            }
            None => {
                for (path, _) in now.values() {
                    add(path);
                }
            }
        }
        self.snapshot = SnapshotState::Ready(now);
    }
}

// ---------------------------------------------------------------------------------------------------------------
// The flush: what the batch holds, from the real final state.

struct Flusher {
    roots: Vec<Root>,
    retries: Arc<Mutex<Retries>>,
    max_retries: u32,
}

impl Flusher {
    /// Turns what was taken into a batch and the paths to try again next time.
    fn flush(&mut self, taken: Taken) -> (GdtChangeBatch, Vec<PathBuf>) {
        let Taken { mut paths, overflowed, abandoned } = taken;
        let mut seen: HashSet<String> = paths.iter().map(|p| key(p)).collect();
        for i in overflowed {
            if let Some(root) = self.roots.get_mut(i) {
                root.rescan(&mut paths, &mut seen);
            }
        }
        let mut batch = GdtChangeBatch { abandoned, ..GdtChangeBatch::default() };
        let mut again = Vec::new();
        for path in paths {
            // Reconcile against the real final state: a delete+recreate burst nets to a change, and vice versa.
            if path.is_file() {
                match GdtStamp::read(&path) {
                    Ok((stamp, _)) => {
                        // The retry count stays: a consumer that can't use what it was given asks again, and
                        // those asks add up until the file changes (an event clears it).
                        self.record(&path, Some(stamp.last_write));
                        batch.changed.push(GdtChange { path, stamp });
                    }
                    Err(_)
                        if self
                            .retries
                            .lock()
                            .unwrap_or_else(PoisonError::into_inner)
                            .fail(&path, self.max_retries) =>
                    {
                        again.push(path);
                    }
                    Err(_) => batch.abandoned.push(path),
                }
            } else {
                self.retries.lock().unwrap_or_else(PoisonError::into_inner).clear(&path);
                self.record(&path, None);
                batch.deleted.push(path);
            }
        }
        (batch, again)
    }

    fn record(&mut self, path: &Path, written: Option<SystemTime>) {
        if let Some(root) = self.roots.iter_mut().find(|r| r.contains(path)) {
            root.record(path, written);
        }
    }
}

// ---------------------------------------------------------------------------------------------------------------
// The watcher.

type Callback = Box<dyn Fn(GdtChangeBatch) + Send + Sync>;

struct Shared {
    timing: WatchTiming,
    batcher: Mutex<Batcher>,
    wake: Condvar,
    flusher: Mutex<Flusher>,
    retries: Arc<Mutex<Retries>>,
    callback: Callback,
    disposed: std::sync::atomic::AtomicBool,
}

impl Shared {
    fn is_disposed(&self) -> bool {
        self.disposed.load(std::sync::atomic::Ordering::Acquire)
    }

    fn batcher(&self) -> std::sync::MutexGuard<'_, Batcher> {
        self.batcher.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// The watcher. Batches reach the callback on its own thread; dropping it stops everything.
pub struct GdtWatcher {
    shared: Arc<Shared>,
    snapshotter: Snapshotter,
    watchers: Mutex<Vec<notify::RecommendedWatcher>>,
    thread: Mutex<Option<JoinHandle<()>>>,
}

impl GdtWatcher {
    /// A watcher with the C#'s timing, calling `on_batch` for each settled burst.
    pub fn new(on_batch: impl Fn(GdtChangeBatch) + Send + Sync + 'static) -> Self {
        Self::with_timing(WatchTiming::default(), on_batch)
    }

    /// A watcher with chosen timing.
    pub fn with_timing(timing: WatchTiming, on_batch: impl Fn(GdtChangeBatch) + Send + Sync + 'static) -> Self {
        Self::build(timing, Arc::new(walk), Box::new(on_batch))
    }

    fn build(timing: WatchTiming, snapshotter: Snapshotter, callback: Callback) -> Self {
        let retries = Arc::new(Mutex::new(Retries::default()));
        let shared = Arc::new(Shared {
            timing,
            batcher: Mutex::new(Batcher::default()),
            wake: Condvar::new(),
            flusher: Mutex::new(Flusher {
                roots: Vec::new(),
                retries: Arc::clone(&retries),
                max_retries: timing.max_retries,
            }),
            retries,
            callback,
            disposed: std::sync::atomic::AtomicBool::new(false),
        });
        let runner = Arc::clone(&shared);
        let thread = std::thread::Builder::new().name("apex-gdt-watcher".into()).spawn(move || run(&runner)).ok();
        Self { shared, snapshotter, watchers: Mutex::new(Vec::new()), thread: Mutex::new(thread) }
    }

    /// Watches every GDT root of the install (see [`gdt_roots`](crate::gdt_roots)).
    pub fn watch_all(&self, roots: &[PathBuf]) {
        for dir in roots {
            self.watch(dir);
        }
    }

    /// Starts watching one directory recursively. False (and nothing happens) if it doesn't exist or the platform
    /// refuses: live updates simply won't fire for it.
    pub fn watch(&self, dir: &Path) -> bool {
        if self.shared.is_disposed() || !dir.is_dir() {
            return false;
        }
        let snapshotter = Arc::clone(&self.snapshotter);
        let index = {
            let mut f = self.shared.flusher.lock().unwrap_or_else(PoisonError::into_inner);
            f.roots.push(Root::new(dir, snapshotter));
            f.roots.len() - 1
        };
        let shared = Arc::clone(&self.shared);
        let handler = move |event: notify::Result<notify::Event>| {
            if shared.is_disposed() {
                return;
            }
            let now = Instant::now();
            let mut batcher = shared.batcher();
            match event {
                // Buffer overflow or the directory going away: individual events were lost, so the next batch
                // rescans this root instead of silently going stale.
                Err(_) => batcher.overflow(index, now),
                Ok(event) => {
                    if event.need_rescan() {
                        batcher.overflow(index, now);
                    }
                    if matches!(event.kind, EventKind::Access(_)) {
                        return;
                    }
                    for path in &event.paths {
                        if is_gdt(path) {
                            // A real change: whatever was failing to read gets a fresh run of tries.
                            shared.retries.lock().unwrap_or_else(PoisonError::into_inner).clear(path);
                            batcher.push(path, now);
                        }
                    }
                }
            }
            drop(batcher);
            shared.wake.notify_all();
        };
        let Ok(mut watcher) = notify::recommended_watcher(handler) else { return false };
        if watcher.watch(dir, RecursiveMode::Recursive).is_err() {
            return false;
        }
        self.watchers.lock().unwrap_or_else(PoisonError::into_inner).push(watcher);
        true
    }

    /// A consumer couldn't use `path` yet (it parsed badly, or another program is still writing it): report it again
    /// in the next batch. After [`WatchTiming::max_retries`] tries in a row it is given up on and comes back in
    /// `abandoned` instead.
    pub fn retry(&self, path: &Path) {
        let now = Instant::now();
        let keep_trying = self
            .shared
            .retries
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .fail(path, self.shared.timing.max_retries);
        {
            let mut b = self.shared.batcher();
            if keep_trying {
                b.push(path, now);
            } else {
                b.abandon(path, now);
            }
        }
        self.shared.wake.notify_all();
    }
}

fn run(shared: &Arc<Shared>) {
    loop {
        let taken = {
            let mut batcher = shared.batcher();
            loop {
                if shared.is_disposed() {
                    return;
                }
                match batcher.due(&shared.timing) {
                    None => batcher = shared.wake.wait(batcher).unwrap_or_else(PoisonError::into_inner),
                    Some(due) => {
                        let now = Instant::now();
                        if now >= due {
                            break;
                        }
                        batcher =
                            shared.wake.wait_timeout(batcher, due - now).unwrap_or_else(PoisonError::into_inner).0;
                    }
                }
            }
            batcher.take()
        };
        let (batch, again) = shared.flusher.lock().unwrap_or_else(PoisonError::into_inner).flush(taken);
        if !again.is_empty() {
            let now = Instant::now();
            let mut b = shared.batcher();
            for p in &again {
                b.push(p, now);
            }
        }
        if batch.is_empty() || shared.is_disposed() {
            continue;
        }
        // A misbehaving consumer must not kill the watcher.
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| (shared.callback)(batch)));
    }
}

impl Drop for GdtWatcher {
    fn drop(&mut self) {
        self.shared.disposed.store(true, std::sync::atomic::Ordering::Release);
        self.watchers.lock().unwrap_or_else(PoisonError::into_inner).clear();
        self.shared.wake.notify_all();
        if let Some(t) = self.thread.lock().unwrap_or_else(PoisonError::into_inner).take() {
            let _ = t.join();
        }
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::panic, reason = "a test fails by panicking")]

    use std::fs;
    use std::fs::OpenOptions;
    use std::os::windows::fs::OpenOptionsExt as _;
    use std::sync::mpsc::{self, Sender};

    use ap_gdt::stamp::Stamp;

    use super::*;

    const LONG: Duration = Duration::from_secs(10);

    fn timing() -> WatchTiming {
        WatchTiming { debounce: Duration::from_millis(500), max_delay: Duration::from_millis(2000), max_retries: 20 }
    }

    // --- the batching clock -------------------------------------------------------------------------------------

    #[test]
    fn ap_data_29_a_batch_is_due_after_the_quiet_time_but_never_past_the_max_delay_of_the_first_event() {
        let t0 = Instant::now();
        let at = |ms| t0 + Duration::from_millis(ms);
        let mut b = Batcher::default();
        assert_eq!(b.due(&timing()), None);
        b.push(Path::new("a.gdt"), at(0));
        assert_eq!(b.due(&timing()), Some(at(500)));
        b.push(Path::new("b.gdt"), at(400));
        assert_eq!(b.due(&timing()), Some(at(900)));
        // A steady trickle: each event pushes the quiet time out, but never past 2000 ms from the first.
        for ms in (800..2000).step_by(300) {
            b.push(Path::new("c.gdt"), at(ms));
        }
        assert_eq!(b.due(&timing()), Some(at(2000)));
        let taken = b.take();
        assert_eq!(taken.paths.len(), 3);
        assert_eq!(b.due(&timing()), None);
        b.push(Path::new("a.gdt"), at(5000));
        assert_eq!(b.due(&timing()), Some(at(5500)), "a new burst starts its own clock");
    }

    #[test]
    fn ap_data_29_only_gdt_and_gdtx_paths_count_and_a_path_is_queued_once_whatever_its_case() {
        let t0 = Instant::now();
        let mut b = Batcher::default();
        b.push(Path::new("notes.txt"), t0);
        b.push(Path::new("gdt"), t0);
        assert_eq!(b.due(&timing()), None);
        for p in ["A.GDT", "a.gdt", "b.GdtX", "dir\\c.gdt"] {
            b.push(Path::new(p), t0);
        }
        assert_eq!(b.take().paths.len(), 3);
    }

    #[test]
    fn ap_data_30_an_overflow_arms_the_clock_and_is_remembered_once_per_root() {
        let t0 = Instant::now();
        let mut b = Batcher::default();
        b.overflow(1, t0);
        b.overflow(1, t0);
        b.overflow(0, t0);
        assert!(b.due(&timing()).is_some());
        assert_eq!(b.take().overflowed, [1, 0]);
    }

    // --- the flush ---------------------------------------------------------------------------------------------

    fn flusher(dir: &Path, max_retries: u32) -> Flusher {
        flusher_with(dir, max_retries, Arc::new(walk))
    }

    fn flusher_with(dir: &Path, max_retries: u32, snapshotter: Snapshotter) -> Flusher {
        Flusher {
            roots: vec![Root::new(dir, snapshotter)],
            retries: Arc::new(Mutex::new(Retries::default())),
            max_retries,
        }
    }

    fn settle(f: &mut Flusher) {
        let deadline = Instant::now() + LONG;
        while Instant::now() < deadline {
            if f.roots[0].ready().is_some() {
                return;
            }
            std::thread::yield_now();
        }
        panic!("the first snapshot never finished");
    }

    fn taken(paths: &[&Path]) -> Taken {
        Taken { paths: paths.iter().map(|p| p.to_path_buf()).collect(), overflowed: Vec::new(), abandoned: Vec::new() }
    }

    fn later(path: &Path, secs: u64) {
        let file = OpenOptions::new().write(true).open(path).unwrap();
        file.set_modified(SystemTime::now() + Duration::from_secs(secs)).unwrap();
    }

    #[test]
    fn ap_data_30_a_path_is_changed_or_deleted_by_what_is_on_disk_when_the_batch_flushes() {
        let dir = tempfile::tempdir().unwrap();
        let mut f = flusher(dir.path(), 5);
        let (kept, gone) = (dir.path().join("kept.gdt"), dir.path().join("gone.gdt"));
        // kept: deleted and recreated within the burst -> a change. gone: created then removed -> deleted.
        fs::write(&kept, b"{ }").unwrap();
        let (batch, again) = f.flush(taken(&[&kept, &gone]));
        assert!(again.is_empty());
        assert_eq!(batch.changed.len(), 1);
        assert_eq!(batch.changed[0].path, kept);
        assert_eq!(batch.deleted, [gone]);
    }

    #[test]
    fn ap_data_29_a_change_carries_the_content_stamp_so_the_caller_can_spot_its_own_write() {
        let dir = tempfile::tempdir().unwrap();
        let mut f = flusher(dir.path(), 5);
        let p = dir.path().join("a.gdt");
        fs::write(&p, b"{\r\n}\r\n").unwrap();
        let (batch, _) = f.flush(taken(&[&p]));
        assert_eq!(batch.changed[0].stamp.content, Stamp::of(b"{\r\n}\r\n"));
    }

    #[test]
    fn ap_data_30_an_overflow_rescans_the_root_against_the_snapshot_and_reports_only_what_differs() {
        let dir = tempfile::tempdir().unwrap();
        let sub = dir.path().join("sub");
        fs::create_dir(&sub).unwrap();
        let (same, edited, removed) =
            (dir.path().join("same.gdt"), sub.join("edited.gdt"), dir.path().join("removed.gdtx"));
        for p in [&same, &edited, &removed] {
            fs::write(p, b"x").unwrap();
        }
        let mut f = flusher(dir.path(), 5);
        settle(&mut f);
        fs::write(&edited, b"y").unwrap();
        later(&edited, 100);
        fs::remove_file(&removed).unwrap();
        let added = dir.path().join("added.gdt");
        fs::write(&added, b"z").unwrap();
        fs::write(dir.path().join("ignored.txt"), b"z").unwrap();
        let (batch, _) = f.flush(Taken { paths: Vec::new(), overflowed: vec![0], abandoned: Vec::new() });
        let mut changed: Vec<_> = batch.changed.iter().map(|c| c.path.clone()).collect();
        changed.sort();
        assert_eq!(changed, [added, edited]);
        assert_eq!(batch.deleted, [removed]);
        // The batch updated the snapshot: another overflow reports nothing.
        let (again, _) = f.flush(Taken { paths: Vec::new(), overflowed: vec![0], abandoned: Vec::new() });
        assert!(again.is_empty(), "{again:?}");
    }

    #[test]
    fn ap_data_fix_a_permanently_locked_file_is_given_up_on() {
        // 0.4.4 retried a file it could not read on every batch, forever.
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("locked.gdt");
        fs::write(&p, b"x").unwrap();
        let _held = OpenOptions::new().read(true).write(true).share_mode(0).open(&p).unwrap();
        let mut f = flusher(dir.path(), 3);
        for attempt in 1..=2 {
            let (batch, again) = f.flush(taken(&[&p]));
            assert!(batch.is_empty(), "attempt {attempt}");
            assert_eq!(again, std::slice::from_ref(&p));
        }
        let (batch, again) = f.flush(taken(&[&p]));
        assert!(again.is_empty());
        assert_eq!(batch.abandoned, std::slice::from_ref(&p));
        assert!(batch.changed.is_empty());
    }

    #[test]
    fn ap_data_fix_a_locked_file_that_is_released_in_time_is_delivered_not_abandoned() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("busy.gdt");
        fs::write(&p, b"abc").unwrap();
        let mut f = flusher(dir.path(), 3);
        {
            let _held = OpenOptions::new().read(true).write(true).share_mode(0).open(&p).unwrap();
            let (batch, again) = f.flush(taken(&[&p]));
            assert!(batch.is_empty() && again.len() == 1);
        }
        let (batch, _) = f.flush(taken(&[&p]));
        assert_eq!(batch.changed.len(), 1);
        assert!(batch.abandoned.is_empty());
    }

    #[test]
    fn ap_data_fix_a_slow_first_snapshot_does_not_hold_up_the_flush() {
        // 0.4.4's flush waited on the root's first snapshot task (`_initial.Result`), so a big tree held every batch.
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("a.gdt");
        fs::write(&p, b"x").unwrap();
        let (release, gate) = mpsc::channel::<()>();
        let gate = Mutex::new(gate);
        let slow: Snapshotter = Arc::new(move |d: &Path| {
            // Only the root's own first walk waits for the test.
            if std::thread::current().name() == Some("apex-gdt-snapshot") {
                let _ = gate.lock().unwrap().recv();
            }
            walk(d)
        });
        let mut f = flusher_with(dir.path(), 5, slow);
        let (done_tx, done_rx) = mpsc::channel();
        let path = p.clone();
        let handle = std::thread::spawn(move || {
            let (batch, _) = f.flush(taken(&[&path]));
            let _ = done_tx.send(batch.changed.len());
            f
        });
        assert_eq!(done_rx.recv_timeout(LONG).expect("the flush waited for the snapshot"), 1);
        release.send(()).unwrap();
        let mut f = handle.join().unwrap();
        settle(&mut f);
        // What the flush learned while the walk ran is in the snapshot: nothing differs now.
        let (batch, _) = f.flush(Taken { paths: Vec::new(), overflowed: vec![0], abandoned: Vec::new() });
        assert!(batch.is_empty(), "{batch:?}");
    }

    #[test]
    fn ap_data_fix_an_overflow_before_the_first_snapshot_reports_every_file_instead_of_waiting() {
        let dir = tempfile::tempdir().unwrap();
        for n in ["a", "b"] {
            fs::write(dir.path().join(format!("{n}.gdt")), n).unwrap();
        }
        let (release, gate) = mpsc::channel::<()>();
        let gate = Mutex::new(gate);
        let slow: Snapshotter = Arc::new(move |d: &Path| {
            // The root's own first walk waits; the rescan's walk (on the flushing thread) does not.
            if std::thread::current().name() == Some("apex-gdt-snapshot") {
                let _ = gate.lock().unwrap().recv();
            }
            walk(d)
        });
        let mut f = flusher_with(dir.path(), 5, slow);
        let (batch, _) = f.flush(Taken { paths: Vec::new(), overflowed: vec![0], abandoned: Vec::new() });
        drop(release);
        assert_eq!(batch.changed.len(), 2);
    }

    // --- the live watcher --------------------------------------------------------------------------------------

    fn live(dir: &Path) -> (GdtWatcher, mpsc::Receiver<GdtChangeBatch>) {
        let (tx, rx) = mpsc::channel();
        let tx: Mutex<Sender<GdtChangeBatch>> = Mutex::new(tx);
        let w = GdtWatcher::with_timing(
            WatchTiming { debounce: Duration::from_millis(60), max_delay: Duration::from_millis(250), max_retries: 3 },
            move |b| {
                let _ = tx.lock().unwrap().send(b);
            },
        );
        assert!(w.watch(dir));
        (w, rx)
    }

    fn next_with(rx: &mpsc::Receiver<GdtChangeBatch>, want: impl Fn(&GdtChangeBatch) -> bool) -> GdtChangeBatch {
        let deadline = Instant::now() + LONG;
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            let b = rx.recv_timeout(left).expect("no matching batch");
            if want(&b) {
                return b;
            }
        }
    }

    #[test]
    fn ap_data_29_a_new_changed_and_deleted_gdt_each_reach_the_callback_with_the_stamp() {
        let dir = tempfile::tempdir().unwrap();
        let (_w, rx) = live(dir.path());
        let sub = dir.path().join("deep").join("er");
        fs::create_dir_all(&sub).unwrap();
        let p = sub.join("w.gdt");
        fs::write(&p, b"one").unwrap();
        let b = next_with(&rx, |b| b.changed.iter().any(|c| c.path.ends_with("w.gdt")));
        assert!(b.deleted.is_empty());
        fs::write(&p, b"two!").unwrap();
        let b = next_with(&rx, |b| b.changed.iter().any(|c| c.stamp.content == Stamp::of(b"two!")));
        assert!(b.deleted.is_empty());
        fs::remove_file(&p).unwrap();
        let b = next_with(&rx, |b| b.deleted.iter().any(|d| d.ends_with("w.gdt")));
        assert!(b.changed.is_empty());
    }

    #[test]
    fn ap_data_29_the_sidecar_counts_and_other_files_do_not() {
        let dir = tempfile::tempdir().unwrap();
        let (_w, rx) = live(dir.path());
        fs::write(dir.path().join("noise.txt"), b"x").unwrap();
        fs::write(dir.path().join("a.gdtx"), b"x").unwrap();
        let b = next_with(&rx, |b| !b.changed.is_empty());
        assert!(b.changed.iter().all(|c| c.path.to_string_lossy().ends_with(".gdtx")));
    }

    #[test]
    fn ap_data_30_a_consumer_that_panics_does_not_take_the_watcher_down() {
        let dir = tempfile::tempdir().unwrap();
        let (tx, rx) = mpsc::channel();
        let tx = Mutex::new(tx);
        let calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let c = Arc::clone(&calls);
        let (first_tx, first_rx) = mpsc::channel();
        let first_tx = Mutex::new(first_tx);
        let w = GdtWatcher::with_timing(
            WatchTiming { debounce: Duration::from_millis(40), max_delay: Duration::from_millis(200), max_retries: 3 },
            move |b| {
                if c.fetch_add(1, std::sync::atomic::Ordering::SeqCst) == 0 {
                    let _ = first_tx.lock().unwrap().send(());
                    panic!("consumer bug");
                }
                let _ = tx.lock().unwrap().send(b);
            },
        );
        assert!(w.watch(dir.path()));
        fs::write(dir.path().join("a.gdt"), b"1").unwrap();
        first_rx.recv_timeout(LONG).expect("the first batch never came");
        fs::write(dir.path().join("b.gdt"), b"2").unwrap();
        let b = next_with(&rx, |b| b.changed.iter().any(|c| c.path.ends_with("b.gdt")));
        assert!(!b.changed.is_empty());
    }

    #[test]
    fn ap_data_fix_a_consumer_that_keeps_asking_for_a_retry_is_told_the_file_is_abandoned() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("bad.gdt");
        fs::write(&p, b"x").unwrap();
        let (w, rx) = live(dir.path());
        for _ in 0..3 {
            w.retry(&p);
        }
        let b = next_with(&rx, |b| !b.abandoned.is_empty());
        assert_eq!(b.abandoned, std::slice::from_ref(&p));
        // A real change starts the count again.
        fs::write(&p, b"changed").unwrap();
        let b = next_with(&rx, |b| b.changed.iter().any(|c| c.stamp.content == Stamp::of(b"changed")));
        assert!(b.abandoned.is_empty());
    }

    #[test]
    fn ap_data_29_a_missing_root_is_skipped_and_dropping_stops_the_thread() {
        let dir = tempfile::tempdir().unwrap();
        let (w, _rx) = live(dir.path());
        assert!(!w.watch(&dir.path().join("nope")));
        drop(w); // joins the thread; a hang here is the failure
    }
}
