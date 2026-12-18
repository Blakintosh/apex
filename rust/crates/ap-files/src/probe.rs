//! The filesystem seen through one small trait, so detection is a function of a probe: tests hand it a temp folder or
//! a fake that hangs, the app hands it the real disk.

use std::path::{Path, PathBuf};

/// What install detection asks of the disk. Every method answers "no" (or nothing) rather than failing: an
/// unreadable folder counts the same as a missing one. Implementations are called from a worker thread, so a
/// dead network drive can be abandoned after the probe timeout.
pub trait Probe: Send + Sync {
    /// Whether `path` is an existing folder (C# `Directory.Exists`).
    fn is_dir(&self, path: &Path) -> bool;
    /// The folders directly inside `path`, in the order the filesystem lists them (C# `Directory.EnumerateDirectories`).
    /// Empty when `path` can't be listed.
    fn subdirectories(&self, path: &Path) -> Vec<PathBuf>;
    /// The file's text, or `None` when it is missing or unreadable (C# `File.Exists` then `File.ReadAllText`): a
    /// leading BOM is removed and invalid UTF-8 replaced.
    fn read_to_string(&self, path: &Path) -> Option<String>;
}

/// The real filesystem.
#[derive(Debug, Clone, Copy, Default)]
pub struct FsProbe;

impl Probe for FsProbe {
    fn is_dir(&self, path: &Path) -> bool {
        path.is_dir()
    }

    fn subdirectories(&self, path: &Path) -> Vec<PathBuf> {
        let Ok(entries) = std::fs::read_dir(path) else {
            return Vec::new();
        };
        entries.filter_map(Result::ok).map(|e| e.path()).filter(|p| p.is_dir()).collect()
    }

    fn read_to_string(&self, path: &Path) -> Option<String> {
        let bytes = std::fs::read(path).ok()?;
        let bytes = bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(&bytes);
        Some(String::from_utf8_lossy(bytes).into_owned())
    }
}

/// Runs `work` on a thread and waits at most `timeout` for its answer; `None` when it didn't come in time (or the
/// thread could not start or panicked). A probe stuck on a dead network drive is abandoned, not joined: it ends
/// whenever the OS gives up on it.
pub(crate) fn within<T: Send + 'static>(
    timeout: std::time::Duration,
    work: impl FnOnce() -> T + Send + 'static,
) -> Option<T> {
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::Builder::new()
        .spawn(move || {
            // The receiver is gone when the wait timed out: nobody wants the answer.
            let _sent = tx.send(work());
        })
        .ok()?;
    rx.recv_timeout(timeout).ok()
}
