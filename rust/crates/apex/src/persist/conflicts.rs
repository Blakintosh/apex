//! The save's conflict dialog (C# `MainViewModel.Save.cs` `OpenConflicts`, `ResolveConflicts`, `CancelConflicts`;
//! AP-SAVE-21): one item per asset whose edit overlaps a change on disk, each a Keep mine / Take the file's choice
//! (name clashes and ambiguous assets can't be chosen, and stop Save). Save re-reads the files that changed, applies
//! the choices and saves again without checking the kept ones; Cancel writes nothing.

use ap_files::{FileResult, SaveResult};
use ap_gdt::edits::AssetConflictKind;
use ap_model::plan::{EditTag, FileTarget, SavePlan};
use ap_model::record::GdtId;
use titanium::prelude::*;

use super::save_text::{self, ConflictItem, NOT_SAVED};
use super::Persist;

pub struct ConflictState {
    /// The files in conflict (their results) and which GDT each belongs to.
    files: Vec<(FileResult, GdtId)>,
    pub items: Vec<ConflictItem>,
    summary: String,
    can_resolve: bool,
}

impl Persist {
    pub(super) fn open_conflicts(
        &mut self,
        plan: SavePlan,
        result: &SaveResult,
        conflicts: &[usize],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(document) = self.document.clone() else { return };
        let store = &document.read(cx).store;
        let mut items = Vec::new();
        let mut files = Vec::new();
        for &i in conflicts {
            let (file, fplan) = (&result.files[i], &plan.files[i]);
            let name = file.path.file_name().map_or_else(String::new, |n| n.to_string_lossy().into_owned());
            for c in &file.conflicts {
                let tag = fplan.tags.get(c.edit).copied();
                let edit_name = fplan.edits.get(c.edit).map_or("", |e| e.name.as_str());
                let materialized = match tag {
                    Some(EditTag::Record(id)) => store.record(id).is_materialized(),
                    Some(_) => true,
                    None => false,
                };
                items.push(save_text::conflict_item(&name, c, edit_name, tag, materialized));
            }
            let gdt = match fplan.target {
                FileTarget::Gdt(g) | FileTarget::Sidecar(g) => g,
            };
            files.push((file.clone(), gdt));
        }
        let refs: Vec<&FileResult> = files.iter().map(|(f, _)| f).collect();
        let summary = save_text::conflict_summary(&refs, items.len());
        let can_resolve = save_text::can_resolve(&refs, &items);
        self.conflicts = Some(ConflictState { files, items, summary, can_resolve });
        let this = cx.entity();
        titanium::overlay::open_dialog(window, cx, move |_, cx| dialog(&this, cx));
        cx.notify();
    }

    fn pick(&mut self, item: usize, keep_mine: bool, cx: &mut Context<Self>) {
        if let Some(c) = &mut self.conflicts
            && let Some(i) = c.items.get_mut(item)
        {
            i.keep_mine = keep_mine;
            cx.notify();
        }
    }

    /// Cancel (or Esc): nothing is written.
    fn cancel_conflicts(&mut self, cx: &mut Context<Self>) {
        if self.conflicts.take().is_some() {
            self.note(NOT_SAVED, cx);
        }
    }

    /// Applies the choices and saves again: each GDT that changed on disk is re-read first (so the session points at
    /// the file as it is now), assets taking the file's version drop the session's changes, and the rest are written
    /// over the file's values.
    fn resolve_conflicts(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(state) = self.conflicts.take().filter(|c| c.can_resolve) else { return };
        let Some(document) = self.document.clone() else { return };
        let mut keep: Vec<EditTag> = Vec::new();
        let (mut took, mut undeleted, mut take_file) = (Vec::new(), Vec::new(), Vec::new());
        document.update(cx, |d, cx| {
            for item in &state.items {
                let Some(tag) = item.tag else { continue };
                if item.keep_mine {
                    keep.push(tag);
                    if item.kind == AssetConflictKind::MissingOnDisk
                        && let EditTag::Record(id) = tag
                    {
                        d.store.forget_disk(id); // written back as a new asset
                    }
                } else if item.kind == AssetConflictKind::ChangedBeforeDelete {
                    if let EditTag::Record(id) = tag
                        && d.store.undo_delete(id)
                    {
                        undeleted.push(item.asset.clone());
                    }
                } else {
                    took.push(item.asset.clone());
                    if item.kind == AssetConflictKind::ValuesChanged
                        && let EditTag::Record(id) = tag
                    {
                        take_file.push(id);
                    }
                }
            }
            cx.notify();
        });
        self.save.resolution = save_text::resolution(&took, &undeleted);
        let changed: Vec<GdtId> = state.files.iter().filter(|(f, _)| f.changed_on_disk).map(|(_, g)| *g).collect();
        titanium::overlay::close_dialog(window, cx);
        // Re-read, then take the file's versions, then save: in that order, once the files are read.
        let reload = self.reload_task(changed, cx);
        self.save.busy = true;
        self.sync_save_flag(cx);
        self.save.running = Some(cx.spawn_in(window, async move |this, cx| {
            let reindexed = reload.await;
            this.update_in(cx, |p, window, cx| {
                p.save.busy = false;
                p.sync_save_flag(cx);
                p.apply_reindexed(reindexed, cx);
                if let Some(document) = p.document.clone() {
                    document.update(cx, |d, cx| {
                        for id in &take_file {
                            d.store.take_file_version(*id);
                        }
                        cx.notify();
                    });
                }
                p.save_all(keep, window, cx);
            })
            .ok();
        }));
    }
}

/// The dialog, rebuilt from the state on every render.
fn dialog(this: &Entity<Persist>, cx: &mut App) -> DialogSpec {
    let Some(state) = this.read(cx).conflicts.as_ref() else {
        return DialogSpec::message("Changed on disk", text(Text::Body, NOT_SAVED), "Close");
    };
    let mut body = vstack().gap(Space::S3).child(text(Text::Body, state.summary.clone()));
    for (i, item) in state.items.iter().enumerate() {
        let mut card = vstack()
            .gap(Space::S1)
            .child(
                hstack()
                    .gap(Space::S2)
                    .child(text(Text::Mono, item.asset.clone()))
                    .child(text(Text::MonoSmall, item.file.clone()).fg(Fg::Muted)),
            )
            .child(text(Text::Caption, item.what.clone()).fg(Fg::Muted));
        for line in &item.lines {
            card = card.child(text(Text::MonoSmall, line.clone()));
        }
        if item.can_choose {
            let pick = this.clone();
            card = card.child(
                Segmented::new(
                    ("conflict-choice", i),
                    format!("Keep yours or take the file's version of {}", item.asset),
                    vec!["Keep mine".into(), "Take the file's".into()],
                    usize::from(!item.keep_mine),
                )
                .compact()
                .on_pick(move |choice, _, cx| pick.update(cx, |p, cx| p.pick(i, choice == 0, cx))),
            );
        }
        body = body.child(card);
    }
    let blocked = (!state.can_resolve).then(|| SharedString::from("Fix the assets that can't be chosen, then save."));
    let (save, cancel) = (this.clone(), this.clone());
    DialogSpec::new("Changed on disk", scroll_body(body), Verb::new("Save"), move |window, cx| {
        save.update(cx, |p, cx| p.resolve_conflicts(window, cx));
    })
    .width(Width::Dialog560)
    .blocked(blocked)
    .on_close(move |_, cx| cancel.update(cx, |p, cx| p.cancel_conflicts(cx)))
}

fn scroll_body(body: Stack) -> AnyElement {
    titanium::prelude::panel(Surface::Base).child(body).into_any_element()
}
