//! Saving GDTs in place, file by file (C# `GdtSaveService`), as docs/save-path-design.md lays out:
//!
//! 1. preflight: the file is as Apex last read it (stamp), writable, and (a new GDT) not there yet; no lock yet;
//! 2. lock: open with read sharing only, so nobody else can write while Apex builds (a writer already there is a
//!    sharing violation: [`SaveStatus::Locked`]);
//! 3. re-check under the lock: read through the locked handle, which must match the preflight and the expected stamp;
//! 4. build: splice the edits into the bytes read under the lock (`ap_gdt::splice`);
//! 5. stage: delete a leftover `<file>.apex-tmp`, back up the original ([`BackupStore`]), write the new bytes to
//!    `<file>.apex-tmp` (create-new, flushed to disk) and read them back byte for byte;
//! 6. swap: release the lock and replace the file with the staged one (`ReplaceFileW`, which keeps the file's
//!    identity and ACLs as `File.Replace` does; a new file is renamed into place without overwriting), retried for up
//!    to [`GdtSaveService::swap_retry_budget`] while another program briefly holds the file;
//! 7. verify: the file on disk is exactly what was staged.
//!
//! Every file is checked, locked, built and staged before any is swapped, so a save that can't go through writes
//! nothing. Once swapping starts, the first file that doesn't end up saved stops the rest ("{x} wasn't saved because
//! {y} couldn't be."): requests come in an order (extension data before its GDT) that a later file must not get ahead
//! of. A `.gdtx` the edits leave with no blocks is removed instead of written: moved aside to `.apex-tmp` (atomic,
//! like a replace), checked to be what Apex read, then deleted; [`recover_removed_sidecar`] undoes a removal a crash
//! interrupted.
//!
//! The write guard ([`WriteGuard`], held by the [`BackupStore`]) is checked for every path a request can touch before
//! the first byte is written; a refusal is [`SaveError::Guard`] and nothing is touched. Thread-agnostic and UI-free:
//! the app calls it off the UI thread.
//!
//! Fixed from C# (docs/rust/parity.md, decisions):
//!
//! - a `ReplaceFileW` failure that moved the original away (1176, 1177) leaves nothing at the target. C# deleted the
//!   staged file and reported "The file is unchanged", so the user's GDT survived only in the backup. Here the staged
//!   file is moved into place; if that keeps failing the save is Failed, names the staged file and the backup, and
//!   the staged file is never deleted while the target is missing.
//!
//! Kept from C# as they are, oddities included:
//!
//! - when any file fails before the swaps, every other file is relabelled [`SaveStatus::NotWritten`], including one
//!   already found [`SaveStatus::Unchanged`] (its stamp stays set, but a caller rebasing only Saved and Unchanged files
//!   won't rebase it);
//! - a file held open with no sharing at all fails the preflight read, so it is [`SaveStatus::Failed`] ("Apex couldn't
//!   read …"), not Locked; only a writer that lets readers in reaches the lock step and reads as Locked;
//! - a restore ([`SaveRequest::replacement`]) that matches the file is Unchanged with no stamp, where an unchanged
//!   splice carries the stamp read in the preflight;
//! - once swapping has stopped, a file after the one that failed is NotWritten, but an Unchanged file keeps its status;
//! - backups taken while staging stay when a later file fails to stage or swap (nothing else is undone either);
//! - a removal whose moved-aside file changed, put back but then unreadable for its stamp, reports that it couldn't be
//!   put back.
//!
//! C#'s request carries a `Tag` (the caller's object) through to its result; here the results are in request order
//! and carry the path instead.

mod steps;
#[cfg(test)]
mod tests;

use std::fs::File;
use std::path::{Path, PathBuf};
use std::time::Duration;

use ap_gdt::edits::{AssetConflict, AssetEdit};
use ap_gdt::encoding::GdtEncoding;
use ap_gdt::splice::SpliceResult;

use crate::backup::BackupStore;
use crate::guard::{WriteGuard, WriteOutsideRoot};
use crate::stamp::GdtStamp;
use crate::text::file_name;
use crate::wait::{ThreadWaiter, Waiter};

/// The suffix of the staged file beside each GDT (`zm_weapons.gdt.apex-tmp`), and of a `.gdtx` moved aside while it
/// is removed.
pub const TEMP_SUFFIX: &str = ".apex-tmp";

/// How long a swap keeps retrying by default.
pub const DEFAULT_SWAP_RETRY_BUDGET: Duration = Duration::from_secs(1);

/// The first wait between swap attempts; each wait doubles, up to [`SWAP_MAX_WAIT`].
pub const SWAP_FIRST_WAIT: Duration = Duration::from_millis(25);

