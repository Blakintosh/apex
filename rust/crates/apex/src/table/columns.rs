//! Columns ▾ (AP-TBL-12, -13): a filter over the type's properties, the shown ones first, up to 200, each a checkbox
//! that shows or hides its column at once. The filter is cleared and has the keyboard on every open.

use std::collections::HashSet;

use titanium::prelude::*;

use super::{TableView, model};

/// Opens the picker over the window.
pub fn open(table: Entity<TableView>, window: &mut Window, cx: &mut App) {
    let picker = table.read(cx).picker.clone();
    picker.update(cx, |input, cx| {
        input.set_value("", window, cx);
        input.focus(window, cx);
    });
    let scroll = UniformListScrollHandle::new();
    titanium::overlay::open_dialog(window, cx, move |_, cx| {
        let t = table.read(cx);
        let shown: HashSet<usize> = t.shown.iter().copied().collect();
        let query = t.picker.read(cx).value().to_string();
        let rows = model::picker_rows(&t.all.iter().map(|c| c.def.clone()).collect::<Vec<_>>(), &shown, &query);
        let items: Vec<(usize, SharedString, SharedString, bool)> = rows
            .iter()
            .map(|&i| {
                let def = &t.all[i].def;
                (i, def.label.clone().into(), format!("{} · {}", def.category, def.key).into(), shown.contains(&i))
            })
            .collect();
        let count = items.len();
        let table = table.clone();
        let list = VirtualList::new("column-choices", count, &scroll, move |range, _, _| {
            range
                .filter_map(|r| items.get(r).cloned())
                .map(|(i, label, detail, on)| {
                    let table = table.clone();
                    hstack()
                        .gap(Space::S2)
                        .pad_x(Space::S2)
                        .align(Align::Center)
                        .child(Checkbox::new(("column-choice", i), label, on).on_toggle(move |on, window, cx| {
                            table.update(cx, |t, cx| t.set_shown(i, on, window, cx));
                        }))
                        .child(spacer())
                        .child(text(Text::Caption, detail).fg(Fg::Subtle).truncate())
                        .into_any_element()
                })
                .collect()
        })
        .label("Columns")
        .height(ListHeight::Medium)
        .row_height(RowHeight::Single)
        .empty("No property matches.");
        let body = vstack().gap(Space::S2).child(SearchField::new(&t.picker).clear_on_escape()).child(list);
        DialogSpec::message("Columns", body, "Done").width(Width::Picker380)
    });
}
