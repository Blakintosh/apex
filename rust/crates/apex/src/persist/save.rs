//! Save all, Restore previous version and Discard all changes (C# `MainViewModel.Save.cs`, `DiscardSession`;
//! AP-SAVE-01..03, 15, 19, 24, AP-SESS-11). The plan is the store's; the files are written by
//! `ap_files::GdtSaveService` on a background thread; the results are committed back on the UI thread. What it says is
//! [`super::save_text`]; the conflict dialog is [`super::conflicts`].

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use ap_files::{BackupStore, DEFAULT_KEEP, GdtSaveService, GdtStamp, SaveError, SaveRequest, SaveResult, SaveStatus, WriteGuard};
use ap_model::plan::{EditTag, FileOutcome, FileStatus, SavePlan};
use titanium::prelude::*;

use super::alerts::AlertAction;
use super::save_text::{self, COULD_NOT_SAVE, NOT_SAVED, SAMPLE_DATA};
use super::{Persist, PersistEvent};
use crate::guard::GuardedSpawn as _;

/// "Saving…" shows only once a save has taken this long: a flash for a fast save is worse than nothing.
const SLOW_SAVE: Duration = Duration::from_millis(150);

#[derive(Default)]
pub struct SaveState {
    pub service: Option<Arc<GdtSaveService>>,
    /// The save (or restore) task; kept until the next one replaces it.
    pub running: Option<Task<()>>,
    /// A save, restore or conflict reload is running: at most one.
    pub busy: bool,
    slow: Option<Task<()>>,
    /// Typing in the focused field is being committed before the save plans.
    committing: bool,
    /// What the conflict dialog just took from the files, for the save it runs next to report first.
    pub resolution: Option<String>,
    /// Each GDT's last-write time as last read or written: the `last_write` of the stamp a save expects.
    pub last_write: HashMap<PathBuf, SystemTime>,
    /// Hash of each file as Apex last wrote it (lower-cased path), so the watcher can tell Apex's save from another
    /// program's (AP-SAVE-25).
    pub own_writes: HashMap<String, u128>,
}

/// How the watcher and the own-writes set name a file.
pub fn path_key(path: &Path) -> String {
    path.to_string_lossy().to_lowercase()
}

/// The save service for this run: backups under `APEX_BACKUP_DIR` or `%LOCALAPPDATA%\Apex\backups`, every write
/// through `APEX_WRITE_ROOT`'s guard.
pub fn service(enc: ap_gdt::encoding::GdtEncoding) -> Option<Arc<GdtSaveService>> {
    let dir = std::env::var("APEX_BACKUP_DIR").ok();
    let local = std::env::var_os("LOCALAPPDATA").map(PathBuf::from);
    let root = BackupStore::default_root(dir.as_deref(), local.as_deref())?;
    let backups = BackupStore::new(root, DEFAULT_KEEP, WriteGuard::from_system());
    Some(Arc::new(GdtSaveService::new(backups, enc)))
}

/// The files a save (or a restore) wrote, as the own-writes set keys them, with their hashes.
pub fn own_writes_of(result: &SaveResult) -> Vec<(String, u128)> {
    result.saved().filter_map(|f| f.stamp.map(|s| (path_key(&f.path), s.content.hash))).collect()
}

fn outcome(f: &ap_files::FileResult) -> FileOutcome<'_> {
    FileOutcome {
        status: match f.status {
            SaveStatus::Saved => FileStatus::Saved,
            SaveStatus::Unchanged => FileStatus::Unchanged,
            _ => FileStatus::NotSaved,
        },
        stamp: f.stamp.map(|s| s.content),
        splice: f.splice.as_ref(),
        removed: f.removed,
    }
}

impl Persist {
    pub fn is_save_running(&self) -> bool {
        self.save.busy || self.save.committing
    }

    /// Entries of the last session that found nothing to apply to; Discard all is offered for them too (AP-CMD-28).
    pub fn has_unapplied(&self) -> bool {
        !self.session.unapplied.is_empty()
    }

    /// Save all (Ctrl+S): commits the typing in the focused field (by taking focus from it for a frame, which is when
    /// a field commits), then plans and saves. A no-op while a save runs.
    pub fn save_all(&mut self, skip: Vec<EditTag>, window: &mut Window, cx: &mut Context<Self>) {
        if self.is_save_running() {
            return;
        }
        self.save.committing = true;
        self.sync_save_flag(cx);
        let focused = window.focused(cx);
        window.blur(cx);
        window.refresh();
        let this = cx.entity().downgrade();
        window.on_next_frame(move |window, _| {
            window.refresh();
            window.on_next_frame(move |window, cx| {
                if let Some(focused) = focused {
                    window.focus(&focused, cx);
                }
                this.update(cx, |p, cx| {
                    p.save.committing = false;
                    p.sync_save_flag(cx);
                    p.save_planned(skip, window, cx);
                })
                .ok();
            });
        });
    }

