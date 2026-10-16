//! Reading `ui.json` without ever losing it (AP-SET-02, fixed from 0.4.4). 0.4.4 read the file and, on any failure,
//! used defaults silently; its next write then replaced the file in place, so a file that was merely locked, or
//! damaged, was overwritten and the user's pins, recents and paths were gone. Here:
//!
//! * missing: defaults;
//! * unreadable (locked by antivirus or a sync client): defaults, and writes blocked for the session so the file
//!   is not saved over;
//! * damaged (empty, `null`, not JSON, a value of the wrong type): moved to `ui.json.corrupt-<yyyyMMdd-HHmmss>`
//!   (UTC), then `ui.json.bak` (the last good save) restored, or defaults when there is no good backup; if the file
//!   can't be moved aside, defaults and writes blocked.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use super::json::parse;
use super::model::{UiSettings, utc_stamp};
use super::paths::with_suffix;
use crate::wait::Waiter;

/// How long to wait before reading a file another program has open a second time.
const RETRY_AFTER: Duration = Duration::from_millis(150);

/// What [`load`] found.
#[derive(Debug, Clone, PartialEq)]
pub struct Loaded {
    /// The settings to use: the file's, the backup's, or defaults.
    pub settings: UiSettings,
    pub outcome: LoadOutcome,
}

/// How the load went.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LoadOutcome {
    /// No settings file yet: defaults.
    Missing,
    /// Read the file.
    Read,
    /// The file was damaged. It was moved to `damaged` and the backup restored.
    RestoredBackup { damaged: PathBuf, backup_saved: Option<SystemTime> },
    /// The file was damaged and moved to `damaged`; there was no usable backup, so defaults.
    Damaged { damaged: PathBuf },
    /// Defaults, and nothing may be written this session, because writing would replace the only copy of the user's
    /// data.
    Blocked(WritesBlocked),
}

/// Why writes are blocked for the session.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WritesBlocked {
    pub path: PathBuf,
    pub reason: BlockReason,
}

/// What blocked the writes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BlockReason {
    /// Another program has the file open, so it couldn't be read. It isn't damaged.
    Locked { error: String },
    /// The file is damaged and couldn't be moved aside to keep it.
    DamagedAndUnmovable { error: String },
}

impl LoadOutcome {
    /// The block, when writes are off for the session.
    #[must_use]
    pub fn writes_blocked(&self) -> Option<&WritesBlocked> {
        match self {
            Self::Blocked(blocked) => Some(blocked),
            _ => None,
        }
    }
}

/// Reads a file as `File.ReadAllText` does: invalid UTF-8 becomes U+FFFD rather than an error.
fn read_text(path: &Path) -> io::Result<String> {
    fs::read(path).map(|bytes| String::from_utf8_lossy(&bytes).into_owned())
}

/// Reads once more after a pause when another program briefly has the file open. Access denied isn't retried.
fn read_with_retry(path: &Path, waiter: &dyn Waiter) -> io::Result<String> {
    match read_text(path) {
        Err(error) if error.kind() != io::ErrorKind::PermissionDenied => {
            waiter.wait(RETRY_AFTER);
            read_text(path)
        }
        result => result,
    }
}

/// `<path>.corrupt-<stamp>`, or with `-2`, `-3`... when two damaged files land in one second.
fn damaged_name(path: &Path, now: SystemTime) -> PathBuf {
    let first = with_suffix(path, &format!(".corrupt-{}", utc_stamp(now)));
    if !first.exists() {
        return first;
    }
    (2..).map(|n| with_suffix(&first, &format!("-{n}"))).find(|candidate| !candidate.exists()).unwrap_or(first)
}

/// Reads `ui.json` (see the module docs for what each failure does). `now` stamps a damaged file; `waiter` paces the
/// one retry. Runs on a background thread at start-up.
pub fn load(path: &Path, now: SystemTime, waiter: &dyn Waiter) -> Loaded {
    let defaults = |outcome| Loaded { settings: UiSettings::default(), outcome };
    if !path.exists() {
        return defaults(LoadOutcome::Missing);
    }
    let text = match read_with_retry(path, waiter) {
        Ok(text) => text,
        Err(error) => {
            let reason = BlockReason::Locked { error: error.to_string() };
            return defaults(LoadOutcome::Blocked(WritesBlocked { path: path.to_owned(), reason }));
        }
    };
    if let Ok(settings) = parse(&text) {
        return Loaded { settings, outcome: LoadOutcome::Read };
    }

    // Damaged. Keep it for recovery, and fall back to the copy the last good save left behind.
    let damaged = damaged_name(path, now);
    if let Err(error) = fs::rename(path, &damaged) {
        let reason = BlockReason::DamagedAndUnmovable { error: error.to_string() };
        return defaults(LoadOutcome::Blocked(WritesBlocked { path: path.to_owned(), reason }));
    }
    let backup = with_suffix(path, ".bak");
    if let Some(settings) = read_text(&backup).ok().and_then(|text| parse(&text).ok()) {
        let backup_saved = fs::metadata(&backup).and_then(|meta| meta.modified()).ok();
        return Loaded { settings, outcome: LoadOutcome::RestoredBackup { damaged, backup_saved } };
    }
    defaults(LoadOutcome::Damaged { damaged })
}
