//! The views that cover the editor area: table mode and compare (AP-DOCK-10). Each is opened by a command, closes on
//! Close or Esc, and while open takes Ctrl+Z / Ctrl+Y (AP-UNDO-13): compare's on its base asset (AP-UNDO-18), the
//! table's on its own stack (AP-UNDO-19). As in 0.4.4 the table is asked first, then compare.

use ap_model::record::RecordId;
use titanium::actions::{KeyBinding, gpui};
use titanium::prelude::*;

use crate::commands::Command;
use crate::compare::{CompareEvent, CompareView};
use crate::table::{TableEvent, TableView, model};
use crate::workbench::Workbench;

gpui::actions!(apex_overlay, [Dismiss]);

/// Esc closes the overlay that has the keyboard.
pub fn bind(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("escape", Dismiss, Some("TableView")),
        KeyBinding::new("escape", Dismiss, Some("CompareView")),
        KeyBinding::new("escape", Dismiss, Some("SoundsView")),
    ]);
}

/// Which open overlay takes Ctrl+Z / Ctrl+Y.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Overlay {
    Table,
    Compare,
}

/// The overlay that takes Undo and Redo (AP-UNDO-13): the table's own stack first, then compare's base asset; none
/// open means the placement step or the active tab's record.
pub fn overlay_target(table_open: bool, compare_open: bool) -> Option<Overlay> {
    if table_open {
        Some(Overlay::Table)
    } else if compare_open {
        Some(Overlay::Compare)
    } else {
        None
    }
}

/// The title bar's ↶ / ↷ state (AP-UNDO-17): live while an overlay is open (it has its own history and the command
/// decides), else when the active record or the placement stack has a step to take.
pub fn history_live(overlay_open: bool, record_has: bool, placement_has: bool) -> bool {
    overlay_open || record_has || placement_has
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ap_undo_13_the_table_is_asked_before_compare_then_the_record() {
        assert_eq!(overlay_target(true, true), Some(Overlay::Table));
        assert_eq!(overlay_target(false, true), Some(Overlay::Compare));
        assert_eq!(overlay_target(true, false), Some(Overlay::Table));
        assert_eq!(overlay_target(false, false), None);
    }

    #[test]
    fn ap_undo_17_the_title_bar_buttons_follow_what_can_be_stepped() {
        assert!(!history_live(false, false, false));
        assert!(history_live(false, true, false));
        assert!(history_live(false, false, true));
        assert!(history_live(true, false, false));
    }
}

/// What covers the editor area.
#[derive(Default)]
pub struct Overlays {
    pub table: Option<(Entity<TableView>, Subscription)>,
    pub compare: Option<(Entity<CompareView>, Subscription)>,
    /// Stock sounds, the centre card (AP-SND-14): above compare, as 0.4.4 stacks it.
    pub sounds: Option<(Entity<crate::stock::sounds::SoundsView>, Subscription)>,
}

impl Overlays {
    /// The element drawn instead of the editor, when one is open.
    pub fn element(&self) -> Option<AnyElement> {
        if let Some((s, _)) = &self.sounds {
            return Some(vstack().grow().child(s.clone()).into_any_element());
        }
        if let Some((c, _)) = &self.compare {
            return Some(vstack().grow().child(c.clone()).into_any_element());
        }
        self.table.as_ref().map(|(t, _)| vstack().grow().child(t.clone()).into_any_element())
    }
}

impl Workbench {
    /// Runs `command` on an open overlay; true when it did (Undo and Redo while one is open).
    pub(crate) fn run_in_overlay(&mut self, command: Command, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if !matches!(command, Command::Undo | Command::Redo) {
            return false;
        }
        let undo = command == Command::Undo;
        match overlay_target(self.overlays.table.is_some(), self.overlays.compare.is_some()) {
            Some(Overlay::Table) => {
                if let Some((table, _)) = &self.overlays.table {
                    table.update(cx, |t, cx| t.history(undo, window, cx));
                }
                true
            }
            Some(Overlay::Compare) => {
                if let Some((compare, _)) = &self.overlays.compare {
                    compare.update(cx, |c, cx| c.history(undo, window, cx));
                }
                true
            }
            None => false,
        }
    }

    /// Whether the title bar's ↶ (or ↷) is live (CanUndoActive / CanRedoActive, AP-UNDO-17).
    pub(crate) fn history_live(&self, undo: bool, cx: &App) -> bool {
        let Some(document) = &self.document else { return false };
        let store = &document.read(cx).store;
        let record = self.tabs.active_id().is_some_and(|id| {
            let h = store.record(id).history();
            if undo { h.can_undo() } else { h.can_redo() }
        });
        let placement = if undo { store.placement().can_undo() } else { store.placement().can_redo() };
        history_live(self.overlays.table.is_some() || self.overlays.compare.is_some(), record, placement)
    }

