//! Where assets live and what they inherit (AP-BRW-37..41): Duplicate, Duplicate to…, Move to…, Cut, Copy and Paste,
//! Derive, Underive and Delete, plus Pin, Copy name and Reveal in Explorer. Each is one of the store's operations, so
//! it is one undo step where the store makes it one, and every status line is the store's own.

use std::rc::Rc;

use ap_model::query;
use ap_model::record::{GdtId, RecordId};
use titanium::message::{Choice, Message};
use titanium::prelude::*;

use super::what;
use crate::clock;
use crate::commands::Command;
use crate::nav::Clip;
use crate::palette::{self, GdtPick, GdtPicked, Kind};
use crate::workbench::Workbench;

/// The clipboard text with line endings and padding the system may have changed.
fn normalized(text: &str) -> String {
    text.replace("\r\n", "\n").trim().to_owned()
}

impl Workbench {
    /// Remembers `gdt` as the last place an asset went; New asset and the GDT picker offer it first.
    pub(crate) fn remember_gdt(&mut self, gdt: GdtId, cx: &mut Context<Self>) {
        let Some(doc) = self.document.clone() else { return };
        doc.update(cx, |d, _| d.nav.last_gdt = Some(d.store.gdt(gdt).name().to_owned()));
    }

    fn live_ids(&self, ids: &[RecordId], cx: &App) -> Vec<RecordId> {
        let Some(doc) = &self.document else { return Vec::new() };
        let store = &doc.read(cx).store;
        ids.iter().copied().filter(|&i| store.record(i).is_live()).collect()
    }

    /// While a save runs, a placement or class change waits for it: the status line says so (AP-BRW-43).
    pub(crate) fn placement_blocked(&mut self, cx: &mut Context<Self>) -> bool {
        let running = self.persist.read(cx).is_save_running();
        if running {
            self.set_note(ap_model::placement::WAIT_FOR_SAVE.into(), cx);
        }
        running
    }

    // ── Duplicate, Duplicate to…, Move to… ──────────────────────────────────

    pub(crate) fn duplicate_asset(&mut self, id: RecordId, window: &mut Window, cx: &mut Context<Self>) {
        if self.placement_blocked(cx) {
            return;
        }
        let from = self.document.as_ref().map(|d| d.read(cx).store.record(id).name().to_owned()).unwrap_or_default();
        match self.edit(cx, |s| s.duplicate(id)) {
            Some(Ok(copy)) => {
                self.follow_store(cx);
                self.open_asset(copy, false, window, cx);
                let name =
                    self.document.as_ref().map(|d| d.read(cx).store.record(copy).name().to_owned()).unwrap_or_default();
                self.set_note(format!("Duplicated {from} → {name}").into(), cx);
            }
            Some(Err(text)) => self.alert("Can't duplicate", text, window, cx),
            None => {}
        }
    }

    /// Duplicate to… / Move to…: pick the GDT in the palette.
    pub(crate) fn pick_gdt_for(&mut self, ids: Vec<RecordId>, mv: bool, window: &mut Window, cx: &mut Context<Self>) {
        let ids = self.live_ids(&ids, cx);
        let Some(doc) = self.document.clone() else { return };
        if ids.is_empty() {
            return;
        }
        let store = &doc.read(cx).store;
        let w = what(store, &ids);
        let title = if mv { format!("Move {w} to") } else { format!("Duplicate {w} to") };
        let mut homes: Vec<GdtId> = ids.iter().map(|&i| store.record(i).gdt()).collect();
        homes.dedup();
        let exclude = if mv && homes.len() == 1 { homes.first().copied() } else { None };
        let bench = cx.entity();
        let me = bench.clone();
        let pick: GdtPicked = Rc::new(move |gdt, window, cx| {
            let ids = ids.clone();
            bench.update(
                cx,
                |b, cx| if mv { b.move_into(ids, gdt, window, cx) } else { b.copy_into(ids, gdt, window, cx) },
            );
        });
        palette::open(
            Kind::Gdt(GdtPick { title, verb: if mv { "move" } else { "duplicate" }, exclude, pick }),
            &me,
            window,
            cx,
        );
    }

