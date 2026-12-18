//! Crash logs (AP-BOOT-12): `crash-<yyyyMMdd-HHmmss-fff>-<pid>.log` in the logs folder, a two-line header then the
//! failure. At most [`PER_RUN`] are written by one run, and only the newest [`KEEP`] `crash-*.log` files stay.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};

use crate::settings::DataEnv;

/// `APEX_LOG_DIR`: keeps the logs in this folder instead (new in the port as in 0.4.4's harness).
pub const LOG_DIR_VARIABLE: &str = "APEX_LOG_DIR";
/// How many crash logs stay in the folder.
pub const KEEP: usize = 30;
/// How many one run writes before it stops (a failure in a loop must not fill the disk).
pub const PER_RUN: usize = 50;

static WRITTEN: AtomicUsize = AtomicUsize::new(0);

/// The logs folder: `APEX_LOG_DIR`, else `logs` in the machine-local data folder (`%LOCALAPPDATA%\Apex\logs`), else a
/// run that keeps no files still logs crashes under the temp folder.
#[must_use]
pub fn log_dir(env: &DataEnv, override_dir: Option<PathBuf>, temp: &Path) -> PathBuf {
    if let Some(dir) = override_dir {
        return dir;
    }
    env.folders().map_or_else(|| temp.join(crate::settings::APP_FOLDER).join("logs"), |f| f.local.join("logs"))
}

/// `crash-<stamp>-<pid>.log`.
#[must_use]
pub fn file_name(stamp: &str, pid: u32) -> String {
    format!("crash-{stamp}-{pid}.log")
}

/// The file's text: `Apex <version> · <timestamp> · <context>`, `<OS> · Rust · thread <id> (<name>)`, a blank line,
/// then the failure.
#[must_use]
pub fn log_text(version: &str, timestamp: &str, context: &str, thread: &str, detail: &str) -> String {
    format!("Apex {version} · {timestamp} · {context}\r\n{} · Rust · thread {thread}\r\n\r\n{detail}\r\n", std::env::consts::OS)
}

/// Writes one crash log into `dir` and trims the folder. `None` when this run has written [`PER_RUN`] already or the
/// file couldn't be written (there is nothing left to report that to).
pub fn write(dir: &Path, name: &str, text: &str) -> Option<PathBuf> {
    if WRITTEN.fetch_add(1, Ordering::SeqCst) >= PER_RUN {
        return None;
    }
    std::fs::create_dir_all(dir).ok()?;
    let path = dir.join(name);
    std::fs::write(&path, text).ok()?;
    prune(dir, KEEP);
    Some(path)
}

/// Writes a crash log for the failure now: the timestamp and file name are made here, in local time.
pub fn report(dir: &Path, version: &str, context: &str, thread: &str, detail: &str) -> Option<PathBuf> {
    let now = chrono::Local::now();
    let name = file_name(&now.format("%Y%m%d-%H%M%S-%3f").to_string(), std::process::id());
    let timestamp = now.format("%Y-%m-%d %H:%M:%S").to_string();
    write(dir, &name, &log_text(version, &timestamp, context, thread, detail))
}

