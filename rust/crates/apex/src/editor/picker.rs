//! Add property (AP-PROP-30): the properties the asset holds no value for, in form order with where each sits; picking
//! one brings it into the Set view and puts the keyboard on it.

use titanium::prelude::*;

use super::AssetEditor;
use super::form::{self, View};

struct AddProperty {
    editor: WeakEntity<AssetEditor>,
    /// The last list shown: (property, where it sits).
    rows: Vec<(usize, String)>,
    query: String,
}

impl PaletteSource for AddProperty {
    fn items(&mut self, query: &str, cx: &mut App) -> Vec<PaletteItem> {
        self.query = query.trim().to_lowercase();
        let Some(editor) = self.editor.upgrade() else { return Vec::new() };
        let e = editor.read(cx);
        let own_of = |i: usize| e.own[i].clone();
        self.rows = form::unset_rows(&e.form, &e.states, &own_of, &e.revealed, &self.query);
        self.rows
            .iter()
            .map(|(i, place)| PaletteItem {
                title: e.form.props[*i].def.label.clone().into(),
                detail: place.clone().into(),
                ..Default::default()
            })
            .collect()
    }

    fn run(&mut self, index: usize, window: &mut Window, cx: &mut App) {
        let Some(&(i, _)) = self.rows.get(index) else { return };
        if let Some(editor) = self.editor.upgrade() {
            editor.update(cx, |e, cx| e.add_property(i, window, cx));
        }
    }

    fn placeholder(&self) -> SharedString {
        "Find a property".into()
    }

    fn label(&self) -> SharedString {
        "Add property".into()
    }

    fn footer(&self, _: &str, items: &[PaletteItem]) -> SharedString {
        if items.is_empty() {
            form::unset_empty_text(&self.query).into()
        } else {
            "Enter or click to add · ↑/↓ to move · Esc to close".into()
        }
    }
}

/// Opens the Add property list over the window.
pub fn open(editor: Entity<AssetEditor>, window: &mut Window, cx: &mut App) {
    let source = cx.new(|_| AddProperty { editor: editor.downgrade(), rows: Vec::new(), query: String::new() });
    titanium::overlay::open_palette(source, window, cx);
}

impl AssetEditor {
    /// A property picked in Add property: the Set view, with it revealed and its editor focused.
    fn add_property(&mut self, i: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.revealed.insert(i);
        if self.view != View::Set {
            self.view = View::Set;
            self.relist(cx);
        } else {
            let before = std::mem::take(&mut self.lines);
            self.lines = self.compute_lines();
            self.splice_lines(&before);
        }
        self.reveal(i, window, cx);
        self.ensure_widget(i, window, cx);
        self.focus_widget(i, window, cx);
    }
}