    /// Copies of `ids` in `gdt` (one undo step); the first opens as the preview tab.
    pub(crate) fn copy_into(&mut self, ids: Vec<RecordId>, gdt: GdtId, window: &mut Window, cx: &mut Context<Self>) {
        if self.placement_blocked(cx) {
            return;
        }
        let now = clock::now();
        let Some((copies, text)) = self.edit(cx, |s| s.copy_into(&ids, gdt, now)) else { return };
        let Some(&first) = copies.first() else { return };
        self.remember_gdt(gdt, cx);
        self.follow_store(cx);
        self.open_asset(first, true, window, cx);
        self.set_note(text.into(), cx);
    }

    /// Moves `ids` into `gdt` under the same names (one undo step). Clears the clipboard when it was a Cut.
    pub(crate) fn move_into(&mut self, ids: Vec<RecordId>, gdt: GdtId, window: &mut Window, cx: &mut Context<Self>) {
        if self.placement_blocked(cx) {
            return;
        }
        let now = clock::now();
        match self.edit(cx, |s| s.move_into(&ids, gdt, now)) {
            Some(Ok(text)) => {
                self.remember_gdt(gdt, cx);
                if let Some(doc) = self.document.clone() {
                    doc.update(cx, |d, _| {
                        if d.nav.clip.as_ref().is_some_and(|c| c.cut) {
                            d.nav.clip = None;
                        }
                    });
                }
                self.follow_store(cx);
                self.set_note(text.into(), cx);
            }
            // "Can't move X: …" is a refusal to read; "X is already in Y" is news for the status line.
            Some(Err(text)) if text.starts_with("Can't move") => self.alert("Can't move", text, window, cx),
            Some(Err(text)) => self.set_note(text.into(), cx),
            None => {}
        }
    }

    // ── Cut, Copy, Paste ────────────────────────────────────────────────────

    /// Ctrl+C / Ctrl+X on asset rows: Paste copies or moves them. Their names also go to the system clipboard.
    pub(crate) fn clip_assets(&mut self, ids: Vec<RecordId>, cut: bool, cx: &mut Context<Self>) {
        let ids = self.live_ids(&ids, cx);
        let Some(doc) = self.document.clone() else { return };
        if ids.is_empty() {
            return;
        }
        let (names, w) = {
            let store = &doc.read(cx).store;
            (ids.iter().map(|&i| store.record(i).name().to_owned()).collect::<Vec<_>>(), what(store, &ids))
        };
        let text = names.join("\n");
        cx.write_to_clipboard(ClipboardItem::new_string(text.clone()));
        let one = ids.len() == 1;
        doc.update(cx, |d, _| d.nav.clip = Some(Clip { ids, cut, text }));
        let paste = Command::PasteAssets.gesture_text();
        let status = if cut {
            format!("Cut {w}. Select a GDT and press {paste} to move {} there.", if one { "it" } else { "them" })
        } else {
            format!("Copied {w}. Select a GDT and press {paste} to paste {}.", if one { "a copy" } else { "copies" })
        };
        self.set_note(status.into(), cx);
    }

