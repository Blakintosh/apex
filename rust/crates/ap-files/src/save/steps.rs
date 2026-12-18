//! The steps of one file's save, in order. Each records its outcome in the file's result; only a write-guard refusal
//! (and, in [`GdtSaveService::swap_all`], a hook) stops the whole save.

use std::fs::{self, File, OpenOptions};
use std::io::{self, Write as _};
use std::os::windows::fs::OpenOptionsExt as _;
use std::time::SystemTime;

use ap_gdt::splice::{self, EMPTY_FILE};

use super::{FileWork, GdtSaveService, SaveError, SaveStatus, fail};
use crate::backup::StoreError;
use crate::stamp::{GdtStamp, SEQUENTIAL_SCAN, SHARE_READ, read_all};

/// `ERROR_ACCESS_DENIED`: .NET's `UnauthorizedAccessException`.
const ERROR_ACCESS_DENIED: i32 = 5;
/// `ERROR_SHARING_VIOLATION`.
const ERROR_SHARING_VIOLATION: i32 = 32;
/// `ERROR_LOCK_VIOLATION`.
const ERROR_LOCK_VIOLATION: i32 = 33;

fn detail(e: &impl std::fmt::Display) -> Option<String> {
    Some(e.to_string())
}

impl GdtSaveService {
    /// Step 1, no lock yet: the file must be as Apex last read it, writable, and (a new GDT) not there yet.
    pub(super) fn preflight(&self, f: &mut FileWork<'_>) {
        let name = f.request.display_name();
        let path = &f.request.path;
        let Some(expected) = f.request.expected else {
            if path.is_file() {
                let r = &mut f.result;
                r.status = SaveStatus::Conflict;
                let what = if f.request.sidecar { "extension data" } else { "GDT" };
                r.message = format!("{name} already exists on disk, so Apex didn't overwrite it with the new {what}.");
                // Extension data another program wrote meanwhile can be read in and merged, as for a changed file.
                r.changed_on_disk = f.request.sidecar;
            }
            return;
        };
        if !path.is_file() {
            let r = &mut f.result;
            r.status = SaveStatus::Conflict;
            r.changed_on_disk = true;
            r.message = format!("{name} was deleted or moved since Apex read it.");
            return;
        }
        let read_only = match fs::symlink_metadata(path) {
            Ok(meta) => meta.permissions().readonly(),
            Err(e) => return fail(&mut f.result, format!("Apex couldn't read {name}."), detail(&e)),
        };
        if read_only {
            let r = &mut f.result;
            r.status = SaveStatus::ReadOnly;
            r.message = format!("{name} is read-only. Clear its read-only attribute (or check it out) and save again.");
            return;
        }
        match GdtStamp::read(path) {
            Ok((seen, bytes)) => {
                f.seen = Some(seen);
                if !seen.same_content(&expected) {
                    self.mark_changed(f, &bytes, seen);
                }
            }
            Err(e) => fail(&mut f.result, format!("Apex couldn't read {name}."), detail(&e)),
        }
    }

    /// Step 3: read through the locked handle, for the bytes the splice builds on and proof that nothing changed since
    /// the preflight.
    pub(super) fn re_check_under_lock(&self, f: &mut FileWork<'_>) {
        if f.request.is_new_file() {
            f.original = EMPTY_FILE.to_vec();
            return;
        }
        let (Some(lock), Some(seen), Some(expected)) = (&f.lock, f.seen, f.request.expected) else {
            // Unreachable: a file that isn't new got here locked and stamped. Treat it as a read failure, never a
            // write.
            let message = format!("Apex couldn't read {}.", f.request.display_name());
            return fail(&mut f.result, message, None);
        };
        match read_locked(lock) {
            Ok((now, bytes)) => {
                if !now.same_content(&seen) || !now.same_content(&expected) {
                    self.mark_changed(f, &bytes, now);
                    return;
                }
                f.original = bytes;
            }
            Err(e) => fail(&mut f.result, format!("Apex couldn't read {}.", f.request.display_name()), detail(&e)),
        }
    }

