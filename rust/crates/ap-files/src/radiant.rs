//! Telling Radiant (and APE, and any other tool on the GDT database) about Apex's changes (C# `RadiantSync`,
//! AP-SAVE-30), as APE does:
//!
//! * Every changed value is a line appended to `<BO3>\gdtDB\live\changes.log`:
//!   `<sender> 0 <type> <asset> <key> <value>`. The sender is APE's `%016.16llX` of (start time << 32 | process id);
//!   readers skip their own lines and split only the first five spaces, so a value may hold spaces (apeAssetDataModel
//!   0x140071560, writer 0x140081CD0, gated by the `EnableSync` setting, on by default). Radiant monitors the file
//!   (`gdt_db_monitor_enabled`).
//! * After a save, `<BO3>\gdtdb\gdtdb.exe /update` brings `gdt.db`, which Radiant looks assets up in, up to date with
//!   the GDTs on disk (Save All 0x140079DD0, Save 0x1400B19B0; started and not waited for).
//!
//! Nothing here is created: without the install's `gdtDB\live` folder or `gdtdb.exe` it does nothing. The writes stay
//! inside the install the caller names; tests point it at a temp folder.
//!
//! 0.4.4 polled the update process from the UI thread (`Exited` posted back to the dispatcher). Here one waiter thread
//! per update starts the next one when a save arrived meanwhile, so the host has nothing to pump.

use std::collections::HashMap;
use std::fs::OpenOptions;
use std::io::{self, Write as _};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{SystemTime, UNIX_EPOCH};

/// One asset as the sync sees it: what changed is read off these. `values` is in the asset's own order (the order of
/// the lines written).
#[derive(Clone, Copy, Debug)]
pub struct RadiantRecord<'a> {
    /// Identity across calls (the sync remembers what it sent per id).
    pub id: u64,
    /// The asset type (`weapon`, `xanim`…).
    pub asset_type: &'a str,
    /// The asset name.
    pub name: &'a str,
    /// Its keys and values now.
    pub values: &'a [(String, String)],
    /// Its values at the start of the session, if it has some (the first diff is against these), else `values`.
    pub baseline: Option<&'a [(String, String)]>,
    /// False for a record whose keys aren't loaded (nothing to send).
    pub materialized: bool,
}

/// What a running `gdtdb.exe /update` is, as far as the sync needs it.
pub trait UpdateChild: Send {
    /// Blocks until the process has exited.
    fn wait(&mut self);
}

/// Starts `gdtdb.exe /update`.
pub trait UpdateRunner: Send + Sync {
    /// Starts `exe /update` in `dir`, without a window, and does not wait.
    ///
    /// # Errors
    /// The process could not be started.
    fn start(&self, exe: &Path, dir: &Path) -> io::Result<Box<dyn UpdateChild>>;
}

/// The real thing: a hidden child process.
#[derive(Debug, Default)]
pub struct ProcessRunner;

struct Process(std::process::Child);

impl UpdateChild for Process {
    fn wait(&mut self) {
        let _ = self.0.wait();
    }
}

impl UpdateRunner for ProcessRunner {
    fn start(&self, exe: &Path, dir: &Path) -> io::Result<Box<dyn UpdateChild>> {
        let mut command = Command::new(exe);
        command.arg("/update").current_dir(dir);
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt as _;
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            command.creation_flags(CREATE_NO_WINDOW);
        }
        Ok(Box::new(Process(command.spawn()?)))
    }
}

#[derive(Default)]
struct UpdateState {
    running: bool,
    again: bool,
    started: usize,
    last_error: Option<String>,
}

struct UpdateShared {
    gdtdb: PathBuf,
    runner: Arc<dyn UpdateRunner>,
    enabled: AtomicBool,
    state: Mutex<UpdateState>,
}

/// What was last sent for one record.
#[derive(Default)]
struct Sent {
    next_seq: usize,
    /// Lower-cased key -> (order, key as first sent, value).
    keys: HashMap<String, (usize, String, String)>,
}

