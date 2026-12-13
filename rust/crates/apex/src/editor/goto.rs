//! What the palette asks of an open editor: its properties to jump to (`@`, AP-PAL-13, AP-EDT-25), and the Overrides
//! view a new derived asset opens on (AP-BRW-40).

use titanium::prelude::*;

use super::AssetEditor;
use super::deck::DeckLine;
use super::form::{self, View};

/// One property the palette's `@` lists: its label, its GDT key and the section it sits in.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PropertyChoice {
    pub label: String,
    pub key: String,
    pub section: String,
}

impl AssetEditor {
    /// The properties the deffile shows for the asset now (a hidden one can't be jumped to), in form order.
    pub fn property_choices(&self) -> Vec<PropertyChoice> {
        self.form
            .props
            .iter()
            .enumerate()
            .filter(|(i, _)| !self.states.get(*i).is_some_and(|s| s.hidden))
            .map(|(_, p)| PropertyChoice {
                label: super::parts::part_name(&p.def),
                key: p.def.key.clone(),
                section: self.form.sections.get(p.section).map(|s| s.name.clone()).unwrap_or_default(),
            })
            .collect()
    }

    /// Go to property (AP-EDT-25): shows the row, opening a folded section and clearing only the view or filter that
    /// hides it, and puts the keyboard in its editor. A row the deffile hides for the asset's values is not revealed.
    pub fn go_to_property(&mut self, key: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(i) = self.form.find(key) else { return };
        if self.states.get(i).is_none_or(|s| s.hidden) {
            return;
        }
        let own = self.own[i].clone();
        // An unset key asked for in the Set view joins it; the view stays.
        if self.view == View::Set && !self.states[i].held(own.as_deref()) {
            self.revealed.insert(i);
        }
        let state = &self.states[i];
        let mut relist = false;
        // The Surface filter gives way to a row it hides.
        if self.narrow.surface && !super::surface::is_surface(&self.form.props[i].def) {
            self.narrow.surface = false;
            relist = true;
        }
        if !form::passes(&self.form, i, state, own.as_deref(), self.view, "", self.revealed.contains(&i)) {
            self.view = View::All;
            relist = true;
        }
        // An extension section the filter names passes all its rows.
        if !form::matches_row(&self.form, i, state, form::query_for(&self.form, i, &self.query)) {
            self.filter.update(cx, |input, cx| input.set_value("", window, cx));
            self.filter_task = None;
            self.query.clear();
            relist = true;
        }
        if relist {
            self.relist(cx);
        }
        self.reveal(i, window, cx);
        // The row it landed on says so, once (a matrix's square: the editor under the grid).
        self.mark_arrival(i, cx);
        // A square of a matrix is picked, not typed in.
        let section = self.form.props[i].section;
        if let Some(grid) = self.form.sections[section].grid.clone()
            && matches!(self.line_of(i).and_then(|l| self.deck.get(l)), Some(DeckLine::Matrix(_)))
        {
            for r in 0..grid.rows.len() {
                for c in 0..grid.columns.len() {
                    if grid.key(r, c).is_some_and(|k| ap_gdt::edits::eq_ignore_case(k, key)) {
                        self.matrix_at.insert(section, (r, c));
                    }
                }
            }
            cx.notify();
            return;
        }
        // A few frames on: the palette has closed and given the window its keyboard back, and a row far down has been
        // scrolled to and drawn by then.
        self.focus_when_drawn(i, 40, window, cx);
    }

    /// Once the palette has closed and given the window its keyboard back, puts the keyboard in row `i`'s editor.
    fn focus_when_drawn(&mut self, i: usize, tries: usize, window: &mut Window, cx: &mut Context<Self>) {
        cx.spawn_in(window, async move |this, cx| {
            for _ in 0..tries {
                cx.background_executor().timer(std::time::Duration::from_millis(50)).await;
                let open = this.update_in(cx, |_, window, cx| titanium::overlay::is_dialog_open(window, cx));
                if matches!(open, Ok(false)) {
                    break;
                }
            }
            // The window's own refocus comes a tick after the dialog closes.
            cx.background_executor().timer(std::time::Duration::from_millis(50)).await;
            this.update_in(cx, |e, window, cx| {
                e.ensure_widget(i, window, cx);
                e.focus_widget(i, window, cx);
            })
            .ok();
        })
        .detach();
    }

    /// Go to reference (F12): opens the asset the focused (else the selected) reference row names. It lands on the asset
    /// as a whole, so no row there carries the arrival mark.
    pub(super) fn follow_focused(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(i) = self.focused_prop(window, cx).or(self.selected) else { return };
        let (def, state) = (&self.form.props[i].def, &self.states[i]);
        if def.kind != ap_gdf::PropertyKind::AssetRef || state.problem.is_some() || state.value.is_empty() {
            return;
        }
        if let Some(id) = self.document.read(cx).store.find_typed(&def.ref_type, &state.value) {
            cx.emit(super::EditorEvent::Open(id));
        }
    }

    /// Go to reference applies: the focused (else the selected) row is a reference whose value names an asset that is
    /// loaded (AP-CMD-27).
    pub fn can_follow_reference(&self, window: Option<&Window>, cx: &App) -> bool {
        let focused = window.and_then(|w| self.focused_prop(w, cx));
        let Some(i) = focused.or(self.selected) else { return false };
        let (Some(prop), Some(state)) = (self.form.props.get(i), self.states.get(i)) else { return false };
        prop.def.kind == ap_gdf::PropertyKind::AssetRef
            && state.problem.is_none()
            && !state.value.is_empty()
            && self.document.read(cx).store.find_typed(&prop.def.ref_type, &state.value).is_some()
    }

    /// The palette's `>` list of the asset's deffile buttons that can run now: (group, button, "Medal 4 → Add Item")
    /// (AP-CMD-50).
    pub fn palette_buttons(&self) -> Vec<(usize, usize, String)> {
        let mut out = Vec::new();
        for (g, row) in self.groups.iter().enumerate() {
            if !row.group.enabled {
                continue;
            }
            for (k, button) in row.group.buttons.iter().enumerate() {
                out.push((g, k, super::buttons::button_title(&row.group, &button.label)));
            }
        }
        out
    }

    /// Runs button `k` of group `g` as its click would (the palette's deffile button rows).
    pub fn press_button(&mut self, g: usize, k: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.run_button(g, k, window, cx);
    }

    /// After the palette opened this asset: the keyboard goes to the first field shown (AP-PAL-11).
    pub fn focus_first_field(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.focus_first_row(window, cx);
    }

    /// A new derived asset opens on what it overrides (empty until something changes).
    pub fn show_overrides(&mut self, cx: &mut Context<Self>) {
        if self.header.parent.is_some() {
            self.set_view(View::Overrides, cx);
        }
    }
}