/// Keeps the newest `keep` `crash-*.log` files (their names sort by time), deleting the rest.
pub fn prune(dir: &Path, keep: usize) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    let mut logs: Vec<PathBuf> = entries
        .filter_map(Result::ok)
        .map(|e| e.path())
        .filter(|p| {
            p.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.starts_with("crash-") && n.ends_with(".log"))
        })
        .collect();
    logs.sort();
    let excess = logs.len().saturating_sub(keep);
    for old in logs.into_iter().take(excess) {
        std::fs::remove_file(old).ok();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ap_boot_12_names_and_header() {
        assert_eq!(file_name("20260102-030405-123", 77), "crash-20260102-030405-123-77.log");
        let text = log_text("0.5.0", "2026-01-02 03:04:05", "startup, fatal", "1 (main)", "boom");
        let mut lines = text.lines();
        assert_eq!(lines.next(), Some("Apex 0.5.0 · 2026-01-02 03:04:05 · startup, fatal"));
        assert!(lines.next().is_some_and(|l| l.ends_with(" · Rust · thread 1 (main)")));
        assert_eq!(lines.next(), Some(""));
        assert_eq!(lines.next(), Some("boom"));
    }

    #[test]
    fn ap_boot_12_keeps_the_newest_thirty() {
        let dir = tempfile::tempdir().unwrap();
        for i in 0..35 {
            std::fs::write(dir.path().join(format!("crash-20260101-0000{i:02}-000-1.log")), "x").unwrap();
        }
        std::fs::write(dir.path().join("updates.log"), "kept").unwrap();
        prune(dir.path(), KEEP);
        let mut names: Vec<String> =
            std::fs::read_dir(dir.path()).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
        names.sort();
        assert_eq!(names.len(), 31);
        assert!(names.contains(&"updates.log".to_owned()));
        assert!(!names.iter().any(|n| n.contains("000000") || n.contains("000004")));
        assert!(names.iter().any(|n| n.contains("000034")));
    }

    #[test]
    fn the_logs_folder_follows_the_override_then_the_data_folder() {
        let temp = Path::new("T");
        let env = DataEnv { data_dir: Some(PathBuf::from("D")), ..DataEnv::default() };
        assert_eq!(log_dir(&env, Some(PathBuf::from("L")), temp), PathBuf::from("L"));
        assert_eq!(log_dir(&env, None, temp), Path::new("D").join("local").join("logs"));
        assert_eq!(log_dir(&DataEnv::default(), None, temp), Path::new("T").join(crate::settings::APP_FOLDER).join("logs"));
    }
}

/// The crash bookkeeping each thread keeps; Apex's `chrome::crash` reads and writes it. It lives in this library crate
/// rather than in Apex's because under hot patching (Apex's `docs/rust/hot-patching.md`) the app crate is recompiled
/// into every patch, and on Windows a patch's own code reaches thread-locals through the wrong TLS slot. This crate's
/// code isn't patched, so it stays in the running exe, where the slot is right.
pub mod thread_state {
    use std::cell::{Cell, RefCell};
    use std::path::PathBuf;

    /// What the last panic on a thread left behind.
    #[derive(Clone, Debug)]
    pub struct LastFailure {
        pub log: Option<PathBuf>,
        pub message: String,
        pub area: Option<&'static str>,
        pub recoverable: bool,
    }

    thread_local! {
        /// The command run last and when (the app clock's milliseconds): commands and the failures they cause are
        /// the UI thread's.
        static LAST_COMMAND: RefCell<Option<(String, u64)>> = const { RefCell::new(None) };
        /// How many `guarded` calls this thread is inside.
        static GUARD: Cell<u32> = const { Cell::new(0) };
        /// How many pieces of background work this thread is inside.
        static BACKGROUND: Cell<u32> = const { Cell::new(0) };
        /// What the work this thread is running is for ("preview of x (xmodel)"): the crash log's context names it.
        static LABEL: RefCell<Option<String>> = const { RefCell::new(None) };
        /// What the last panic on this thread left behind.
        static LAST: RefCell<LastFailure> =
            const { RefCell::new(LastFailure { log: None, message: String::new(), area: None, recoverable: true }) };
    }

    pub fn set_last_command(name: String, at: u64) {
        LAST_COMMAND.with(|last| *last.borrow_mut() = Some((name, at)));
    }

    pub fn last_command() -> Option<(String, u64)> {
        LAST_COMMAND.with(|last| last.borrow().clone())
    }

    /// Enters (`true`) or leaves a `guarded` call.
    pub fn guard_depth(enter: bool) {
        GUARD.with(|g| g.set(if enter { g.get() + 1 } else { g.get().saturating_sub(1) }));
    }

    pub fn is_guarded() -> bool {
        GUARD.with(Cell::get) > 0
    }

    /// Enters (`true`) or leaves background work.
    pub fn background_depth(enter: bool) {
        BACKGROUND.with(|b| b.set(if enter { b.get() + 1 } else { b.get().saturating_sub(1) }));
    }

    pub fn is_background() -> bool {
        BACKGROUND.with(Cell::get) > 0
    }

    /// Sets the label of the work this thread runs; returns the one it had.
    pub fn swap_label(label: Option<String>) -> Option<String> {
        LABEL.with(|l| l.replace(label))
    }

    pub fn label() -> Option<String> {
        LABEL.with(|l| l.borrow().clone())
    }

    pub fn set_last_failure(failure: LastFailure) {
        LAST.with(|l| *l.borrow_mut() = failure);
    }

    pub fn last_failure() -> LastFailure {
        LAST.with(|l| l.borrow().clone())
    }
}
