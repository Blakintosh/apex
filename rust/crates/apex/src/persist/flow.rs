//! The decisions behind the save, session and close handlers, as plain functions over the store, the journal and
//! text, so they are tested without a window (AP-SAVE-01/03/19/21/28, AP-SESS-05/08/12/13). The GPUI handlers in
//! [`super::save`], [`super::session`], [`super::conflicts`] and [`super::Persist::may_close`] call these and do the
//! windowing.

use ap_files::session::{COMPACT_ABOVE, JournalEntry, JournalTab, SessionJournal};
use ap_gdt::edits::AssetConflictKind;
use ap_model::plan::{EditTag, SavePlan};
use ap_model::record::{GdtId, RecordId};
use ap_model::store::AssetStore;

use super::BenchState;
use super::journal_map::{self, Journaled};
use super::save_text::{ConflictItem, SAMPLE_DATA};

// ── Ctrl+S (AP-SAVE-01, AP-SAVE-03) ─────────────────────────────────────────────────────────────────────────────

/// Whether a save may begin once typing is committed: sample data has no GDT files to write.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SaveStart {
    Go,
    /// Refused with this status line.
    Sample(&'static str),
    /// No folder to keep backups in.
    NoBackups,
}

pub fn save_start(has_root: bool, has_service: bool) -> SaveStart {
    if !has_root {
        SaveStart::Sample(SAMPLE_DATA)
    } else if !has_service {
        SaveStart::NoBackups
    } else {
        SaveStart::Go
    }
}

/// Ctrl+S, the title bar's Save and Retry do nothing while a save, restore or conflict reload runs, or while typing is
/// still being committed.
pub fn save_may_begin(busy: bool, committing: bool) -> bool {
    !(busy || committing)
}

/// What Retry says when a save is already running (or typing is being committed, [`save_may_begin`]): the banner
/// stays, so it can be pressed once that save is done.
pub const RETRY_WAITS: &str = "A save is already running. Retry when it finishes; your changes are still here.";

/// Whether a save's outcome makes earlier Retry banners moot: everything planned was written (or nothing was left).
pub fn clears_retry(alert: bool, conflicts: bool) -> bool {
    !alert && !conflicts
}

/// What a plan says to do.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PlanVerdict {
    /// The first problem is the banner's text, all of them its detail; nothing is written.
    Problem { text: String, detail: String },
    /// "Nothing to save: the GDTs already hold every change."
    Nothing,
    Write,
}

pub fn plan_verdict(plan: &SavePlan) -> PlanVerdict {
    if let Some(first) = plan.problems.first() {
        PlanVerdict::Problem { text: first.clone(), detail: plan.problems.join("\n") }
    } else if plan.is_empty() {
        PlanVerdict::Nothing
    } else {
        PlanVerdict::Write
    }
}

// ── Restore previous version (AP-SAVE-19) ───────────────────────────────────────────────────────────────────────

/// Whether `gdt` has changes a restore would silently drop: an asset with edits, one renamed from what the file
/// holds, or a structural op that touches it.
pub fn gdt_has_unsaved(store: &AssetStore, gdt: GdtId) -> bool {
    let g = store.gdt(gdt);
    g.assets().iter().any(|&a| {
        let r = store.record(a);
        r.has_session_edits() || r.disk().is_none_or(|d| d.name != r.name())
    }) || journal_map::ops_touch_gdt(store, g.name())
}

pub fn restore_unsaved_text(file: &str) -> String {
    format!("{file} has unsaved changes. Save or discard them before restoring its previous version.")
}

pub fn restore_no_backup_text(file: &str) -> String {
    format!("There is no earlier version of {file} to go back to: Apex keeps one each time it saves the file.")
}

pub fn restore_failed_text(file: &str) -> String {
    format!("Apex couldn't restore {file}.")
}

pub fn restored_status(file: &str, when: &str) -> String {
    format!("Restored {file} to how it was before the save at {when}. The version it replaced is backed up too.")
}

