//! Drawing table mode: the header (AP-TBL-06), the notice band (AP-TBL-05), the bulk bar (AP-TBL-15, -16) and the grid
//! (AP-TBL-09..11, -14, -22..24).

use std::rc::Rc;

use titanium::actions::{InputRedo, InputUndo};
use titanium::prelude::*;

use super::{TableEvent, TableView, model};
use crate::overlays::Dismiss;

/// A header as drawn: its column, label (with the sort glyph), key line, tooltip.
type Head = (usize, SharedString, Option<SharedString>, SharedString);

impl TableView {
    fn header_bar(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let this = cx.entity();
        let columns = Button::new("table-columns", "Columns")
            .icon(Icon::ChevronDown)
            .kind(ButtonKind::Ghost)
            .size(ControlSize::Compact)
            .tooltip("Show or hide columns")
            .on_click(move |_, window, cx| super::columns::open(this.clone(), window, cx));
        let this = cx.entity();
        let close = Button::new("table-close", "Close")
            .size(ControlSize::Compact)
            .tooltip("Close table mode (Esc)")
            .on_click(move |_, _, cx| this.update(cx, |_, cx| cx.emit(TableEvent::Close)));
        hstack()
            .gap(Space::S2)
            .pad_x(Space::S4)
            .pad_y(Space::S3)
            .align(Align::Center)
            .child(text(Text::Subhead, "Table"))
            .children(crate::explorer::kind_of(&self.type_name).map(|k| Dot::kind("table-type", k, self.type_name.clone())))
            .child(Badge::new(self.type_name.clone()))
            .child(text(Text::Body, model::summary(self.rows.len(), &self.type_name, self.shown.len())).fg(Fg::Muted))
            .child(spacer())
            .child(columns)
            .child(close)
    }

    fn notice_band(&self) -> Option<impl IntoElement + use<>> {
        let notice = model::notice(self.rows.len(), self.total, &self.type_name, self.other_types)?;
        Some(vstack().pad_x(Space::S4).pad_y(Space::S1).child(Banner::new("table-notice", Intent::Accent, Icon::Info, notice)))
    }

    /// "Select rows to set one value on all of them.", or "Set [column ▾] to [value] [Apply…]" (AP-TBL-15).
    fn bulk_bar(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        // The bar keeps the height of a row of fields, so the grid never moves when the first row is ticked.
        let mut bar =
            hstack().gap(Space::S2).pad_x(Space::S4).pad_y(Space::S1).align(Align::Center).min_height(ControlSize::Large);
        if self.selected.is_empty() {
            return bar.child(text(Text::Body, model::BULK_HINT).fg(Fg::Subtle));
        }
        bar = bar
            .child(text(Text::Body, "Set").fg(Fg::Muted))
            .child(vstack().width(Width::FieldShort).child(self.bulk_columns.clone()))
            .child(text(Text::Body, "to").fg(Fg::Muted));
        if let (Some(column), Some(built)) = (self.bulk_column, self.bulk.as_mut()) {
            let def = self.all[column].def.clone();
            let look = crate::cells::Look::default();
            if built.shown.as_ref().map(|s| s.0.as_str()) != Some(self.bulk_value.as_str()) {
                crate::cells::sync(&built.cell, &def, &self.bulk_value, &look, window, cx);
                built.shown = Some((self.bulk_value.clone(), false));
            }
            let this = cx.entity();
            let editor = crate::cells::element(&built.cell, ("bulk-toggle", 0), &self.bulk_value, &look, move |on, window, cx| {
                let value = if on { "1" } else { "0" }.to_owned();
                this.update(cx, |t, cx| t.bulk_edited(crate::cells::CellOutcome::Write { value, continuous: false }, window, cx));
            });
            bar = bar.child(vstack().width(Width::FieldMedium).child(editor));
            if let Some(problem) = &self.bulk_problem {
                bar = bar.child(text(Text::Body, "⚠").intent(Intent::Danger).tooltip(problem.clone()));
            }
        }
        let mut apply = Button::new("bulk-apply", model::apply_label(self.selected.len())).kind(ButtonKind::Primary).size(ControlSize::Compact);
        apply = match self.apply_blocked() {
            Some(reason) => apply.disabled(reason),
            None => {
                let this = cx.entity();
                apply.on_click(move |_, _, cx| this.update(cx, |t, cx| t.apply(cx)))
            }
        };
        bar.child(apply)
    }

