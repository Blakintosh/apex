//! The session journal: hot exit for unsaved edits (C# `Services/Session`). Every edit is appended to a small file
//! under `%LOCALAPPDATA%\Apex\session\<key>\`, never near the install, so a restart or a crash puts the session back.
//!
//! * [`entry`] is one record and its JSON, byte-compatible with what Apex 0.4.4 wrote.
//! * [`journal`] is the framed file, its reader, and the one background writer.
//! * This module is where a journal lives: the session key per install and the folder it sits in. The environment is
//!   read once, in [`SessionEnv::from_system`], and everything after that takes it as a parameter.
//!
//! What a record means (replay, conflicts with the GDT, tab restore) is the document model's business; this layer
//! only keeps records safe on disk and says whether the previous run ended cleanly.

mod entry;
mod journal;
#[cfg(test)]
mod tests;

use std::path::{Path, PathBuf};
use std::time::Duration;

use sha2::{Digest, Sha256};

pub use entry::{
    JournalChange, JournalEntry, JournalTab, OP_ADD, OP_BYE, OP_CLS, OP_DEL, OP_FLAT, OP_GDT, OP_HEAD, OP_MOV, OP_REN,
    OP_SET, OP_TABS, OP_XSET, OrderedMap,
};
pub use journal::{JournalOptions, MAX_RECORD, OpenError, ReadResult, SessionJournal, parse};

/// The journal's file name inside its session folder.
pub const FILE_NAME: &str = "journal.bin";
/// The `v` of the `head` record.
pub const FORMAT_VERSION: i32 = 1;
/// Names the folder that overrides the sessions root (tests, the screenshot harness).
pub const SESSION_DIR_VARIABLE: &str = "APEX_SESSION_DIR";
/// When set to `1`, no root is chosen unless [`SESSION_DIR_VARIABLE`] names one: mock data never touches a real
/// session.
pub const FORCE_MOCK_VARIABLE: &str = "APEX_FORCE_MOCK";

/// An entry lands on disk at most this long after the first edit that wasn't written yet. The wait is not restarted by
/// later edits, so a long scrub still reaches the disk four times a second.
pub const WRITE_DELAY: Duration = Duration::from_millis(250);
/// Past this size the journal is rewritten from the session as it stands.
pub const COMPACT_ABOVE: u64 = 8 * 1024 * 1024;
/// How long a clean close waits for the disk.
pub const CLOSE_FLUSH_TIMEOUT: Duration = Duration::from_secs(3);
/// How long crash handling waits for the disk.
pub const CRASH_FLUSH_TIMEOUT: Duration = Duration::from_secs(2);

/// What decides where sessions live, read from the machine once.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SessionEnv {
    /// `APEX_SESSION_DIR`, when set and not empty.
    pub session_dir: Option<PathBuf>,
    /// `APEX_FORCE_MOCK` is `1`.
    pub force_mock: bool,
    /// The user's local application data folder (`%LOCALAPPDATA%`).
    pub local_app_data: Option<PathBuf>,
}

impl SessionEnv {
    /// Reads the process environment. The only place in the session code that does.
    pub fn from_system() -> Self {
        let var = |name: &str| std::env::var_os(name).filter(|v| !v.is_empty());
        Self {
            session_dir: var(SESSION_DIR_VARIABLE).map(PathBuf::from),
            force_mock: crate::settings::mock_forced(),
            local_app_data: var("LOCALAPPDATA").map(PathBuf::from),
        }
    }

    /// The folder sessions live under: the override when given, otherwise `<local app data>\Apex\session`. `None`
    /// when mock data is forced without naming a folder, so a harness run never reads or writes a real user's
    /// session (and when there is no local app data folder to put one in, which C# would have resolved against the
    /// working directory).
    pub fn root(&self) -> Option<PathBuf> {
        self.root_named(crate::settings::APP_FOLDER)
    }

    /// [`SessionEnv::root`] with the default folder named `app_folder` (`Apex` or `Apex-dev`).
    pub fn root_named(&self, app_folder: &str) -> Option<PathBuf> {
        if let Some(dir) = &self.session_dir {
            return Some(dir.clone());
        }
        if self.force_mock {
            return None;
        }
        self.local_app_data.as_ref().map(|base| base.join(app_folder).join("session"))
    }
}

/// The session key of an install, so two installs (or the sample data) never mix: `mock` without one, otherwise
/// `live-` and the first 12 hex digits of the SHA-256 of the install path, absolute, without trailing separators,
/// lower-cased.
pub fn key_for(install: Option<&Path>) -> String {
    let Some(install) = install else {
        return "mock".to_owned();
    };
    let full = std::path::absolute(install).unwrap_or_else(|_| install.to_path_buf());
    let text = full.to_string_lossy();
    let trimmed = text.trim_end_matches(['\\', '/']);
    let lowered: String = trimmed.chars().map(simple_lower).collect();
    let hash = Sha256::digest(lowered.as_bytes());
    let mut key = String::from("live-");
    for byte in &hash[..6] {
        key.push_str(&format!("{byte:02x}"));
    }
    key
}

/// `ToLowerInvariant`'s one-to-one mapping: a character whose lower case is more than one character stays as it is.
fn simple_lower(c: char) -> char {
    let mut lower = c.to_lowercase();
    match (lower.next(), lower.next()) {
        (Some(one), None) => one,
        _ => c,
    }
}

/// The folder a session's journal lives in: `<root>\<key>`.
pub fn journal_dir(root: &Path, key: &str) -> PathBuf {
    root.join(key)
}
