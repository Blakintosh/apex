//! The views that cover the editor area: table mode and compare (AP-DOCK-10). Each is opened by a command, closes on
//! Close or Esc, and while open takes Ctrl+Z / Ctrl+Y (AP-UNDO-13): compare's on its base asset (AP-UNDO-18), the
//! table's on its own stack (AP-UNDO-19). As in 0.4.4 the table is asked first, then compare.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use ap_model::record::RecordId;
use titanium::actions::{KeyBinding, gpui};
use titanium::prelude::*;

use crate::commands::Command;
use crate::compare::{CompareEvent, CompareView};
use crate::guard::GuardedSpawn as _;
use crate::palette_scan;
use crate::table::{TableEvent, TableView, model};
use crate::workbench::Workbench;

gpui::actions!(apex_overlay, [Dismiss, DismissLayer]);

/// Esc closes the overlay that has the keyboard; with the keyboard anywhere else in the window it closes the top layer
/// in 0.4.4's order (AP-DOCK-10).
pub fn bind(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("escape", DismissLayer, Some("Workbench")),
        KeyBinding::new("escape", Dismiss, Some("TableView")),
        KeyBinding::new("escape", Dismiss, Some("CompareView")),
        KeyBinding::new("escape", Dismiss, Some("SoundsView")),
    ]);
}

/// The layers Esc unwinds, top first, as 0.4.4 orders them (`MainViewModel.DismissTopLayer`, AP-DOCK-10).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Layer {
    Confirm,
    Conflicts,
    Rename,
    New,
    Class,
    StockHelper,
    Use,
    Components,
    Clone,
    SoundCopy,
    Palette,
    StockSounds,
    Compare,
    Table,
    Alert,
}

/// Esc's order: the first of these that is open is the one it closes.
pub const ORDER: [Layer; 15] = [
    Layer::Confirm,
    Layer::Conflicts,
    Layer::Rename,
    Layer::New,
    Layer::Class,
    Layer::StockHelper,
    Layer::Use,
    Layer::Components,
    Layer::Clone,
    Layer::SoundCopy,
    Layer::Palette,
    Layer::StockSounds,
    Layer::Compare,
    Layer::Table,
    Layer::Alert,
];

impl Layer {
    /// A dialog or the palette: it holds the keyboard itself and closes on its own Esc (its guard and busy rules with
    /// it), so the window leaves it be.
    pub fn holds_keyboard(self) -> bool {
        !matches!(self, Layer::StockSounds | Layer::Compare | Layer::Table | Layer::Alert)
    }
}

/// The top open layer, by [`ORDER`].
pub fn top_layer(is_open: impl Fn(Layer) -> bool) -> Option<Layer> {
    ORDER.into_iter().find(|l| is_open(*l))
}

/// Whether window shortcuts (Ctrl+W, Ctrl+Tab, Ctrl+N...) may run: not while a dialog holds the keyboard
/// (`IsModalOpen`, AP-SHELL-34).
pub fn shortcuts_live(dialog_open: bool) -> bool {
    !dialog_open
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
    fn ap_dock_10_esc_closes_the_top_layer_in_the_order_0_4_4_gives() {
        // With every layer open, closing them one at a time walks the whole order.
        let mut open: Vec<Layer> = ORDER.to_vec();
        let mut closed = Vec::new();
        while let Some(top) = top_layer(|l| open.contains(&l)) {
            closed.push(top);
            open.retain(|l| *l != top);
        }
        assert_eq!(closed, ORDER);
        assert_eq!(
            closed.iter().map(|l| format!("{l:?}")).collect::<Vec<_>>(),
            "Confirm Conflicts Rename New Class StockHelper Use Components Clone SoundCopy Palette StockSounds Compare Table Alert"
                .split(' ')
                .collect::<Vec<_>>()
        );
    }

    #[test]
    fn ap_dock_10_a_lower_layer_waits_for_the_ones_above_it() {
        let only = |a: &'static [Layer]| move |l: Layer| a.contains(&l);
        assert_eq!(top_layer(only(&[Layer::Table, Layer::Alert])), Some(Layer::Table));
        assert_eq!(top_layer(only(&[Layer::Compare, Layer::Table])), Some(Layer::Compare));
        assert_eq!(top_layer(only(&[Layer::StockSounds, Layer::Compare])), Some(Layer::StockSounds));
        assert_eq!(top_layer(only(&[Layer::Palette, Layer::StockSounds])), Some(Layer::Palette));
        assert_eq!(top_layer(only(&[Layer::Alert, Layer::Confirm])), Some(Layer::Confirm));
        assert_eq!(top_layer(only(&[])), None);
    }

    #[test]
    fn ap_dock_10_dialogs_and_the_palette_close_themselves_the_overlays_and_alert_the_window_does() {
        for l in ORDER {
            let own = matches!(l, Layer::StockSounds | Layer::Compare | Layer::Table | Layer::Alert);
            assert_eq!(l.holds_keyboard(), !own, "{l:?}");
        }
    }

    #[test]
    fn ap_shell_34_window_shortcuts_are_inert_while_a_dialog_is_open() {
        assert!(shortcuts_live(false));
        assert!(!shortcuts_live(true));
    }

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
    /// A table asked for while the filter's scan was still running (AP-TBL-03): the query it waits on, and the flag
    /// that drops the scan.
    pub table_wait: Option<(String, Arc<AtomicBool>)>,
    pub compare: Option<(Entity<CompareView>, Subscription)>,
    /// Stock sounds, the centre card (AP-SND-14): above compare, as 0.4.4 stacks it.
    pub sounds: Option<(Entity<crate::stock::sounds::SoundsView>, Subscription)>,
}