    fn grid(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let widths: Vec<f32> = self.shown.iter().map(|&c| model::width_of(&self.all[c].def)).collect();
        let heads: Rc<Vec<Head>> = Rc::new(
            self.shown
                .iter()
                .map(|&c| {
                    let def = &self.all[c].def;
                    let glyph = self.sort.filter(|(s, _)| *s == c).map(|(_, d)| model::sort_glyph(d));
                    let label: SharedString = match glyph {
                        Some(g) => format!("{} {g}", def.label).into(),
                        None => def.label.clone().into(),
                    };
                    let key = model::shows_key(def).then(|| SharedString::from(def.key.clone()));
                    (c, label, key, model::column_tip(def).into())
                })
                .collect(),
        );
        let selected: Rc<Vec<bool>> = Rc::new(self.rows.iter().map(|id| self.selected.contains(id)).collect());
        let all = model::all_selected(self.selected.len(), self.rows.len());
        let this = cx.entity();
        let mut select_all = Checkbox::new("table-select-all", "Select all rows", all == Some(true))
            .label_hidden()
            .on_toggle(move |_, _, cx| this.update(cx, |t, cx| t.toggle_all(cx)));
        if all.is_none() {
            select_all = select_all.mixed();
        }
        let lead_header = hstack()
            .gap(Space::S2)
            .align(Align::Center)
            .child(select_all)
            .child(text(Text::BodyStrong, "Asset"));
        let (header_this, lead_this, cell_this) = (cx.entity(), cx.entity(), cx.entity());
        let kind = crate::explorer::kind_of(&self.type_name);
        let type_name: SharedString = self.type_name.clone().into();
        let marks_this = cx.entity();
        let selected_rows = selected.clone();
        // Each cell is named "<column>: <value>" (AP-TBL-34).
        let names_this = cx.entity();
        let names: Rc<Vec<(usize, SharedString)>> =
            Rc::new(self.shown.iter().map(|&c| (c, SharedString::from(self.all[c].def.label.clone()))).collect());
        DataGrid::new("table-grid", "Table", &self.grid, self.rows.len(), model::ASSET_WIDTH, widths)
            .row_height(model::ROW_HEIGHT)
            .header_height(model::HEADER_HEIGHT)
            .lead_header(lead_header)
            .header(move |i, _, _| {
                let Some((column, label, key, tip)) = heads.get(i).cloned() else { return text(Text::Body, "").into_any_element() };
                let this = header_this.clone();
                vstack()
                    .align(Align::Start)
                    .child(
                        Button::new(("sort", column), label)
                            .kind(ButtonKind::Ghost)
                            .size(ControlSize::Compact)
                            .tooltip(tip)
                            .on_click(move |_, _, cx| this.update(cx, |t, cx| t.sort_by(column, cx))),
                    )
                    .children(key.map(|k| hstack().pad_x(Space::S2).child(text(Text::MonoSmall, k).fg(Fg::Subtle).truncate())))
                    .into_any_element()
            })
            .lead(move |r, _, cx| {
                let t = lead_this.read(cx);
                let Some(&id) = t.rows.get(r) else { return text(Text::Body, "").into_any_element() };
                let name = t.name(id);
                let on = selected.get(r).copied().unwrap_or(false);
                let this = lead_this.clone();
                hstack()
                    .gap(Space::S2)
                    .align(Align::Center)
                    .child(
                        Checkbox::new(("row-select", r), format!("Select {name}"), on)
                            .label_hidden()
                            .on_toggle(move |on, _, cx| this.update(cx, |t, cx| t.toggle_row(id, on, cx))),
                    )
                    .children(kind.map(|k| Dot::kind(("row-type", r), k, type_name.clone())))
                    .child(text(Text::Mono, name.clone()).truncate().tooltip(name))
                    .into_any_element()
            })
            .cell(move |r, i, window, cx| {
                cell_this.update(cx, |t, cx| match t.shown.get(i).copied() {
                    Some(column) => t.cell_element(r, column, window, cx),
                    None => text(Text::Body, "").into_any_element(),
                })
            })
            .selected(move |r| selected_rows.get(r).copied().unwrap_or(false))
            .cell_marks(move |r, i, cx| {
                let t = marks_this.read(cx);
                t.shown.get(i).map(|&c| t.marks_at(r, c)).unwrap_or_default()
            })
            .cell_names(move |r, i, cx| {
                let Some((column, label)) = names.get(i).cloned() else { return SharedString::default() };
                let t = names_this.read(cx);
                let value = t.rows.get(r).map(|&id| t.value_of(id, column, cx).0).unwrap_or_default();
                format!("{label}: {value}").into()
            })
    }
}

impl Render for TableView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let header = self.header_bar(cx);
        let notice = self.notice_band();
        let bulk = self.bulk_bar(window, cx);
        let grid = self.grid(cx);
        let this = cx.entity();
        let (undo, redo, walk) = (cx.entity(), cx.entity(), cx.entity());
        key_scope("TableView", &self.focus)
            // Ctrl+Z / Ctrl+Y in a cell's field are the table's (AP-TBL-20), not the field's own text undo.
            .capture_action(move |_: &InputUndo, window, cx| {
                cx.stop_propagation();
                undo.update(cx, |t, cx| t.history(true, window, cx));
            })
            .capture_action(move |_: &InputRedo, window, cx| {
                cx.stop_propagation();
                redo.update(cx, |t, cx| t.history(false, window, cx));
            })
            // Esc closes the table when it has the keyboard itself; inside a cell it first throws away typing (a text
            // cell goes back to its value), and past that Esc is the cell's or list's own.
            .on_action(move |_: &Dismiss, window, cx| {
                if this.read(cx).focus.is_focused(window) {
                    this.update(cx, |_, cx| cx.emit(TableEvent::Close));
                } else if !this.update(cx, |t, cx| t.escape(window, cx)) {
                    cx.propagate();
                }
            })
            // Tab walks the cells (AP-TBL-26).
            .on_key_down(move |event, window, cx| {
                if event.keystroke.key == "tab" && !event.keystroke.modifiers.control && !event.keystroke.modifiers.alt {
                    let back = event.keystroke.modifiers.shift;
                    if walk.update(cx, |t, cx| t.tab(back, window, cx)) {
                        cx.stop_propagation();
                    }
                }
            })
            .child(
                Card::new()
                    .grow()
                    .child(header)
                    .children(notice)
                    .child(bulk)
                    .child(vstack().grow().child(grid)),
            )
    }
}