    /// Step 4: splice the edits into the bytes read under the lock.
    pub(super) fn build(&self, f: &mut FileWork<'_>) {
        let name = f.request.display_name();
        let is_new = f.request.is_new_file();
        if let Some(replacement) = &f.request.replacement {
            f.output.clone_from(replacement);
            if !is_new && !self.write_even_if_unchanged && *replacement == f.original {
                f.result.status = SaveStatus::Unchanged;
            }
            return;
        }
        let spliced = match splice::splice(&f.original, &f.request.edits, f.request.sidecar, self.enc) {
            Ok(spliced) => spliced,
            Err(e) => {
                let message =
                    format!("Apex stopped saving {name}: its check of the new file failed. Nothing was written.");
                return fail(&mut f.result, message, detail(&e));
            }
        };
        let r = &mut f.result;
        if !spliced.problems.is_empty() {
            r.status = SaveStatus::Invalid;
            r.problems.extend(spliced.problems.iter().map(ToString::to_string));
            r.message.clone_from(&r.problems[0]);
            r.splice = Some(spliced);
            return;
        }
        if !spliced.conflicts.is_empty() {
            r.status = SaveStatus::Conflict;
            r.conflicts.extend(spliced.conflicts.iter().cloned());
            r.message = format!("{name} has changes on disk that overlap yours.");
            r.splice = Some(spliced);
            return;
        }
        let Some(bytes) = spliced.bytes.clone() else {
            // The splice always returns bytes when it has no conflicts or problems; anything else is a bug: write
            // nothing.
            let message = format!("Apex stopped saving {name}: its check of the new file failed. Nothing was written.");
            return fail(r, message, Some("The splice returned no file.".to_owned()));
        };
        let no_assets = spliced.layout.as_ref().is_some_and(|l| l.assets.is_empty());
        let changed = spliced.changed;
        r.splice = Some(spliced);
        f.output = bytes;
        if f.request.sidecar && no_assets && splice::is_empty_shell(&f.output) {
            // No extension data left: no file, rather than an empty one. A new one is simply never created.
            if is_new {
                r.status = SaveStatus::Unchanged;
            } else {
                f.remove = true;
            }
            return;
        }
        if !changed && !is_new && !self.write_even_if_unchanged {
            r.status = SaveStatus::Unchanged;
            r.stamp = f.seen;
        }
    }

    /// Step 5: back up the original, then write the new bytes to a temp file beside it, flushed and read back (a
    /// sidecar being removed: the backup only). Returns whether the file is staged.
    pub(super) fn stage(&self, f: &mut FileWork<'_>) -> Result<bool, SaveError> {
        let name = f.request.display_name();
        match self.stage_inner(f) {
            Ok(true) => Ok(true),
            Ok(false) => {
                let message = format!(
                    "Apex stopped saving {name}: the temporary copy didn't read back the same. Nothing was written."
                );
                fail(&mut f.result, message, None);
                Ok(false)
            }
            Err(StageError::Guard(e)) => Err(SaveError::Guard(e)),
            Err(StageError::Io(e)) => {
                let message =
                    format!("Apex couldn't prepare {name} for saving (disk full or no access?). Nothing was written.");
                fail(&mut f.result, message, detail(&e));
                Ok(false)
            }
        }
    }

    fn stage_inner(&self, f: &mut FileWork<'_>) -> Result<bool, StageError> {
        // A crash between stage and swap leaves one; the original was never touched.
        self.delete_temp(f)?;
        let path = &f.request.path;
        if f.request.is_new_file() {
            let dir = path.parent().unwrap_or(path);
            self.guard().check(&dir.join("x"))?;
            fs::create_dir_all(dir)?;
        } else {
            match self.backups.store(path, &f.original, SystemTime::now()) {
                Ok(backup) => f.result.backup_path = Some(backup),
                Err(StoreError::Guard(e)) => return Err(StageError::Guard(e)),
                Err(StoreError::Io(e)) => return Err(StageError::Io(e)),
            }
        }
        if f.remove {
            return Ok(true);
        }

        self.guard().check(&f.temp)?;
        let mut temp = OpenOptions::new().write(true).create_new(true).share_mode(0).open(&f.temp)?;
        temp.write_all(&f.output)?;
        temp.sync_all()?;
        drop(temp);
        let back = read_all(&OpenOptions::new().read(true).share_mode(SHARE_READ).open(&f.temp)?)?;
        Ok(back == f.output)
    }

