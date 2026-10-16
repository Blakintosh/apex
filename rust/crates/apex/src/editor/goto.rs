//! What the palette asks of an open editor: its properties to jump to (`@`, AP-PAL-13, AP-EDT-25), and the Overrides
//! view a new derived asset opens on (AP-BRW-40).

use titanium::prelude::*;

use super::AssetEditor;
use super::form::View;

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
                label: p.def.label.clone(),
                key: p.def.key.clone(),
                section: self.form.sections.get(p.section).map(|s| s.name.clone()).unwrap_or_default(),
            })
            .collect()
    }

    /// Brings the property `key` into view and selects it (Go to property).
    pub fn go_to_property(&mut self, key: &str, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(i) = self.form.find(key) {
            self.reveal(i, window, cx);
        }
    }

    /// A new derived asset opens on what it overrides (empty until something changes).
    pub fn show_overrides(&mut self, cx: &mut Context<Self>) {
        if self.header.parent.is_some() {
            self.set_view(View::Overrides, cx);
        }
    }
}