type ValueOf = Box<dyn Fn(u64, &str) -> String + Send>;

/// The change log writer and the database updater.
pub struct RadiantSync {
    log: PathBuf,
    sender: String,
    value_of: ValueOf,
    sent: HashMap<u64, Sent>,
    update: Arc<UpdateShared>,
    lines_written: usize,
    last_error: Option<String>,
}

impl RadiantSync {
    /// A sync for the install at `bo3_root`. `value_of(record id, key)` is what a key a record doesn't set reads as
    /// (its parent's value, else the default): a key removed from a derived asset is sent as the value it now
    /// inherits.
    pub fn new(bo3_root: &Path, value_of: impl Fn(u64, &str) -> String + Send + 'static) -> Self {
        let now = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs());
        Self::with_parts(bo3_root, value_of, Arc::new(ProcessRunner), sender_id(now, std::process::id()))
    }

    /// [`new`](Self::new) with the update runner and the sender field chosen (tests).
    pub fn with_parts(
        bo3_root: &Path,
        value_of: impl Fn(u64, &str) -> String + Send + 'static,
        runner: Arc<dyn UpdateRunner>,
        sender: String,
    ) -> Self {
        Self {
            log: bo3_root.join("gdtDB").join("live").join("changes.log"),
            sender,
            value_of: Box::new(value_of),
            sent: HashMap::new(),
            update: Arc::new(UpdateShared {
                gdtdb: bo3_root.join("gdtdb").join("gdtdb.exe"),
                runner,
                enabled: AtomicBool::new(true),
                state: Mutex::new(UpdateState::default()),
            }),
            lines_written: 0,
            last_error: None,
        }
    }

    /// This process's sender field.
    #[must_use]
    pub fn sender(&self) -> &str {
        &self.sender
    }

    /// False stops both kinds of notice (the user's setting).
    pub fn set_enabled(&self, enabled: bool) {
        self.update.enabled.store(enabled, Ordering::Relaxed);
    }

    /// Whether notices are sent.
    #[must_use]
    pub fn enabled(&self) -> bool {
        self.update.enabled.load(Ordering::Relaxed)
    }

    /// Lines written so far.
    #[must_use]
    pub fn lines_written(&self) -> usize {
        self.lines_written
    }

    /// Why the last write or update start failed (`None` when it didn't).
    #[must_use]
    pub fn last_error(&self) -> Option<String> {
        self.last_error
            .clone()
            .or_else(|| self.update.state.lock().unwrap_or_else(PoisonError::into_inner).last_error.clone())
    }

    /// Times `gdtdb.exe /update` was started.
    #[must_use]
    pub fn updates_started(&self) -> usize {
        self.update.state.lock().unwrap_or_else(PoisonError::into_inner).started
    }

    /// These records' values may have changed: append a line for each key whose value differs from what was last sent
    /// (the first time, from the record's value before the session's first edit of it).
    pub fn changed(&mut self, records: &[RadiantRecord<'_>]) {
        let value_of = std::mem::replace(&mut self.value_of, Box::new(|_, _| String::new()));
        self.changed_with(records, &*value_of);
        self.value_of = value_of;
    }

    /// [`changed`](Self::changed) with what a key a record doesn't set reads as given for this call, for a caller
    /// whose records can't be reached from another thread (the app's store lives on the UI thread).
    pub fn changed_with(&mut self, records: &[RadiantRecord<'_>], value_of: &dyn Fn(u64, &str) -> String) {
        if !self.enabled() {
            return;
        }
        let mut lines = String::new();
        for r in records {
            if !r.materialized {
                continue;
            }
            let sent = self.sent.entry(r.id).or_insert_with(|| {
                let mut s = Sent::default();
                for (k, v) in r.baseline.unwrap_or(r.values) {
                    s.set(k, v);
                }
                s
            });
            let mut now_keys = std::collections::HashSet::new();
            for (key, value) in r.values {
                now_keys.insert(key.to_lowercase());
                if sent.keys.get(&key.to_lowercase()).is_none_or(|(_, _, was)| was != value) {
                    push_line(&mut lines, &self.sender, r, key, value);
                    sent.set(key, value);
                }
            }
            let mut gone: Vec<(usize, String)> = sent
                .keys
                .iter()
                .filter(|(k, _)| !now_keys.contains(*k))
                .map(|(k, (seq, orig, _))| (*seq, format!("{k}\u{0}{orig}")))
                .collect();
            gone.sort();
            for (_, packed) in gone {
                let Some((lower, orig)) = packed.split_once('\u{0}') else { continue };
                let value = value_of(r.id, orig);
                if sent.keys.get(lower).is_some_and(|(_, _, was)| *was != value) {
                    push_line(&mut lines, &self.sender, r, orig, &value);
                }
                sent.keys.remove(lower);
            }
        }
        if !lines.is_empty() {
            self.append(&lines);
        }
    }

    /// Forgets what was sent for a record (it was reloaded, renamed or deleted).
    pub fn forget(&mut self, id: u64) {
        self.sent.remove(&id);
    }

    /// GDTs were written: bring `gdt.db` up to date. One update at a time; a save during one runs another after it.
    pub fn saved(&self) {
        if !self.enabled() || !self.update.gdtdb.is_file() {
            return;
        }
        {
            let mut s = self.update.state.lock().unwrap_or_else(PoisonError::into_inner);
            if s.running {
                s.again = true;
                return;
            }
            s.running = true;
        }
        launch(&self.update);
    }

    fn append(&mut self, text: &str) {
        // The folder is the install's (APE's fopen "a+b" doesn't create it either).
        if !self.log.parent().is_some_and(Path::is_dir) {
            return;
        }
        let write = || -> io::Result<()> {
            let mut file = OpenOptions::new().create(true).append(true).open(&self.log)?;
            file.write_all(text.as_bytes())
        };
        match write() {
            Ok(()) => {
                self.lines_written += text.bytes().filter(|&b| b == b'\n').count();
                self.last_error = None;
            }
            Err(e) => self.last_error = Some(format!("{}: {e}", self.log.display())),
        }
    }
}

impl Sent {
    fn set(&mut self, key: &str, value: &str) {
        let lower = key.to_lowercase();
        match self.keys.get_mut(&lower) {
            Some(entry) => entry.2 = value.to_owned(),
            None => {
                self.keys.insert(lower, (self.next_seq, key.to_owned(), value.to_owned()));
                self.next_seq += 1;
            }
        }
    }
}

/// Starts one update (the caller has set `running`). When it exits, a save that came meanwhile runs another.
fn launch(shared: &Arc<UpdateShared>) {
    let dir = shared.gdtdb.parent().unwrap_or(Path::new("."));
    // The state stays locked across the start: whoever sees the process running (the runner's observer, a `saved`)
    // also sees it counted, and a save that arrives while it starts waits to be remembered rather than being cleared.
    let mut state = shared.state.lock().unwrap_or_else(PoisonError::into_inner);
    state.again = false;
    let started = shared.runner.start(&shared.gdtdb, dir);
    match started {
        Ok(mut child) => {
            state.started += 1;
            state.last_error = None;
            drop(state);
            let waiting = Arc::clone(shared);
            let spawned = std::thread::Builder::new().name("apex-gdtdb-update".into()).spawn(move || {
                child.wait();
                let again = {
                    let mut s = waiting.state.lock().unwrap_or_else(PoisonError::into_inner);
                    s.running = false;
                    let again = s.again && waiting.enabled.load(Ordering::Relaxed);
                    if again {
                        s.running = true;
                    }
                    again
                };
                if again {
                    launch(&waiting);
                }
            });
            if spawned.is_err() {
                shared.state.lock().unwrap_or_else(PoisonError::into_inner).running = false;
            }
        }
        Err(e) => {
            state.running = false;
            state.last_error = Some(format!("gdtdb.exe /update: {e}"));
        }
    }
}

/// This process's sender field: APE's `%016.16llX` of (Unix seconds << 32 | process id).
#[must_use]
pub fn sender_id(unix_seconds: u64, process_id: u32) -> String {
    format!("{:016X}", (u64::from(unix_seconds as u32) << 32) | u64::from(process_id))
}

/// One `changes.log` line (without its newline). Line breaks in a value become spaces: a reader takes one line per
/// change.
#[must_use]
pub fn line(sender: &str, asset_type: &str, asset: &str, key: &str, value: &str) -> String {
    format!("{sender} 0 {asset_type} {asset} {key} {}", value.replace(['\r', '\n'], " "))
}

fn push_line(out: &mut String, sender: &str, r: &RadiantRecord<'_>, key: &str, value: &str) {
    out.push_str(&line(sender, r.asset_type, r.name, key, value));
    out.push('\n');
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::sync::mpsc::{self, Receiver, Sender};

    use super::*;

    fn kv(pairs: &[(&str, &str)]) -> Vec<(String, String)> {
        pairs.iter().map(|(k, v)| ((*k).to_owned(), (*v).to_owned())).collect()
    }

    fn rec<'a>(id: u64, values: &'a [(String, String)], baseline: Option<&'a [(String, String)]>) -> RadiantRecord<'a> {
        RadiantRecord { id, asset_type: "weapon", name: "ar_test", values, baseline, materialized: true }
    }

    struct Install {
        dir: tempfile::TempDir,
    }

    impl Install {
        fn new() -> Self {
            let dir = tempfile::tempdir().unwrap();
            fs::create_dir_all(dir.path().join("gdtDB").join("live")).unwrap();
            Self { dir }
        }

        fn log(&self) -> String {
            fs::read_to_string(self.dir.path().join("gdtDB").join("live").join("changes.log")).unwrap_or_default()
        }

        fn sync(&self) -> RadiantSync {
            RadiantSync::with_parts(
                self.dir.path(),
                |_, _| "default".into(),
                Arc::new(ProcessRunner),
                "0000000100000002".into(),
            )
        }
    }

    #[test]
    fn ap_save_30_the_sender_is_unix_seconds_and_pid_as_sixteen_hex_digits() {
        assert_eq!(sender_id(0x6543_2100, 0x1234), "6543210000001234");
        assert_eq!(sender_id(1, 2), "0000000100000002");
        assert_eq!(sender_id(0xDEAD_BEEF, 0xFFFF_FFFF), "DEADBEEFFFFFFFFF");
    }

    #[test]
    fn ap_save_30_a_line_is_sender_zero_type_asset_key_value_with_line_breaks_as_spaces() {
        assert_eq!(line("S", "weapon", "ar_x", "fireSound", "a b"), "S 0 weapon ar_x fireSound a b");
        assert_eq!(line("S", "t", "n", "k", "one\r\ntwo\nthree"), "S 0 t n k one  two three");
    }

    #[test]
    fn ap_save_30_only_values_that_differ_from_the_session_start_are_sent_then_only_new_changes() {
        let i = Install::new();
        let mut sync = i.sync();
        let base = kv(&[("a", "1"), ("b", "2")]);
        let v1 = kv(&[("a", "1"), ("b", "3")]);
        sync.changed(&[rec(1, &v1, Some(&base))]);
        assert_eq!(i.log(), "0000000100000002 0 weapon ar_test b 3\n");
        assert_eq!(sync.lines_written(), 1);
        sync.changed(&[rec(1, &v1, Some(&base))]); // nothing new
        assert_eq!(sync.lines_written(), 1);
        let v2 = kv(&[("a", "9"), ("b", "3"), ("c", "new")]);
        sync.changed(&[rec(1, &v2, Some(&base))]);
        assert_eq!(
            i.log().lines().skip(1).collect::<Vec<_>>(),
            ["0000000100000002 0 weapon ar_test a 9", "0000000100000002 0 weapon ar_test c new"]
        );
    }

    #[test]
    fn ap_save_30_without_a_baseline_the_first_sight_is_the_baseline() {
        let i = Install::new();
        let mut sync = i.sync();
        let v = kv(&[("a", "1")]);
        sync.changed(&[rec(1, &v, None)]);
        assert_eq!(i.log(), "");
    }

    #[test]
    fn ap_save_30_a_removed_key_is_sent_as_the_value_it_now_inherits_unless_that_is_what_was_sent() {
        let i = Install::new();
        let mut sync = RadiantSync::with_parts(
            i.dir.path(),
            |_, key| if key == "b" { "2".into() } else { "inherited".into() },
            Arc::new(ProcessRunner),
            "S".into(),
        );
        let base = kv(&[("a", "1"), ("b", "2")]);
        let removed = kv(&[]);
        sync.changed(&[rec(1, &removed, Some(&base))]);
        // b inherits "2", what Radiant already has: no line. a inherits something else: a line.
        assert_eq!(i.log(), "S 0 weapon ar_test a inherited\n");
        // Gone for good: not sent again.
        sync.changed(&[rec(1, &removed, Some(&base))]);
        assert_eq!(sync.lines_written(), 1);
    }

    #[test]
    fn ap_save_30_keys_compare_ignoring_case_and_forget_starts_over() {
        let i = Install::new();
        let mut sync = i.sync();
        let base = kv(&[("FireSound", "a")]);
        let same_other_case = kv(&[("firesound", "a")]);
        sync.changed(&[rec(1, &same_other_case, Some(&base))]);
        assert_eq!(sync.lines_written(), 0);
        let changed = kv(&[("firesound", "b")]);
        sync.changed(&[rec(1, &changed, Some(&base))]);
        assert_eq!(sync.lines_written(), 1);
        sync.forget(1);
        sync.changed(&[rec(1, &changed, Some(&base))]);
        assert_eq!(sync.lines_written(), 2);
    }

    #[test]
    fn ap_save_30_unmaterialized_records_and_a_disabled_sync_send_nothing() {
        let i = Install::new();
        let mut sync = i.sync();
        let base = kv(&[("a", "1")]);
        let v = kv(&[("a", "2")]);
        let mut r = rec(1, &v, Some(&base));
        r.materialized = false;
        sync.changed(&[r]);
        sync.set_enabled(false);
        sync.changed(&[rec(1, &v, Some(&base))]);
        assert_eq!(sync.lines_written(), 0);
        sync.set_enabled(true);
        sync.changed(&[rec(1, &v, Some(&base))]);
        assert_eq!(sync.lines_written(), 1);
    }

    #[test]
    fn ap_save_30_the_live_folder_is_never_created() {
        let dir = tempfile::tempdir().unwrap();
        let mut sync = RadiantSync::with_parts(dir.path(), |_, _| String::new(), Arc::new(ProcessRunner), "S".into());
        let base = kv(&[("a", "1")]);
        let v = kv(&[("a", "2")]);
        sync.changed(&[rec(1, &v, Some(&base))]);
        assert_eq!(sync.lines_written(), 0);
        assert!(!dir.path().join("gdtDB").exists());
    }

    #[test]
    fn ap_save_30_lines_append_to_what_is_there_and_report_a_failed_write() {
        let i = Install::new();
        let log = i.dir.path().join("gdtDB").join("live").join("changes.log");
        fs::write(&log, "earlier line\n").unwrap();
        let mut sync = i.sync();
        let base = kv(&[("a", "1")]);
        let v = kv(&[("a", "2")]);
        sync.changed(&[rec(1, &v, Some(&base))]);
        assert!(i.log().starts_with("earlier line\n0000000100000002 0 weapon ar_test a 2\n"));
        // A folder where the log should be makes the write fail; the error is kept and a later good write clears it.
        fs::remove_file(&log).unwrap();
        fs::create_dir(&log).unwrap();
        let v2 = kv(&[("a", "3")]);
        sync.changed(&[rec(1, &v2, Some(&base))]);
        assert!(sync.last_error().is_some_and(|e| e.contains("changes.log")));
        fs::remove_dir(&log).unwrap();
        let v3 = kv(&[("a", "4")]);
        sync.changed(&[rec(1, &v3, Some(&base))]);
        assert_eq!(sync.last_error(), None);
    }

    /// A runner whose updates finish when the test says so.
    struct Manual {
        started: Sender<Sender<()>>,
    }

    struct Waiting(Receiver<()>);

    impl UpdateChild for Waiting {
        fn wait(&mut self) {
            let _ = self.0.recv();
        }
    }

    impl UpdateRunner for Manual {
        fn start(&self, _: &Path, _: &Path) -> io::Result<Box<dyn UpdateChild>> {
            let (finish, wait) = mpsc::channel();
            let _ = self.started.send(finish);
            Ok(Box::new(Waiting(wait)))
        }
    }

    fn with_gdtdb(i: &Install) {
        let dir = i.dir.path().join("gdtdb");
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("gdtdb.exe"), b"").unwrap();
    }

    #[test]
    fn ap_save_30_one_update_at_a_time_and_a_save_during_one_runs_another_after_it() {
        let i = Install::new();
        with_gdtdb(&i);
        let (started_tx, started_rx) = mpsc::channel();
        let sync = RadiantSync::with_parts(
            i.dir.path(),
            |_, _| String::new(),
            Arc::new(Manual { started: started_tx }),
            "S".into(),
        );
        sync.saved();
        let first = started_rx.recv_timeout(std::time::Duration::from_secs(5)).unwrap();
        sync.saved();
        sync.saved(); // however many arrive, one more runs
        assert!(started_rx.try_recv().is_err());
        assert_eq!(sync.updates_started(), 1);
        first.send(()).unwrap();
        let second = started_rx.recv_timeout(std::time::Duration::from_secs(5)).unwrap();
        assert_eq!(sync.updates_started(), 2);
        second.send(()).unwrap();
        // Nothing queued: no third.
        assert!(started_rx.recv_timeout(std::time::Duration::from_millis(300)).is_err());
        sync.saved();
        assert!(started_rx.recv_timeout(std::time::Duration::from_secs(5)).is_ok());
    }

    #[test]
    fn ap_save_30_without_gdtdb_or_when_disabled_no_update_starts() {
        let i = Install::new();
        let (tx, rx) = mpsc::channel();
        let sync =
            RadiantSync::with_parts(i.dir.path(), |_, _| String::new(), Arc::new(Manual { started: tx }), "S".into());
        sync.saved();
        assert!(rx.try_recv().is_err());
        with_gdtdb(&i);
        sync.set_enabled(false);
        sync.saved();
        assert!(rx.try_recv().is_err());
        assert_eq!(sync.updates_started(), 0);
    }

    #[test]
    fn ap_save_30_a_process_that_cannot_start_is_reported_and_the_next_save_tries_again() {
        struct Broken;
        impl UpdateRunner for Broken {
            fn start(&self, _: &Path, _: &Path) -> io::Result<Box<dyn UpdateChild>> {
                Err(io::Error::other("nope"))
            }
        }
        let i = Install::new();
        with_gdtdb(&i);
        let sync = RadiantSync::with_parts(i.dir.path(), |_, _| String::new(), Arc::new(Broken), "S".into());
        sync.saved();
        assert_eq!(sync.last_error().as_deref(), Some("gdtdb.exe /update: nope"));
        sync.saved();
        assert_eq!(sync.updates_started(), 0);
    }
}