    /// Step 6: release the lock and atomically replace the file with the staged one, retrying briefly. Returns
    /// whether the file on disk was replaced (or, removing, moved aside).
    pub(super) fn swap(&self, f: &mut FileWork<'_>) -> Result<bool, SaveError> {
        f.lock = None;
        let path = &f.request.path;
        self.guard().check(path)?;
        let deadline = self.waiter.now() + self.swap_retry_budget;
        let mut wait = super::SWAP_FIRST_WAIT;
        loop {
            // Removing: the file is moved aside (atomic, like a replace) and only deleted once the check after the
            // swap proves it is what Apex read.
            let attempt = if f.remove {
                winx::files::move_file(path, &f.temp)
            } else if f.request.is_new_file() {
                winx::files::move_file(&f.temp, path)
            } else {
                match &self.hooks.replace_file {
                    Some(seam) => seam(path, &f.temp),
                    None => winx::files::replace_file(path, &f.temp),
                }
            };
            let err = match attempt {
                Ok(()) => {
                    f.result.replaced = true;
                    return Ok(true);
                }
                Err(err) => err,
            };
            let name = f.request.display_name();
            // ReplaceFileW 1176/1177 (with no backup name, as here): Windows moved the original away but couldn't move
            // the staged file into its place, so nothing is at `path` now. Put the staged file there; it is the
            // version being saved. C# deleted the staged file and reported "unchanged", leaving the user's GDT only in
            // the backup (fixed: see AP-SAVE decisions in docs/rust/parity.md).
            if !f.remove && !f.request.is_new_file() && moved_original_away(&err) && !path.exists() {
                if winx::files::move_file(&f.temp, path).is_ok() {
                    f.result.replaced = true;
                    return Ok(true);
                }
                if self.waiter.now() >= deadline {
                    let r = &mut f.result;
                    r.status = SaveStatus::Failed;
                    r.message = format!(
                        "Apex couldn't finish replacing {name}: Windows moved the old version away but couldn't put the new one in its place. Your saved version is {}, and the previous version is kept as a backup.",
                        f.temp.display()
                    );
                    r.detail = r.backup_path.as_ref().map(|p| p.to_string_lossy().into_owned());
                    return Ok(false);
                }
                self.waiter.wait(wait);
                wait = (wait * 2).min(super::SWAP_MAX_WAIT);
                continue;
            }
            if f.remove && !path.is_file() {
                let r = &mut f.result;
                r.status = SaveStatus::Conflict;
                r.changed_on_disk = true;
                r.message = format!("{name} was deleted or moved while Apex was saving.");
                return Ok(false);
            }
            if f.request.is_new_file() && path.is_file() {
                self.delete_temp(f)?;
                let r = &mut f.result;
                r.status = SaveStatus::Conflict;
                r.changed_on_disk = f.request.sidecar;
                r.message = format!("{name} appeared on disk while Apex was saving, so Apex didn't overwrite it.");
                return Ok(false);
            }
            if self.waiter.now() >= deadline {
                // Never delete the staged file while nothing is at the target: it may be the only current copy.
                if !f.request.is_new_file() && !f.remove && !path.exists() {
                    let r = &mut f.result;
                    r.status = SaveStatus::Failed;
                    r.message = format!(
                        "Apex couldn't replace {name}, and it is no longer on disk. Your saved version is {}, and the previous version is kept as a backup.",
                        f.temp.display()
                    );
                    r.detail = detail(&err);
                    return Ok(false);
                }
                self.delete_temp(f)?;
                let r = &mut f.result;
                r.status = SaveStatus::Locked;
                r.message = format!(
                    "{name} is in use by another program, so Apex couldn't replace it. The file is unchanged; save again in a moment."
                );
                r.detail = detail(&err);
                return Ok(false);
            }
            self.waiter.wait(wait);
            wait = (wait * 2).min(super::SWAP_MAX_WAIT);
        }
    }