    fn save_planned(&mut self, skip: Vec<EditTag>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(document) = self.document.clone() else { return };
        let Some(root) = document.read(cx).root.clone() else {
            self.note(SAMPLE_DATA, cx);
            return;
        };
        let Some(service) = self.save.service.clone() else {
            self.alert(COULD_NOT_SAVE.into(), "There is no folder to keep backups in.".into(), true, None, cx);
            return;
        };
        self.flush_journal(cx);
        let plan = document.read(cx).store.plan_save(Some(&root), &skip);
        if let Some(first) = plan.problems.first() {
            self.alert(first.clone(), plan.problems.join("\n"), true, None, cx);
            return;
        }
        if plan.is_empty() {
            let line = save_text::with_resolution(self.save.resolution.take(), None);
            self.note(line, cx);
            return;
        }
        let requests: Vec<SaveRequest> = plan
            .files
            .iter()
            .map(|f| SaveRequest {
                path: f.path.clone(),
                expected: f.expected.map(|content| GdtStamp {
                    content,
                    last_write: self.save.last_write.get(&f.path).copied().unwrap_or(SystemTime::UNIX_EPOCH),
                }),
                edits: f.edits.clone(),
                replacement: None,
                sidecar: f.is_sidecar(),
            })
            .collect();
        self.save.slow = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(SLOW_SAVE).await;
            this.update(cx, |_, cx| cx.emit(PersistEvent::Progress("Saving…".into()))).ok();
        }));
        let work = cx.guarded_spawn(move || service.save(&requests));
        self.save.busy = true;
        self.sync_save_flag(cx);
        self.save.running = Some(cx.spawn_in(window, async move |this, cx| {
            let result = work.await;
            this.update_in(cx, |p, window, cx| p.guard(cx, |p, cx| p.apply_result(&plan, result, window, cx))).ok();
        }));
        cx.notify();
    }

    /// Brings the session in line with what was written, then reports: a status line, a banner, or the conflict
    /// dialog.
    fn apply_result(
        &mut self,
        plan: &SavePlan,
        result: Option<Result<SaveResult, SaveError>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.save.busy = false;
        self.sync_save_flag(cx);
        self.save.slow = None;
        let result = match result {
            Some(Ok(result)) => result,
            other => {
                let detail = match other {
                    Some(Err(e)) => e.to_string(),
                    _ => "The save stopped: something went wrong inside Apex.".to_owned(),
                };
                self.save.resolution = None;
                self.alert(COULD_NOT_SAVE.into(), detail, true, Some(AlertAction::RetrySave), cx);
                self.note(NOT_SAVED, cx);
                self.after_save(cx);
                return;
            }
        };
        self.own_writes(&result);
        let Some(document) = self.document.clone() else { return };
        if let Some(bodies) = document.read(cx).bodies.clone() {
            for f in result.files.iter().filter(|f| f.succeeded()) {
                bodies.invalidate(&f.path);
            }
        }
        let outcomes: Vec<FileOutcome<'_>> = result.files.iter().map(outcome).collect();
        let commit = document.update(cx, |d, cx| {
            let commit = d.store.commit_save(plan, &outcomes);
            cx.notify();
            commit
        });
        if !commit.gdts.is_empty() {
            self.rewrite_journal(cx);
        }
        if result.saved().next().is_some() {
            self.radiant_saved(cx);
        }
        let report = save_text::report(plan, &result, commit.saved.len());
        let line = save_text::with_resolution(self.save.resolution.take(), report.line.clone());
        self.note(line, cx);
        if !report.conflicts.is_empty() {
            self.after_save(cx);
            self.open_conflicts(plan.clone(), &result, &report.conflicts, window, cx);
            return;
        }
        if let Some(a) = report.alert {
            self.alert(a.text, a.detail, true, a.retry.then_some(AlertAction::RetrySave), cx);
        }
        self.after_save(cx);
    }

    // ── Restore the previous version of a GDT (AP-SAVE-19) ──────────────────────────────────────────────────────

    /// Puts the active asset's GDT back to the version before its last save (the newest backup), through the same
    /// save sequence, so the version it replaces is backed up too: restoring again goes forward.
    pub fn restore_previous(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.is_save_running() {
            return;
        }
        let (Some(document), Some(active)) = (self.document.clone(), self.active_record()) else { return };
        let Some(service) = self.save.service.clone() else { return };
        let store = &document.read(cx).store;
        let gdt_id = store.record(active).gdt();
        let gdt = store.gdt(gdt_id);
        let (Some(path), Some(stamp)) = (gdt.path().map(Path::to_path_buf), gdt.stamp()) else { return };
        let name = gdt.file_name().to_owned();
        let unsaved = gdt.assets().iter().any(|&a| {
            let r = store.record(a);
            r.has_session_edits() || r.disk().is_none_or(|d| d.name != r.name())
        }) || super::journal_map::ops_touch_gdt(store, gdt.name());
        if unsaved {
            let text = format!("{name} has unsaved changes. Save or discard them before restoring its previous version.");
            self.alert(text, String::new(), false, None, cx);
            return;
        }
        let expected = GdtStamp {
            content: stamp,
            last_write: self.save.last_write.get(&path).copied().unwrap_or(SystemTime::UNIX_EPOCH),
        };
        let work = cx.guarded_spawn(move || -> Result<Option<(String, SaveResult)>, String> {
            let backup = service.backups().read_newest(&path).map_err(|e| e.to_string())?;
            let Some(backup) = backup else { return Ok(None) };
            let request = SaveRequest { path, expected: Some(expected), replacement: Some(backup.bytes.clone()), ..SaveRequest::default() };
            let result = service.save(std::slice::from_ref(&request)).map_err(|e| e.to_string())?;
            Ok(Some((backup.written_hh_mm(), result)))
        });
        self.save.busy = true;
        self.sync_save_flag(cx);
        self.save.running = Some(cx.spawn_in(window, async move |this, cx| {
            let result = work.await;
            this.update(cx, |p, cx| p.restored(&name, gdt_id, result, cx)).ok();
        }));
    }

    fn restored(
        &mut self,
        name: &str,
        gdt: ap_model::record::GdtId,
        result: Option<Result<Option<(String, SaveResult)>, String>>,
        cx: &mut Context<Self>,
    ) {
        self.save.busy = false;
        self.sync_save_flag(cx);
        let (when, result) = match result {
            Some(Ok(Some(done))) => done,
            Some(Ok(None)) => {
                let text = format!(
                    "There is no earlier version of {name} to go back to: Apex keeps one each time it saves the file."
                );
                self.alert(text, String::new(), false, None, cx);
                return;
            }
            Some(Err(detail)) => return self.alert(format!("Apex couldn't restore {name}."), detail, true, None, cx),
            None => return self.alert(format!("Apex couldn't restore {name}."), String::new(), true, None, cx),
        };
        self.after_save(cx);
        let Some(file) = result.files.first() else { return };
        if file.status != SaveStatus::Saved {
            self.alert(file.message.clone(), file.detail.clone().unwrap_or_default(), true, None, cx);
            return;
        }
        // Apex's own write, so the watcher doesn't reload it again over this line (0.4.4 did: AP-SAVE-19).
        self.own_writes(&result);
        let line =
            format!("Restored {name} to how it was before the save at {when}. The version it replaced is backed up too.");
        let reload = self.reload_task(vec![gdt], cx);
        self.watch_reload(cx.spawn(async move |this, cx| {
            let reread = reload.await;
            this.update(cx, |p, cx| {
                p.apply_reindexed(reread, cx);
                p.radiant_saved(cx);
                p.note(line, cx);
            })
            .ok();
        }));
    }

    /// Files a save wrote, by hash, so the watcher can tell them from another program's writes (AP-SAVE-25), and
    /// their last-write times for the next save's stamps.
    fn own_writes(&mut self, result: &SaveResult) {
        for (key, hash) in own_writes_of(result) {
            self.save.own_writes.insert(key, hash);
        }
        for f in result.saved() {
            if let Some(s) = f.stamp {
                self.save.last_write.insert(f.path.clone(), s.last_write);
            }
        }
    }

    // ── Discard all changes (AP-SESS-11) ────────────────────────────────────────────────────────────────────────

    /// Asks first: nothing brings a discarded session back.
    pub fn discard_all(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(document) = self.document.clone() else { return };
        let store = &document.read(cx).store;
        let count = store.session_change_count();
        if count == 0 && self.session.unapplied.is_empty() {
            return;
        }
        let assets = store.records().filter(|(_, r)| r.has_session_edits()).count();
        let plural = |n: usize, noun: &str| {
            format!("{} {noun}{}", ap_model::query::group_thousands(n), if n == 1 { "" } else { "s" })
        };
        let message = format!(
            "This puts back {} across {}, and removes the assets and GDTs you created. Undo can't bring them back.",
            plural(count, "change"),
            plural(assets, "asset")
        );
        let this = cx.entity().downgrade();
        titanium::overlay::confirm(
            window,
            cx,
            "Discard all changes?",
            message,
            Verb::new("Discard all changes"),
            true,
            move |_, cx| {
                this.update(cx, |p, cx| p.discard_now(cx)).ok();
            },
        );
    }

    /// Reverses every structural edit, puts every value back to its baseline, and rewrites the journal to head and tabs.
    pub fn discard_now(&mut self, cx: &mut Context<Self>) {
        let Some(document) = self.document.clone() else { return };
        let count = document.update(cx, |d, cx| {
            let n = d.store.discard_all();
            cx.notify();
            n
        });
        self.session.unapplied.clear();
        self.drain_store_events(cx);
        // Tabs of assets that no longer exist close (the store's Removed events); then the journal is the session.
        self.rewrite_journal(cx);
        self.note(if count == 1 { "Discarded 1 change".to_owned() } else { format!("Discarded {} changes", ap_model::query::group_thousands(count)) }, cx);
    }
}