/// The longest wait between swap attempts.
pub const SWAP_MAX_WAIT: Duration = Duration::from_millis(200);

/// One GDT to save: where it is, what Apex last read there, and the edits. The planner builds these from the
/// session's asset model.
#[derive(Clone, Debug, Default)]
pub struct SaveRequest {
    /// The file's full path.
    pub path: PathBuf,
    /// The file as Apex last read or wrote it; `None` for a GDT the session created (the file must not exist yet).
    pub expected: Option<GdtStamp>,
    /// The asset edits to splice in.
    pub edits: Vec<AssetEdit>,
    /// Restoring a backup: the whole new content, instead of edits.
    pub replacement: Option<Vec<u8>>,
    /// A `.gdtx`: its blocks are told apart by asset and extension id, and when the edits leave it with no blocks the
    /// file is removed (after a backup) instead of kept as an empty shell.
    pub sidecar: bool,
}

impl SaveRequest {
    /// A file the session created: there is no stamp to expect.
    #[must_use]
    pub fn is_new_file(&self) -> bool {
        self.expected.is_none()
    }

    /// How messages name the file (`zm_weapons.gdt`).
    #[must_use]
    pub fn display_name(&self) -> String {
        file_name(&self.path)
    }

    /// `<path>.apex-tmp`.
    #[must_use]
    pub fn temp_path(&self) -> PathBuf {
        temp_path(&self.path)
    }
}

/// `<path>.apex-tmp`.
#[must_use]
pub fn temp_path(path: &Path) -> PathBuf {
    let mut temp = path.as_os_str().to_owned();
    temp.push(TEMP_SUFFIX);
    PathBuf::from(temp)
}

/// What happened to one file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SaveStatus {
    /// Still in progress (left only when the save stopped early).
    Pending,
    /// Written and verified.
    Saved,
    /// The edits leave the file as it is; nothing was written.
    Unchanged,
    /// The file changed on disk since Apex read it (or a new GDT's file exists). Nothing written.
    Conflict,
    /// Another program has the file open for writing. Nothing written.
    Locked,
    /// The file is read-only. Nothing written.
    ReadOnly,
    /// An edit can't be written (a value a GDT can't hold, …). Nothing written.
    Invalid,
    /// Something went wrong; see the message. Whether the file was replaced is in [`FileResult::replaced`].
    Failed,
    /// Not attempted because another file in the same save couldn't be saved.
    NotWritten,
}

/// One file's outcome, in the order of the requests.
#[derive(Clone, Debug)]
pub struct FileResult {
    /// The request's path.
    pub path: PathBuf,
    /// What happened.
    pub status: SaveStatus,
    /// One plain sentence for the user.
    pub message: String,
    /// Technical detail for a tooltip or log.
    pub detail: Option<String>,
    /// The file after the save (Saved), or as it is on disk now (Conflict), for the next save to expect.
    pub stamp: Option<GdtStamp>,
    /// Where the version from before this save was kept.
    pub backup_path: Option<PathBuf>,
    /// True once the file on disk was replaced (even if the check after it then failed).
    pub replaced: bool,
    /// A sidecar left with no blocks was removed from disk (Saved, with no stamp: there is no file now).
    pub removed: bool,
    /// A conflict because the file changed on disk since Apex read it.
    pub changed_on_disk: bool,
    /// The assets whose edits overlap changes on disk.
    pub conflicts: Vec<AssetConflict>,
    /// Edits that can't be written, in the words the save shows.
    pub problems: Vec<String>,
    /// The splice that was written (layout and where each asset landed), for rebinding the session to the new file.
    pub splice: Option<SpliceResult>,
}

impl FileResult {
    fn new(path: &Path) -> Self {
        Self {
            path: path.to_path_buf(),
            status: SaveStatus::Pending,
            message: String::new(),
            detail: None,
            stamp: None,
            backup_path: None,
            replaced: false,
            removed: false,
            changed_on_disk: false,
            conflicts: Vec::new(),
            problems: Vec::new(),
            splice: None,
        }
    }

    /// Saved or Unchanged.
    #[must_use]
    pub fn succeeded(&self) -> bool {
        matches!(self.status, SaveStatus::Saved | SaveStatus::Unchanged)
    }
}

/// Every file's outcome, in the order of the requests.
#[derive(Clone, Debug, Default)]
pub struct SaveResult {
    pub files: Vec<FileResult>,
}

impl SaveResult {
    /// Every file Saved or Unchanged.
    #[must_use]
    pub fn all_succeeded(&self) -> bool {
        self.files.iter().all(FileResult::succeeded)
    }

    /// The files that were written.
    pub fn saved(&self) -> impl Iterator<Item = &FileResult> {
        self.files.iter().filter(|f| f.status == SaveStatus::Saved)
    }
}

