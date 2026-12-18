//! The views that cover the editor area: compare and Stock sounds (AP-DOCK-10). Each is opened by a command, closes on
//! Close or Esc, and while open takes Ctrl+Z / Ctrl+Y (AP-UNDO-13): compare's on its base asset (AP-UNDO-18), the
//! table's on its own stack (AP-UNDO-19). As in 0.4.4 the table is asked first, then compare.


use ap_model::record::RecordId;
use titanium::actions::{KeyBinding, gpui};
use titanium::prelude::*;

use crate::commands::Command;
use crate::compare::{CompareEvent, CompareView};
use crate::workbench::Workbench;

gpui::actions!(apex_overlay, [Dismiss, DismissLayer]);

/// Esc closes the overlay that has the keyboard; with the keyboard anywhere else in the window it closes the top layer
/// in 0.4.4's order (AP-DOCK-10).
pub fn bind(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("escape", DismissLayer, Some("Workbench")),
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
    Alert,
}

/// Esc's order: the first of these that is open is the one it closes.
pub const ORDER: [Layer; 14] = [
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
    Layer::Alert,
];

impl Layer {
    /// A dialog or the palette: it holds the keyboard itself and closes on its own Esc (its guard and busy rules with
    /// it), so the window leaves it be.
    pub fn holds_keyboard(self) -> bool {
        !matches!(self, Layer::StockSounds | Layer::Compare | Layer::Alert)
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
            "Confirm Conflicts Rename New Class StockHelper Use Components Clone SoundCopy Palette StockSounds Compare Alert"
                .split(' ')
                .collect::<Vec<_>>()
        );
    }

    #[test]
    fn ap_dock_10_a_lower_layer_waits_for_the_ones_above_it() {
        let only = |a: &'static [Layer]| move |l: Layer| a.contains(&l);
        assert_eq!(top_layer(only(&[Layer::Compare, Layer::Alert])), Some(Layer::Compare));
        assert_eq!(top_layer(only(&[Layer::StockSounds, Layer::Compare])), Some(Layer::StockSounds));
        assert_eq!(top_layer(only(&[Layer::Palette, Layer::StockSounds])), Some(Layer::Palette));
        assert_eq!(top_layer(only(&[Layer::Alert, Layer::Confirm])), Some(Layer::Confirm));
        assert_eq!(top_layer(only(&[])), None);
    }

    #[test]
    fn ap_dock_10_dialogs_and_the_palette_close_themselves_the_overlays_and_alert_the_window_does() {
        for l in ORDER {
            let own = matches!(l, Layer::StockSounds | Layer::Compare | Layer::Alert);
            assert_eq!(l.holds_keyboard(), !own, "{l:?}");
        }
    }

    #[test]
    fn ap_shell_34_window_shortcuts_are_inert_while_a_dialog_is_open() {
        assert!(shortcuts_live(false));
        assert!(!shortcuts_live(true));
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
    pub compare: Option<(Entity<CompareView>, Subscription)>,
    /// Stock sounds, the centre card (AP-SND-14): above compare, as 0.4.4 stacks it.
    pub sounds: Option<(Entity<crate::stock::sounds::SoundsView>, Subscription)>,
}

impl Overlays {
    /// Compare or Stock sounds covers the card.
    pub fn any_open(&self) -> bool {
        self.compare.is_some() || self.sounds.is_some()
    }

    /// The element drawn instead of the editor, when one is open.
    pub fn element(&self) -> Option<AnyElement> {
        if let Some((s, _)) = &self.sounds {
            return Some(vstack().grow().child(s.clone()).into_any_element());
        }
        self.compare.as_ref().map(|(c, _)| vstack().grow().child(c.clone()).into_any_element())
    }
}

impl Workbench {
    /// Runs `command` on an open overlay; true when it did (Undo and Redo while one is open).
    pub(crate) fn run_in_overlay(&mut self, command: Command, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if !matches!(command, Command::Undo | Command::Redo) {
            return false;
        }
        let undo = command == Command::Undo;
        // Compare takes Undo and Redo for its base asset while it is open (AP-UNDO-13).
        let Some((compare, _)) = &self.overlays.compare else { return false };
        compare.update(cx, |c, cx| c.history(undo, window, cx));
        true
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
        history_live(self.overlays.compare.is_some(), record, placement)
    }

    /// Esc with the keyboard in the window itself: closes the top layer by [`ORDER`] and says whether it did. A dialog
    /// or the palette holds the keyboard and closes on its own Esc, so the window leaves it alone (What's new and About
    /// are dialogs).
    pub(crate) fn dismiss_top_layer(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let dialog_open = titanium::overlay::is_dialog_open(window, cx);
        let alert = self.persist.read(cx).has_alerts();
        // Every dialog and the palette are one stack in the kit: any open one stands for the first of them.
        let top = top_layer(|l| match l {
            Layer::Confirm => dialog_open,
            Layer::StockSounds => self.overlays.sounds.is_some(),
            Layer::Compare => self.overlays.compare.is_some(),
            Layer::Alert => alert,
            _ => false,
        });
        match top {
            Some(Layer::StockSounds) => self.close_sounds(window, cx),
            Some(Layer::Compare) => self.close_compare(window, cx),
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