    /// Ctrl+V: cut assets move into `gdt`, copied ones are copied into it. Only while the system clipboard still holds
    /// what Apex put there. From the palette there is no row to paste onto, so it asks where.
    pub(crate) fn paste_assets(&mut self, gdt: Option<GdtId>, window: &mut Window, cx: &mut Context<Self>) {
        if self.placement_blocked(cx) {
            return;
        }
        let Some(doc) = self.document.clone() else { return };
        let Some(clip) = doc.read(cx).nav.clip.clone() else { return };
        // No text read: held open by another program when Windows says text is on it (AP-WIN-19), else none at all.
        let read = cx.read_from_clipboard().and_then(|c| c.text()).or_else(|| (!winx::clipboard::has_text()).then(String::new));
        match read {
            None => {
                self.set_note("Couldn't read the clipboard (another program may have it open). Try again.".into(), cx);
                return;
            }
            Some(now) if normalized(&now) != normalized(&clip.text) => {
                doc.update(cx, |d, _| d.nav.clip = None);
                self.set_note(
                    "The clipboard holds something else now. Copy or cut the assets again to paste them.".into(),
                    cx,
                );
                return;
            }
            Some(_) => {}
        }
        let ids = self.live_ids(&clip.ids, cx);
        if ids.is_empty() {
            return;
        }
        let target = gdt.or_else(|| self.explorer.read(cx).paste_target(cx));
        match target {
            Some(g) if clip.cut => self.move_into(ids, g, window, cx),
            Some(g) => self.copy_into(ids, g, window, cx),
            None => {
                let w = what(&doc.read(cx).store, &ids);
                let bench = cx.entity();
                let me = bench.clone();
                let cut = clip.cut;
                let pick: GdtPicked = Rc::new(move |g, window, cx| {
                    let ids = ids.clone();
                    bench.update(cx, |b, cx| {
                        if cut { b.move_into(ids, g, window, cx) } else { b.copy_into(ids, g, window, cx) }
                    });
                });
                let verb = if cut { "move" } else { "paste" };
                palette::open(
                    Kind::Gdt(GdtPick { title: format!("Paste {w} into"), verb, exclude: None, pick }),
                    &me,
                    window,
                    cx,
                );
            }
        }
    }

    // ── Derive, Underive, Delete ────────────────────────────────────────────

    pub(crate) fn derive_asset(&mut self, id: RecordId, window: &mut Window, cx: &mut Context<Self>) {
        if self.placement_blocked(cx) {
            return;
        }
        let now = clock::now();
        match self.edit(cx, |s| s.derive(id, now)) {
            Some(Ok((derived, text))) => {
                self.follow_store(cx);
                self.open_asset(derived, false, window, cx);
                if let Some(editor) = self.editors.get(&derived).cloned() {
                    editor.update(cx, |e, cx| e.show_overrides(cx));
                }
                self.set_note(text.into(), cx);
            }
            Some(Err(text)) if !text.is_empty() => self.alert("Can't derive", text, window, cx),
            _ => {}
        }
    }

    pub(crate) fn underive_asset(&mut self, id: RecordId, window: &mut Window, cx: &mut Context<Self>) {
        if self.placement_blocked(cx) {
            return;
        }
        let now = clock::now();
        match self.edit(cx, |s| s.underive(id, now)) {
            Some(Ok(text)) => {
                self.follow_store(cx);
                self.set_note(text.into(), cx);
            }
            Some(Err(text)) if !text.is_empty() => self.alert("Can't underive", text, window, cx),
            _ => {}
        }
    }

    /// Deletes `id` once nothing references it: refused at once when a deriver or an open asset does, otherwise after
    /// the corpus scan (its line only past 150 ms). The asset stays where it is until then.
    pub(crate) fn delete_asset(&mut self, id: RecordId, window: &mut Window, cx: &mut Context<Self>) {
        let Some(doc) = self.document.clone() else { return };
        if !doc.read(cx).store.record(id).is_live() || self.ops.deletes.contains_key(&id) {
            return;
        }
        if self.placement_blocked(cx) {
            return;
        }
        let (name, known, job) = {
            let store = &doc.read(cx).store;
            let name = store.record(id).name().to_owned();
            (name.clone(), store.references_to(&name, Some(id)), store.reference_job(&name, Some(id)))
        };
        if !known.is_empty() {
            self.delete_blocked(&name, &known, window, cx);
            return;
        }
        let said = name.clone();
        let check = super::ReferenceCheck::start(
            job,
            window,
            cx,
            move |this: &mut Workbench, _, cx| this.set_note(format!("Checking what references {said}…").into(), cx),
            move |this: &mut Workbench, found, window, cx| {
                this.ops.deletes.remove(&id);
                if found.is_empty() {
                    this.delete_now(id, window, cx);
                } else {
                    // A reference turned up in a GDT nobody has opened: the delete is off.
                    this.delete_blocked(&name, &found, window, cx);
                }
            },
        );
        self.ops.deletes.insert(id, check);
    }