/// A test hook stopped the save, as if the process had died at that point.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
#[error("The save was interrupted.")]
pub struct Interrupted;

/// Why a save stopped without a result. Either way, locks are released and nothing is cleaned up.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum SaveError {
    /// A path the save would write is outside `APEX_WRITE_ROOT`. Checked for every request before anything is
    /// written.
    #[error(transparent)]
    Guard(#[from] WriteOutsideRoot),
    /// A hook returned [`Interrupted`].
    #[error(transparent)]
    Interrupted(#[from] Interrupted),
}

/// A hook at one point of the save sequence, given the request's path. Returning [`Interrupted`] behaves like the
/// process dying there: the save returns [`SaveError::Interrupted`], locks are released, nothing is cleaned up.
pub type SaveHook = Box<dyn Fn(&Path) -> Result<(), Interrupted> + Send + Sync>;

/// Test seams in the save sequence, run on the saving thread.
#[derive(Default)]
pub struct SaveHooks {
    /// After every file's preflight, before any lock (once per file, failed ones included).
    pub after_preflight: Option<SaveHook>,
    /// After a file is staged (backup and temp file written), right before its swap.
    pub before_swap: Option<SaveHook>,
    /// Right after a file's swap, before its verification.
    pub after_swap: Option<SaveHook>,
    /// Stands in for `ReplaceFileW` (target, staged file), to reproduce failures a temp folder can't, such as 1176.
    pub replace_file: Option<ReplaceSeam>,
}

/// A stand-in for `winx::files::replace_file(target, replacement)`.
pub type ReplaceSeam = Box<dyn Fn(&Path, &Path) -> std::io::Result<()> + Send + Sync>;

/// The save service: where backups go, the code page edits are written in, and how swaps wait.
pub struct GdtSaveService {
    backups: BackupStore,
    enc: GdtEncoding,
    waiter: Box<dyn Waiter>,
    /// Test seams.
    pub hooks: SaveHooks,
    /// How long a swap keeps retrying while another program (antivirus, indexer) briefly holds the file.
    pub swap_retry_budget: Duration,
    /// Tests: run the whole sequence (stage, swap, verify) even when the edits leave the bytes as they are.
    pub write_even_if_unchanged: bool,
}

impl std::fmt::Debug for GdtSaveService {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("GdtSaveService")
            .field("backups", &self.backups)
            .field("enc", &self.enc)
            .field("swap_retry_budget", &self.swap_retry_budget)
            .field("write_even_if_unchanged", &self.write_even_if_unchanged)
            .finish_non_exhaustive()
    }
}

/// One file's state through the sequence.
struct FileWork<'r> {
    request: &'r SaveRequest,
    result: FileResult,
    /// The stamp read in the preflight.
    seen: Option<GdtStamp>,
    /// The handle that keeps writers out from the lock step to the swap.
    lock: Option<File>,
    /// The bytes read under the lock (a new file: `EMPTY_FILE`).
    original: Vec<u8>,
    /// The bytes to write.
    output: Vec<u8>,
    /// A sidecar the edits leave empty: removed rather than written.
    remove: bool,
    temp: PathBuf,
}

impl GdtSaveService {
    /// A service backing up into `backups` (whose write guard every write passes) and writing text in `enc`, waiting
    /// on the real clock.
    #[must_use]
    pub fn new(backups: BackupStore, enc: GdtEncoding) -> Self {
        Self {
            backups,
            enc,
            waiter: Box::new(ThreadWaiter),
            hooks: SaveHooks::default(),
            swap_retry_budget: DEFAULT_SWAP_RETRY_BUDGET,
            write_even_if_unchanged: false,
        }
    }

    /// The same service waiting on `waiter` (tests: a virtual clock).
    #[must_use]
    pub fn with_waiter(mut self, waiter: impl Waiter + 'static) -> Self {
        self.waiter = Box::new(waiter);
        self
    }

    /// Where backups go.
    #[must_use]
    pub fn backups(&self) -> &BackupStore {
        &self.backups
    }

    fn guard(&self) -> &WriteGuard {
        self.backups.guard()
    }

    /// Saves every request, as the module docs lay out. The result lists the files in request order.
    ///
    /// # Errors
    /// [`SaveError::Guard`] when a path a request would write is outside `APEX_WRITE_ROOT` (checked before anything
    /// is touched); [`SaveError::Interrupted`] when a hook stopped the save. Every other failure is a file's status.
    pub fn save(&self, requests: &[SaveRequest]) -> Result<SaveResult, SaveError> {
        for r in requests {
            self.guard().check(&r.path)?;
            self.guard().check(&r.temp_path())?;
            self.guard().check(&self.backups.folder_for(&r.path).join("x"))?;
        }
        let mut files: Vec<FileWork<'_>> = requests
            .iter()
            .map(|request| FileWork {
                request,
                result: FileResult::new(&request.path),
                seen: None,
                lock: None,
                original: Vec::new(),
                output: Vec::new(),
                remove: false,
                temp: request.temp_path(),
            })
            .collect();
        // Locks are released when `files` drops, whichever way this returns.
        self.run(&mut files)?;
        Ok(SaveResult { files: files.into_iter().map(|f| f.result).collect() })
    }