impl Overlays {
    /// Table mode, Compare or Stock sounds covers the card.
    pub fn any_open(&self) -> bool {
        self.table.is_some() || self.compare.is_some() || self.sounds.is_some()
    }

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

    /// Esc with the keyboard in the window itself: closes the top layer by [`ORDER`] and says whether it did. A dialog
    /// or the palette holds the keyboard and closes on its own Esc, so the window leaves it alone; What's new and
    /// About, popups, go first.
    pub(crate) fn dismiss_top_layer(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.close_popups(window, cx) {
            return true;
        }
        let dialog_open = titanium::overlay::is_dialog_open(window, cx);
        let alert = self.persist.read(cx).has_alerts();
        // Every dialog and the palette are one stack in the kit: any open one stands for the first of them.
        let top = top_layer(|l| match l {
            Layer::Confirm => dialog_open,
            Layer::StockSounds => self.overlays.sounds.is_some(),
            Layer::Compare => self.overlays.compare.is_some(),
            Layer::Table => self.overlays.table.is_some(),
            Layer::Alert => alert,
            _ => false,
        });
        match top {
            Some(Layer::StockSounds) => self.close_sounds(window, cx),
            Some(Layer::Compare) => self.close_compare(window, cx),
            Some(Layer::Table) => self.close_table(window, cx),
            Some(Layer::Alert) => {
                self.persist.update(cx, |p, cx| p.dismiss_top_alert(cx));
                cx.notify();
            }
            // A dialog or the palette: it holds the keyboard, and its own Esc closes it.
            Some(layer) if layer.holds_keyboard() => return false,
            _ => return false,
        }
        true
    }

    // ── Table mode ──────────────────────────────────────────────────────────

    /// Open results as table (AP-TBL-01): the Explorer's matches, or every asset with no query. Open N as table
    /// (AP-TBL-04): the selection, unless it holds a stock asset. A value-reading query over a big live install waits
    /// for its scan off the UI thread, then opens; a changed query drops it (AP-TBL-03).
    pub(crate) fn open_table(&mut self, selection: Option<Vec<RecordId>>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(document) = self.document.clone() else { return };
        if let Some(ids) = selection {
            if ids.iter().any(|&id| document.read(cx).store.is_stock(id)) {
                return;
            }
            self.show_table(ids, window, cx);
            return;
        }
        let (query, tokens) = self.explorer.read(cx).query_state();
        // Asking again while waiting scans on the spot, as 0.4.4 did.
        let asking_again = self.overlays.table_wait.as_ref().is_some_and(|(q, _)| *q == query);
        if let Some((_, cancel)) = self.overlays.table_wait.take() {
            cancel.store(true, Ordering::SeqCst);
        }
        let slow = {
            let doc = document.read(cx);
            !asking_again && palette_scan::wants_async(&tokens, doc.root.is_some(), doc.store.len())
        };
        if slow {
            self.wait_for_table_scan(query, tokens, window, cx);
            return;
        }
        let matches = self.explorer.read(cx).matches(cx);
        self.show_table(matches, window, cx);
    }

    /// Scans the corpus for `tokens` off the UI thread and opens the table when the hits land.
    fn wait_for_table_scan(&mut self, query: String, tokens: Vec<ap_model::query::QueryToken>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(document) = self.document.clone() else { return };
        let cancel = Arc::new(AtomicBool::new(false));
        self.overlays.table_wait = Some((query.clone(), cancel.clone()));
        self.set_note(model::WAITING.into(), cx);
        let groups = {
            let doc = document.read(cx);
            Arc::new(doc.store.scan_snapshot(&doc.problems))
        };
        let flag = cancel.clone();
        let work = cx.guarded_spawn(move || {
            let hits = palette_scan::scan_all(&groups, &tokens, &|| flag.load(Ordering::SeqCst))?;
            Some(hits.iter().map(|a| a.id).collect::<Vec<RecordId>>())
        });
        cx.spawn_in(window, async move |this, cx| {
            let Some(Some(ids)) = work.await else { return };
            this.update_in(cx, |this, window, cx| {
                let waiting = this.overlays.table_wait.as_ref().is_some_and(|(_, c)| Arc::ptr_eq(c, &cancel));
                // A different query meanwhile makes that request stale.
                if !waiting || cancel.load(Ordering::SeqCst) || this.explorer.read(cx).query_state().0 != query {
                    return;
                }
                this.overlays.table_wait = None;
                this.show_table(ids, window, cx);
            })
            .ok();
        })
        .detach();
    }

    fn show_table(&mut self, matches: Vec<RecordId>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(document) = self.document.clone() else { return };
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
            CompareEvent::Close => this.close_compare(window, cx),
        });
        compare.update(cx, |c, cx| c.focus(window, cx));
        self.overlays.compare = Some((compare, sub));
        cx.notify();
    }

    fn close_compare(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.overlays.compare.take().is_some() {
            self.refocus(window, cx);
            cx.notify();
        }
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