    /// Step 7: the file on disk must now be exactly what was staged; if not, something wrote in the swap window.
    /// Nothing is restored: the user's changes are still in Apex and the previous version is in the backup.
    pub(super) fn verify_after_swap(&self, f: &mut FileWork<'_>) -> Result<(), SaveError> {
        if f.remove {
            return self.verify_removed(f);
        }
        let name = f.request.display_name();
        let r = &mut f.result;
        match GdtStamp::read(&f.request.path) {
            Ok((stamp, bytes)) if bytes != f.output => {
                r.status = SaveStatus::Failed;
                r.stamp = Some(stamp);
                r.message = format!(
                    "{name} was changed by another program just as Apex saved it. Your changes are still in Apex, and the previous version is kept as a backup."
                );
                r.detail = r.backup_path.as_ref().map(|p| p.to_string_lossy().into_owned());
            }
            Ok((stamp, _)) => {
                r.stamp = Some(stamp);
                r.status = SaveStatus::Saved;
                r.message = format!("Saved {name}.");
            }
            Err(e) => fail(r, format!("Apex saved {name} but couldn't read it back to check it."), detail(&e)),
        }
        Ok(())
    }

    /// Step 7, removing: the file moved aside must be exactly what Apex read under the lock before it is deleted. If
    /// another program wrote it in the swap window, its version goes back where it was; nothing it wrote is deleted.
    fn verify_removed(&self, f: &mut FileWork<'_>) -> Result<(), SaveError> {
        let name = f.request.display_name();
        self.guard().check(&f.temp)?;
        if let Err(e) = verify_removed_inner(f) {
            let message =
                format!("Apex removed {name} but couldn't check it. The previous version is kept as a backup.");
            fail(&mut f.result, message, detail(&e));
        }
        Ok(())
    }

    /// Step 3, the conflict half: the file isn't what Apex read, so it is a conflict. When the edits can be laid over
    /// what is there now, the conflicts list says which assets overlap (possibly none), so the caller can show them
    /// and save again against [`super::FileResult::stamp`].
    pub(super) fn mark_changed(&self, f: &mut FileWork<'_>, bytes: &[u8], now: GdtStamp) {
        let r = &mut f.result;
        r.status = SaveStatus::Conflict;
        r.changed_on_disk = true;
        r.stamp = Some(now);
        r.message = format!("{} changed on disk since Apex read it.", f.request.display_name());
        if f.request.replacement.is_some() {
            return;
        }
        match splice::splice(bytes, &f.request.edits, f.request.sidecar, self.enc) {
            Ok(probe) => {
                r.conflicts.extend(probe.conflicts);
                r.problems.extend(probe.problems.iter().map(ToString::to_string));
            }
            Err(e) => r.problems.push(e.to_string()),
        }
    }

    /// Deletes a file's `.apex-tmp` if there is one. A delete that fails leaves it for the next save of this file,
    /// which deletes it before staging.
    pub(super) fn delete_temp(&self, f: &FileWork<'_>) -> Result<(), crate::guard::WriteOutsideRoot> {
        if f.temp.is_file() {
            self.guard().check(&f.temp)?;
            let _left = fs::remove_file(&f.temp);
        }
        Ok(())
    }
}