    fn run(&self, files: &mut [FileWork<'_>]) -> Result<(), SaveError> {
        for f in files.iter_mut() {
            self.preflight(f);
        }
        for f in files.iter() {
            hook(self.hooks.after_preflight.as_ref(), &f.request.path)?;
        }
        if abandon(files) {
            return Ok(());
        }

        for f in files.iter_mut() {
            if !steps::lock(f) {
                break;
            }
        }
        if abandon(files) {
            return Ok(());
        }

        for f in files.iter_mut() {
            self.re_check_under_lock(f);
        }
        if abandon(files) {
            return Ok(());
        }

        for f in files.iter_mut() {
            self.build(f);
        }
        if abandon(files) {
            return Ok(());
        }

        let to_write: Vec<usize> =
            (0..files.len()).filter(|&i| files[i].result.status != SaveStatus::Unchanged).collect();
        for &i in &to_write {
            if self.stage(&mut files[i])? {
                continue;
            }
            for &j in &to_write {
                self.delete_temp(&files[j])?;
            }
            abandon(files);
            return Ok(());
        }

        self.swap_all(files, &to_write)
    }

    /// Steps 6 and 7 for each staged file in order, stopping at the first that doesn't end up saved.
    fn swap_all(&self, files: &mut [FileWork<'_>], to_write: &[usize]) -> Result<(), SaveError> {
        for (k, &i) in to_write.iter().enumerate() {
            hook(self.hooks.before_swap.as_ref(), &files[i].request.path)?;
            let swapped = self.swap(&mut files[i])?;
            if swapped {
                hook(self.hooks.after_swap.as_ref(), &files[i].request.path)?;
                self.verify_after_swap(&mut files[i])?;
            }
            // A file that didn't end up as staged stops the rest: requests come in an order (extension data before its
            // GDT) that a later file must not get ahead of.
            if swapped && files[i].result.status == SaveStatus::Saved {
                continue;
            }
            let failed = files[i].request.display_name();
            for &j in &to_write[k + 1..] {
                self.delete_temp(&files[j])?;
                let g = &mut files[j];
                g.result.status = SaveStatus::NotWritten;
                g.result.message = format!("{} wasn't saved because {failed} couldn't be.", g.request.display_name());
            }
            break;
        }
        Ok(())
    }
}

fn hook(hook: Option<&SaveHook>, path: &Path) -> Result<(), Interrupted> {
    hook.map_or(Ok(()), |h| h(path))
}

/// When any file failed so far, every other file is marked not written (Unchanged ones too, as C# does) and every
/// lock is released; returns whether to stop.
fn abandon(files: &mut [FileWork<'_>]) -> bool {
    let is_open = |s: SaveStatus| matches!(s, SaveStatus::Pending | SaveStatus::Unchanged | SaveStatus::NotWritten);
    let Some(failed) = files.iter().find(|f| !is_open(f.result.status)).map(|f| f.request.display_name()) else {
        return false;
    };
    for f in files.iter_mut() {
        f.lock = None;
        if is_open(f.result.status) {
            f.result.status = SaveStatus::NotWritten;
            f.result.message = format!("{} wasn't saved because {failed} couldn't be.", f.request.display_name());
        }
    }
    true
}

fn fail(r: &mut FileResult, message: String, detail: Option<String>) {
    r.status = SaveStatus::Failed;
    r.message = message;
    r.detail = detail;
}

/// A removal of an empty sidecar killed after moving the file aside and before deleting it leaves only
/// `x.gdtx.apex-tmp`. The save never committed, so the session journal still holds the edits that emptied it: the
/// file goes back where it was (renamed, never overwriting) and they apply again on top. With both files there, the
/// `.gdtx` is the one Apex reads and the next save deletes the temp file. Call it when loading a sidecar. Returns
/// whether the file was put back; any failure (the guard included) leaves things as they are and returns false.
#[must_use]
pub fn recover_removed_sidecar(path: &Path, guard: &WriteGuard) -> bool {
    let temp = temp_path(path);
    if path.is_file() || !temp.is_file() {
        return false;
    }
    if guard.check(path).is_err() {
        return false;
    }
    winx::files::move_file(&temp, path).is_ok()
}