// ── The conflict dialog's choices (AP-SAVE-21) ──────────────────────────────────────────────────────────────────

/// What the dialog's choices come to: which edits to keep (the save runs again without checking them), which assets
/// took the file's version, which deletes were undone, and which records must take the file's values once the files
/// are re-read.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Choices {
    pub keep: Vec<EditTag>,
    pub took: Vec<String>,
    pub undeleted: Vec<String>,
    pub take_file: Vec<RecordId>,
}

/// Applies what needs no re-read: Keep mine on an asset the file lost forgets its disk copy (it is written back as
/// new); Take the file's on a delete undoes the delete.
pub fn apply_choices(store: &mut AssetStore, items: &[ConflictItem]) -> Choices {
    let mut c = Choices::default();
    for item in items {
        let Some(tag) = item.tag else { continue };
        if item.keep_mine {
            c.keep.push(tag);
            if item.kind == AssetConflictKind::MissingOnDisk
                && let EditTag::Record(id) = tag
            {
                store.forget_disk(id);
            }
        } else if item.kind == AssetConflictKind::ChangedBeforeDelete {
            if let EditTag::Record(id) = tag
                && store.undo_delete(id)
            {
                c.undeleted.push(item.asset.clone());
            }
        } else {
            c.took.push(item.asset.clone());
            if item.kind == AssetConflictKind::ValuesChanged
                && let EditTag::Record(id) = tag
            {
                c.take_file.push(id);
            }
        }
    }
    c
}

// ── The journal (AP-SAVE-28, AP-SESS-05, AP-SESS-08) ───────────────────────────────────────────────────────────

/// One burst: the first change starts the 250 ms wait, later changes join it (the timer isn't restarted).
#[derive(Default, Debug)]
pub struct FlushTimer {
    waiting: bool,
}

impl FlushTimer {
    /// True when the caller should start the wait.
    pub fn request(&mut self) -> bool {
        !std::mem::replace(&mut self.waiting, true)
    }

    pub fn fired(&mut self) {
        self.waiting = false;
    }
}

/// What a flush did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Flush {
    Nothing,
    Appended,
    /// The journal was rewritten as the session stands: an op was taken back, or it passed the size limit.
    Rewritten,
}

/// The journal as the session stands, replacing what it holds.
pub fn rewrite(
    journal: &SessionJournal,
    journaled: &mut Journaled,
    store: &AssetStore,
    head: JournalEntry,
    unapplied: &[JournalEntry],
    tabs: JournalEntry,
) {
    journal.rewrite(journal_map::compact(store, head, unapplied, tabs.clone()));
    journaled.reset(store, tabs);
}

/// Queues everything not yet journaled; rewrites when an op was taken back or the file passed `limit`
/// ([`COMPACT_ABOVE`] in the app).
pub fn flush_step(
    journal: &SessionJournal,
    journaled: &mut Journaled,
    store: &AssetStore,
    head: JournalEntry,
    unapplied: &[JournalEntry],
    tabs: JournalEntry,
    limit: u64,
) -> Flush {
    let mut did = Flush::Nothing;
    match journaled.diff(store, tabs.clone()) {
        Some(entries) if !entries.is_empty() => {
            journal.append(entries);
            did = Flush::Appended;
        }
        Some(_) => {}
        None => {
            rewrite(journal, journaled, store, head, unapplied, tabs);
            return Flush::Rewritten;
        }
    }
    if journal.length() > limit {
        rewrite(journal, journaled, store, head, unapplied, tabs);
        return Flush::Rewritten;
    }
    did
}

/// A clean close: what's waiting, then `bye`, waiting up to 3 s for the disk.
pub fn finish(
    journal: &SessionJournal,
    journaled: &mut Journaled,
    store: &AssetStore,
    head: JournalEntry,
    unapplied: &[JournalEntry],
    tabs: JournalEntry,
) -> bool {
    flush_step(journal, journaled, store, head, unapplied, tabs, COMPACT_ABOVE);
    journal.close()
}