    // ── Table mode ──────────────────────────────────────────────────────────

    /// Open results as table (AP-TBL-01): the Explorer's matches, or every asset with no query. Open N as table
    /// (AP-TBL-04): the selection, unless it holds a stock asset.
    pub(crate) fn open_table(&mut self, selection: Option<Vec<RecordId>>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(document) = self.document.clone() else { return };
        let matches = match selection {
            Some(ids) => ids,
            None => self.explorer.read(cx).matches(cx),
        };
        let Some(pick) = model::pick(&document.read(cx).store, &matches) else {
            self.alert("Open as table", model::NO_MATCHES.to_owned(), window, cx);
            return;
        };
        let table = cx.new(|cx| TableView::new(document, pick, window, cx));
        let sub = cx.subscribe_in(&table, window, |this: &mut Self, _, event: &TableEvent, window, cx| match event {
            TableEvent::Status(text) => this.set_note(text.clone(), cx),
            TableEvent::Edited => {
                this.explorer.update(cx, |_, cx| cx.notify());
                cx.notify();
            }
            TableEvent::Open(id) => {
                this.close_table(window, cx);
                this.open_asset(*id, true, window, cx);
            }
            TableEvent::Close => this.close_table(window, cx),
        });
        table.update(cx, |t, cx| t.focus(window, cx));
        self.overlays.table = Some((table, sub));
        cx.notify();
    }

    fn close_table(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.overlays.table = None;
        self.refocus(window, cx);
        cx.notify();
    }

    // ── Compare ─────────────────────────────────────────────────────────────

    /// Compare (AP-CMP-01, AP-CMP-08, AP-DOCK-01, -02): `ids[0]` is the base. From the Explorer's selection (`explorer`)
    /// it needs two or more assets and the others of its type are the columns; from a tab the first column is the
    /// asset's parent if loaded, else the first other asset of its type by name.
    pub(crate) fn open_compare(&mut self, ids: &[RecordId], explorer: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(document) = self.document.clone() else { return };
        let Some(&base) = ids.first() else { return };
        let columns = {
            let store = &document.read(cx).store;
            if explorer {
                match crate::compare::model::explorer_pick(store, ids) {
                    Some((_, columns)) => columns,
                    None => return,
                }
            } else {
                crate::compare::first_column(store, base).into_iter().collect()
            }
        };
        if columns.is_empty() {
            let kind = document.read(cx).store.record(base).type_name().to_owned();
            self.alert("Compare", crate::compare::model::no_others(&kind), window, cx);
            return;
        }
        let compare = cx.new(|cx| CompareView::new(document, base, columns, window, cx));
        let sub = cx.subscribe_in(&compare, window, |this: &mut Self, _, event: &CompareEvent, window, cx| match event {
            CompareEvent::Status(text) => this.set_note(text.clone(), cx),
            CompareEvent::Edited => {
                this.explorer.update(cx, |_, cx| cx.notify());
                cx.notify();
            }
            CompareEvent::Close => {
                this.overlays.compare = None;
                this.refocus(window, cx);
                cx.notify();
            }
        });
        compare.update(cx, |c, cx| c.focus(window, cx));
        self.overlays.compare = Some((compare, sub));
        cx.notify();
    }

    // ── Stock sounds ────────────────────────────────────────────────────────

    /// Stock sounds as a card over the editor area (AP-SND-14). Open already: it stays. Closing it (Close, Esc, or the
    /// stock library changing) drops the view, which silences it and deletes its temp folder.
    pub(crate) fn open_sounds(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(stock) = crate::stock::sounds::prepare(window, cx) else { return };
        if let Some((view, _)) = &self.overlays.sounds {
            view.update(cx, |v, cx| v.focus(window, cx));
            return;
        }
        let view = cx.new(|cx| crate::stock::sounds::SoundsView::new(stock, window, cx));
        let sub = cx.subscribe_in(&view, window, |this: &mut Self, _, _: &crate::stock::sounds::SoundsEvent, window, cx| {
            this.close_sounds(window, cx);
        });
        view.update(cx, |v, cx| v.focus(window, cx));
        self.overlays.sounds = Some((view, sub));
        cx.notify();
    }

    pub(crate) fn close_sounds(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.overlays.sounds.take().is_some() {
            self.refocus(window, cx);
            cx.notify();
        }
    }
}