    fn delete_now(&mut self, id: RecordId, window: &mut Window, cx: &mut Context<Self>) {
        if self.placement_blocked(cx) {
            return;
        }
        let now = clock::now();
        match self.edit(cx, |s| s.delete(id, now)) {
            Some(Ok(text)) => {
                self.follow_store(cx);
                self.set_note(text.into(), cx);
            }
            Some(Err(text)) if !text.is_empty() => self.alert("Can't delete", text, window, cx),
            _ => {}
        }
    }

    /// A refusal that offers the referrer, so the user can get to what is blocking them.
    fn delete_blocked(&mut self, name: &str, referrers: &[RecordId], window: &mut Window, cx: &mut Context<Self>) {
        let Some(doc) = self.document.clone() else { return };
        let Some(&first) = referrers.first() else { return };
        let first_name = doc.read(cx).store.record(first).name().to_owned();
        let text = if referrers.len() == 1 {
            format!("Can't delete {name}: {first_name} still references it.")
        } else {
            format!(
                "Can't delete {name}: {} assets still reference it. Used by…, in its More actions menu, lists them.",
                query::group_thousands(referrers.len())
            )
        };
        let bench = cx.entity();
        titanium::message::Message::new("Can't delete", text).choose(format!("Open {first_name}"), None).open(
            window,
            cx,
            move |choice, window, cx| {
                if choice == Choice::Primary {
                    bench.update(cx, |b, cx| b.open_asset(first, true, window, cx));
                }
            },
        );
    }

    // ── Pin, Copy name, Reveal ──────────────────────────────────────────────

    pub(crate) fn toggle_pin(&mut self, id: RecordId, cx: &mut Context<Self>) {
        let Some(doc) = self.document.clone() else { return };
        let name = doc.read(cx).store.record(id).name().to_owned();
        let pinned = doc.update(cx, |d, cx| {
            let on = d.nav.toggle_pinned(&name);
            cx.notify();
            on
        });
        self.explorer.update(cx, |e, cx| e.refresh(cx));
        self.set_note(pin_line(&name, pinned).into(), cx);
    }

    pub(crate) fn toggle_gdt_pin(&mut self, gdt: GdtId, cx: &mut Context<Self>) {
        let Some(doc) = self.document.clone() else { return };
        let (full, short) = {
            let g = doc.read(cx).store.gdt(gdt);
            (g.name().to_owned(), query::short_gdt(g.name()).to_owned())
        };
        let pinned = doc.update(cx, |d, cx| {
            let on = d.nav.toggle_gdt_pinned(&full);
            cx.notify();
            on
        });
        self.explorer.update(cx, |e, cx| e.refresh(cx));
        self.set_note(gdt_pin_line(&short, pinned).into(), cx);
    }

    /// Copy name: the names of `ids`, one per line, on the clipboard.
    pub(crate) fn copy_names(&mut self, ids: &[RecordId], cx: &mut Context<Self>) {
        let ids = self.live_ids(ids, cx);
        let Some(doc) = &self.document else { return };
        let store = &doc.read(cx).store;
        let names: Vec<&str> = ids.iter().map(|&i| store.record(i).name()).collect();
        if names.is_empty() {
            return;
        }
        cx.write_to_clipboard(ClipboardItem::new_string(names.join("\n")));
        // The open asset's own name: its header says "Copied", where the eye is (the editor's own Copy name does too).
        if ids.as_slice() == self.tabs.active_id().as_slice()
            && let Some(editor) = self.active_editor()
        {
            editor.update(cx, |e, cx| e.confirm_copied(cx));
        }
    }