// ── Tabs (AP-SESS-12) ───────────────────────────────────────────────────────────────────────────────────────────

impl BenchState {
    /// What the session keeps of the workbench's tabs: a shipped (stock) asset's tab is never journaled, and the
    /// active index counts only the tabs that are.
    pub fn of_tabs(
        open: impl IntoIterator<Item = (RecordId, bool)>,
        active: Option<RecordId>,
        inspector: bool,
        is_stock: impl Fn(RecordId) -> bool,
    ) -> BenchState {
        let tabs: Vec<(RecordId, bool)> = open.into_iter().filter(|(id, _)| !is_stock(*id)).collect();
        let active = active.filter(|id| !is_stock(*id)).and_then(|a| tabs.iter().position(|(id, _)| *id == a));
        BenchState { tabs, active, inspector }
    }
}

/// The tabs to reopen and the one to make active, from the newest `tabs` record: an asset that is gone is skipped, a
/// tab listed twice opens once, and the active index counts the record's own list.
pub fn resolve_tabs(store: &AssetStore, tabs: &JournalEntry) -> (Vec<(RecordId, bool)>, Option<RecordId>) {
    let find = |t: &JournalTab| store.find_gdt(&t.gdt).and_then(|g| store.find_in_gdt(g, &t.name));
    let mut open: Vec<(RecordId, bool)> = Vec::new();
    for t in tabs.tabs.iter().flatten() {
        if let Some(id) = find(t).filter(|id| !open.iter().any(|(o, _)| o == id)) {
            open.push((id, t.preview));
        }
    }
    let active = tabs
        .active
        .and_then(|a| usize::try_from(a).ok())
        .and_then(|a| tabs.tabs.as_ref()?.get(a))
        .and_then(find);
    (open, active)
}

// ── Closing (AP-SESS-13) ────────────────────────────────────────────────────────────────────────────────────────

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CloseVerdict {
    Close,
    /// A Stock Library copy hasn't finished: "Stock files are still being written" / "Close anyway".
    StockWriting,
    /// The session can't be kept: "Close and lose this session's edits?" with this body.
    LoseEdits(String),
}

pub const STOCK_TITLE: &str = "Stock files are still being written";
pub const STOCK_BODY: &str = "A copy from the Stock Library hasn't finished. If you close now, the helper finishes it in the background, but Apex can't show the result or offer Undo for it.";
pub const STOCK_VERB: &str = "Close anyway";
pub const LOSE_TITLE: &str = "Close and lose this session's edits?";
pub const LOSE_VERB: &str = "Close and lose them";

pub fn lose_body(count: usize) -> String {
    let plural = if count == 1 { "" } else { "s" };
    format!(
        "Apex couldn't keep this session on disk, so closing loses the {} unsaved change{plural}. Save them to the GDTs first with Ctrl+S.",
        ap_model::query::group_thousands(count)
    )
}

/// A healthy journal (or no edits) closes without a prompt. Closing never offers to save, by design.
pub fn close_verdict(allowed: bool, stock_writing: bool, changes: usize, kept: bool) -> CloseVerdict {
    if !allowed && stock_writing {
        CloseVerdict::StockWriting
    } else if allowed || changes == 0 || kept {
        CloseVerdict::Close
    } else {
        CloseVerdict::LoseEdits(lose_body(changes))
    }
}

// ── The chip (AP-SESS-10) ───────────────────────────────────────────────────────────────────────────────────────

pub fn chip_tip(kept: bool) -> &'static str {
    if kept {
        "Changes not saved to the GDTs yet (Ctrl+S saves them). Apex keeps them across restarts until then. Click to list the changed assets."
    } else {
        "Changes not saved to the GDTs yet (Ctrl+S saves them). They are held in memory only. Click to list the changed assets."
    }
}

#[cfg(test)]
#[path = "flow_tests.rs"]
mod tests;
