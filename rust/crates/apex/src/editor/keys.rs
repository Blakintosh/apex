//! The form's keyboard: ↑/↓ walking between rows (AP-EDT-24), Esc putting typed text back (AP-PROP-03) and what
//! Ctrl+Z means inside a field (AP-UNDO-14). Controls that use ↑/↓ themselves (a dropdown, an open suggestion list,
//! a typed number, a line list between its items) never let them reach here.

use titanium::actions::{FocusHandle, Focusable as _};
use titanium::prelude::*;

use super::AssetEditor;
use super::deck::{self, DeckLine};
use super::widgets::Widget;

impl AssetEditor {
    /// Property `i`'s editor's focus handle, including switches in a flag grid.
    pub(super) fn widget_focus(&self, i: usize, cx: &App) -> Option<FocusHandle> {
        if self.parts.contains_key(&i) {
            return self.first_part_focus(i, cx);
        }
        Some(match self.widgets.get(&i)? {
            Widget::Number(f) => f.read(cx).focus_handle(cx),
            Widget::Choice(f, _) => f.read(cx).focus_handle(cx),
            Widget::Ref(f) => f.read(cx).focus_handle(cx),
            Widget::Text(f) => f.read(cx).focus_handle(cx),
            Widget::File(f) => f.read(cx).focus_handle(cx),
            Widget::Suggest(f) => f.read(cx).focus_handle(cx),
            Widget::Color(f) => f.read(cx).focus_handle(cx),
            Widget::Lines(f, _) => f.read(cx).focus_handle(cx),
            Widget::Slots(f) => f.read(cx).focus_handle(cx),
            Widget::Toggle(handle) => handle.clone(),
        })
    }

    /// The property whose editor holds the keyboard.
    pub(super) fn focused_prop(&self, window: &Window, cx: &App) -> Option<usize> {
        if let Some((p, _)) = self.focused_part(window, cx) {
            return Some(p);
        }
        self.widgets.iter().find_map(|(&i, w)| {
            let held = match w {
                Widget::Lines(f, _) => f.read(cx).has_focus(window, cx),
                Widget::Slots(f) => f.read(cx).has_focus(window, cx),
                Widget::Toggle(h) => h.contains_focused(window, cx),
                _ => self.widget_focus(i, cx).is_some_and(|h| h.contains_focused(window, cx)),
            };
            held.then_some(i)
        })
    }

    /// ↓ (or ↑) from the focused row to the next row whose editor can take the keyboard. A vector keeps its component.
    /// False when nothing moved, so the key goes on.
    pub(super) fn walk_rows(&mut self, down: bool, window: &mut Window, cx: &mut Context<Self>) -> bool {
        // A value in parts walks its parts first.
        if let Some((p, k)) = self.focused_part(window, cx)
            && self.walk_part(p, k, down, window, cx)
        {
            return true;
        }
        let Some(current) = self.focused_prop(window, cx) else { return false };
        let Some(from) = self.line_of(current) else { return false };
        // Which box of a vector, or which row of a row of LOD cards.
        let mut component = self.deck.get(from).map_or(0, |l| deck::component_of(l, current));
        let mut from = from;
        loop {
            // A record table owns the arrows; a disabled row can't take the keyboard.
            let table = |p: usize| self.form.props[p].ext.is_some_and(|s| s.list);
            let Some((k, p)) = deck::walk_target(&self.deck, from, component, down, &table) else { return false };
            from = k;
            // In a row of cards the walk goes on from the row it reached; a vector keeps the box it came with.
            if let Some(line @ DeckLine::LodRow(_)) = self.deck.get(k) {
                component = deck::component_of(line, p);
            }
            self.list.reveal(k);
            self.ensure_widget(p, window, cx);
            if self.states[p].disabled || self.widget_focus(p, cx).is_none() {
                continue;
            }
            self.focus_widget(p, window, cx);
            if !down && self.parts.contains_key(&p) {
                self.focus_last_part(p, window, cx);
            }
            return true;
        }
    }

    /// Esc in a plain text field with typing in it: the stored value comes back, the caret at its end.
    pub(super) fn revert_typing(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let inputs: Vec<(usize, Entity<TextInput>)> = self
            .widgets
            .iter()
            .filter_map(|(&i, w)| match w {
                Widget::Text(f) => Some((i, f.clone())),
                _ => None,
            })
            .collect();
        for (i, input) in inputs {
            let focused = input.read(cx).focus_handle(cx).is_focused(window);
            if focused && input.read(cx).value() != self.states[i].value.as_str() {
                let value = self.states[i].value.clone();
                input.update(cx, |input, cx| input.set_value(value, window, cx));
                return true;
            }
        }
        self.widgets
            .values()
            .filter_map(|w| match w {
                Widget::File(f) => Some(f),
                _ => None,
            })
            .any(|f| f.update(cx, |f, cx| f.discard_typing(window, cx)))
    }
}