    /// Reveal in Explorer (Alt+F1): the groups holding the asset open, its row is selected and scrolled to.
    /// A search that hides the asset is cleared only once the user agrees; the list takes the keyboard either way.
    pub(crate) fn reveal_asset(&mut self, id: RecordId, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(row) = self.explorer.update(cx, |e, cx| e.reveal_if_listed(id, cx)) {
            self.tree_scroll.scroll_to_item(row, ScrollStrategy::Center);
            self.explorer.update(cx, |e, cx| {
                e.focus_pending = true;
                cx.notify();
            });
            cx.notify();
            return;
        }
        if !self.explorer.read(cx).has_search(cx) {
            return self.clear_and_reveal(id, window, cx);
        }
        let name = self.document.as_ref().map(|d| d.read(cx).store.record(id).name().to_owned()).unwrap_or_default();
        let text = format!("The Explorer's search hides {name}. Clear it to show {name} in the tree?");
        let me = cx.entity();
        Message::new("Clear the search?", text).confirm("Clear search").open(window, cx, move |choice, window, cx| {
            if choice == Choice::Primary {
                me.update(cx, |b, cx| b.clear_and_reveal(id, window, cx));
            }
        });
    }

    fn clear_and_reveal(&mut self, id: RecordId, window: &mut Window, cx: &mut Context<Self>) {
        let name = self.document.as_ref().map(|d| d.read(cx).store.record(id).name().to_owned()).unwrap_or_default();
        // Through Show, so the list as it was stays one click away (the Explorer's Back).
        let top = self.tree_top_row(cx);
        let had_filter = self.explorer.read(cx).has_filter();
        let row = self.explorer.update(cx, |e, cx| e.show_hidden(id, top, window, cx));
        let cleared = had_filter && !self.explorer.read(cx).has_filter();
        if let Some(row) = row {
            self.tree_scroll.scroll_to_item(row, ScrollStrategy::Center);
        }
        if cleared {
            self.set_note(cleared_search_line(&name).into(), cx);
        }
        self.explorer.update(cx, |e, cx| {
            e.focus_pending = true;
            cx.notify();
        });
        cx.notify();
    }
}

// ── What pinning and Reveal say (AP-SHELL-39) ───────────────────────────────────────────────────────────────────

/// "Pinned <name> to Explorer" / "Unpinned <name> from Explorer".
pub(crate) fn pin_line(name: &str, pinned: bool) -> String {
    if pinned { format!("Pinned {name} to Explorer") } else { format!("Unpinned {name} from Explorer") }
}

/// "Pinned <gdt> to the top of the Explorer" / "Unpinned <gdt>".
pub(crate) fn gdt_pin_line(gdt: &str, pinned: bool) -> String {
    if pinned { format!("Pinned {gdt} to the top of the Explorer") } else { format!("Unpinned {gdt}") }
}

/// Reveal cleared a search that hid the asset.
pub(crate) fn cleared_search_line(name: &str) -> String {
    format!("Cleared the search to show {name}. Back in the Explorer puts it back")
}

#[cfg(test)]
mod pin_tests {
    use super::*;

    #[test]
    fn ap_shell_39_pin_and_reveal_lines_read_as_0_4_4_does() {
        assert_eq!(pin_line("wpn_ar", true), "Pinned wpn_ar to Explorer");
        assert_eq!(pin_line("wpn_ar", false), "Unpinned wpn_ar from Explorer");
        assert_eq!(gdt_pin_line("ar.gdt", true), "Pinned ar.gdt to the top of the Explorer");
        assert_eq!(gdt_pin_line("ar.gdt", false), "Unpinned ar.gdt");
        assert_eq!(cleared_search_line("wpn_ar"), "Cleared the search to show wpn_ar. Back in the Explorer puts it back");
    }
}