/// The body of [`GdtSaveService::verify_removed`]; an error is "couldn't check it".
fn verify_removed_inner(f: &mut FileWork<'_>) -> io::Result<()> {
    let name = f.request.display_name();
    let path = &f.request.path;
    let aside = read_all(&OpenOptions::new().read(true).share_mode(SHARE_READ).open(&f.temp)?)?;
    let r = &mut f.result;
    if aside != f.original {
        r.status = SaveStatus::Failed;
        // As C#: a failure to read the stamp after putting it back reads as a failure to put it back.
        let put_back = winx::files::move_file(&f.temp, path).and_then(|()| {
            r.replaced = false;
            GdtStamp::read(path)
        });
        match put_back {
            Ok((stamp, _)) => {
                r.stamp = Some(stamp);
                r.message = format!(
                    "{name} was changed by another program just as Apex removed it, so Apex put it back. Your changes are still in Apex."
                );
            }
            Err(_) => {
                let temp_name = crate::text::file_name(&f.temp);
                r.message = format!(
                    "{name} was changed by another program just as Apex removed it, and Apex couldn't put it back: that version is in {temp_name} beside it. Your changes are still in Apex."
                );
            }
        }
        r.detail = r.backup_path.as_ref().map(|p| p.to_string_lossy().into_owned());
        return Ok(());
    }
    // `File.Delete` doesn't fail on a file that is already gone.
    match fs::remove_file(&f.temp) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e),
        _ => {}
    }
    if path.is_file() {
        r.status = SaveStatus::Failed;
        r.stamp = Some(GdtStamp::read(path)?.0);
        r.message = format!(
            "Another program wrote {name} just as Apex removed it. Your changes are still in Apex, and the previous version is kept as a backup."
        );
        r.detail = r.backup_path.as_ref().map(|p| p.to_string_lossy().into_owned());
        return Ok(());
    }
    r.removed = true;
    r.status = SaveStatus::Saved;
    r.message = format!("Removed {name}: it has no extension data left.");
    Ok(())
}

/// Step 2: nobody else may write while Apex builds, so open with read sharing only (a writer already there means a
/// sharing violation). Returns whether the file is locked (a new file has nothing to lock).
pub(super) fn lock(f: &mut FileWork<'_>) -> bool {
    if f.request.is_new_file() {
        return true;
    }
    let name = f.request.display_name();
    let opened =
        OpenOptions::new().read(true).share_mode(SHARE_READ).custom_flags(SEQUENTIAL_SCAN).open(&f.request.path);
    let e = match opened {
        Ok(file) => {
            f.lock = Some(file);
            return true;
        }
        Err(e) => e,
    };
    let r = &mut f.result;
    match e.raw_os_error() {
        Some(ERROR_SHARING_VIOLATION | ERROR_LOCK_VIOLATION) => {
            r.status = SaveStatus::Locked;
            r.message = format!(
                "{name} is open in another program. Close it there (or wait for the build to finish) and save again."
            );
            r.detail = detail(&e);
        }
        Some(ERROR_ACCESS_DENIED) => {
            r.status = SaveStatus::ReadOnly;
            r.message = format!("Windows doesn't allow Apex to open {name}.");
            r.detail = detail(&e);
        }
        _ => fail(r, format!("Apex couldn't open {name}."), detail(&e)),
    }
    false
}

fn read_locked(lock: &File) -> io::Result<(GdtStamp, Vec<u8>)> {
    let bytes = read_all(lock)?;
    let stamp = GdtStamp::of(&bytes, lock.metadata()?.modified()?);
    Ok((stamp, bytes))
}

/// A stage failure: the guard stops the save, the disk fails the file.
enum StageError {
    Guard(crate::guard::WriteOutsideRoot),
    Io(io::Error),
}

impl From<crate::guard::WriteOutsideRoot> for StageError {
    fn from(e: crate::guard::WriteOutsideRoot) -> Self {
        Self::Guard(e)
    }
}

impl From<io::Error> for StageError {
    fn from(e: io::Error) -> Self {
        Self::Io(e)
    }
}

/// `ReplaceFileW` failed after moving the original out of the way (ERROR_UNABLE_TO_MOVE_REPLACEMENT and _2).
fn moved_original_away(err: &std::io::Error) -> bool {
    matches!(err.raw_os_error(), Some(1176 | 1177))
}
