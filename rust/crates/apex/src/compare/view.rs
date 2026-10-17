//! Drawing compare: the header with Differences only, the add-a-column search with its matches, the grid (a property
//! column, the base, a column per compared asset with its difference count and ✕) and the ◀ footer.

use std::rc::Rc;

use titanium::actions::gpui::{InteractiveElement as _, div};
use titanium::actions::{InputEscape, InputMoveDown, InputMoveUp, InputRedo, InputUndo};
use titanium::actions::Focusable as _;
use titanium::prelude::*;

use super::{CompareEvent, CompareView, model};
use crate::overlays::Dismiss;

/// One cell as drawn: the value shown, whether inherited, whether it differs from the base (◀ shows).
type CellLook = (SharedString, bool, bool);
/// One row as drawn: label, key, the key's index, a cell per column.
type Line = (SharedString, SharedString, usize, Vec<CellLook>);

impl CompareView {
    fn header_bar(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let base = self.base_name(cx);
        let this = cx.entity();
        let diff_only = Checkbox::new("compare-diff-only", "Differences only", self.diff_only)
            .on_toggle(move |on, _, cx| this.update(cx, |c, cx| c.set_diff_only(on, cx)));
        let this = cx.entity();
        let close = Button::new("compare-close", "Close")
            .size(ControlSize::Compact)
            .tooltip("Close compare (Esc)")
            .on_click(move |_, _, cx| this.update(cx, |_, cx| cx.emit(CompareEvent::Close)));
        hstack()
            .gap(Space::S2)
            .pad_x(Space::S4)
            .pad_y(Space::S3)
            .align(Align::Center)
            .child(text(Text::Subhead, "Compare"))
            .child(text(Text::Mono, base.clone()).truncate().tooltip(base))
            .child(spacer())
            .child(diff_only)
            .child(close)
    }

    /// "Add an asset to compare", and the assets it matches under it while typing (AP-CMP-03).
    fn add_bar(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let mut bar = vstack().gap(Space::S1).pad_x(Space::S4).pad_y(Space::S1).child(
            hstack().gap(Space::S2).align(Align::Center).child(vstack().width(Width::FieldMedium).child(TextField::new(&self.add).mono())),
        );
        if !self.matches.is_empty() {
            let doc = self.document.read(cx);
            let rows: Rc<Vec<(SharedString, SharedString)>> = Rc::new(
                self.matches
                    .iter()
                    .map(|&id| {
                        let rec = doc.store.record(id);
                        let gdt = doc.store.gdt(rec.gdt()).file_name().to_owned();
                        (SharedString::from(rec.name().to_owned()), SharedString::from(gdt))
                    })
                    .collect(),
            );
            let (at, matches) = (self.at, self.matches.clone());
            let this = cx.entity();
            let list = VirtualList::new("compare-matches", rows.len(), &self.matches_scroll, move |range, _, _| {
                range
                    .map(|i| {
                        let (name, gdt) = rows[i].clone();
                        let (this, id) = (this.clone(), matches[i]);
                        ListRow::new(("compare-match", i), name)
                            .mono()
                            .compact()
                            .detail(gdt)
                            .selected(at == Some(i))
                            .on_click(move |window, cx| this.update(cx, |c, cx| c.add_column(id, window, cx)))
                            .into_any_element()
                    })
                    .collect()
            })
            .label("Assets to compare")
            .height(ListHeight::Short);
            // The box takes focus on a click, so the search keeps it (AP-DOCK-05).
            let boxed = div().id("compare-matches-box").track_focus(&self.list_focus).child(vstack().width(Width::Picker430).child(list));
            bar = bar.child(boxed);
        }
        bar
    }

    fn grid(&mut self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let doc = self.document.read(cx);
        let n = self.columns.len() + 1;
        let width = model::column_width(self.grid.viewport_width(), n);
        let names: Vec<SharedString> = std::iter::once(self.base)
            .chain(self.columns.iter().copied())
            .map(|id| SharedString::from(doc.store.record(id).name().to_owned()))
            .collect();
        let base_name = names[0].clone();
        let heads: Rc<Vec<(SharedString, Option<SharedString>)>> = Rc::new(
            names
                .iter()
                .enumerate()
                .map(|(i, name)| (name.clone(), (i > 0).then(|| SharedString::from(model::diff_text(self.counts[i - 1])))))
                .collect(),
        );
        // What each row shows, worked out once per rebuild of the frame: label, key, then a cell per column.
        let lines: Rc<Vec<Line>> = Rc::new(
            self.rows
                .iter()
                .map(|row| {
                    let key = &self.keys[row.key];
                    let mut cells = vec![(model::shown(key, &row.base.value).into(), row.base.inherited, false)];
                    cells.extend(row.cells.iter().map(|(v, d)| (model::shown(key, &v.value).into(), v.inherited, *d)));
                    (key.label.clone().into(), key.key.clone().into(), row.key, cells)
                })
                .collect(),
        );
        let columns = self.columns.clone();
        let (header_this, cell_this) = (cx.entity(), cx.entity());
        let lead_lines = lines.clone();
        DataGrid::new("compare-grid", "Compare", &self.grid, self.rows.len(), model::PROPERTY_WIDTH, vec![width; n])
            .row_height(32.)
            .header_height(44.)
            .lead_header(text(Text::BodyStrong, "Property"))
            .header(move |c, _, _| {
                let Some((name, diffs)) = heads.get(c).cloned() else { return text(Text::Body, "").into_any_element() };
                let mut top = hstack().gap(Space::S1).align(Align::Center).child(text(Text::Mono, name.clone()).truncate().tooltip(name));
                if c > 0 {
                    let (this, id) = (header_this.clone(), columns[c - 1]);
                    top = top.child(spacer()).child(
                        IconButton::new(("compare-remove", c), Icon::Close, "Remove from comparison")
                            .size(ControlSize::Compact)
                            .on_click(move |_, _, cx| this.update(cx, |v, cx| v.remove_column(id, cx))),
                    );
                }
                let caption = diffs.unwrap_or_else(|| "Base".into());
                vstack().child(top).child(text(Text::Caption, caption).fg(Fg::Subtle)).into_any_element()
            })
            .lead(move |r, _, _| {
                let Some((label, key, _, _)) = lead_lines.get(r).cloned() else { return text(Text::Body, "").into_any_element() };
                hstack()
                    .gap(Space::S2)
                    .align(Align::Center)
                    .child(text(Text::Body, label.clone()).truncate().tooltip(label))
                    .child(text(Text::MonoSmall, key).fg(Fg::Subtle).truncate())
                    .into_any_element()
            })
            .cell(move |r, c, _, _| {
                let Some((_, _, key, cells)) = lines.get(r) else { return text(Text::Body, "").into_any_element() };
                let Some((value, inherited, differs)) = cells.get(c).cloned() else { return text(Text::Body, "").into_any_element() };
                let mut value_text = text(Text::Mono, value.clone()).truncate();
                value_text = if inherited {
                    value_text.fg(Fg::Subtle).tooltip(model::INHERITED_TIP)
                } else {
                    value_text.tooltip(value)
                };
                if differs {
                    value_text = value_text.intent(Intent::Caution);
                }
                let mut cell = hstack().gap(Space::S1).align(Align::Center);
                if differs {
                    let (this, key, column) = (cell_this.clone(), *key, c - 1);
                    cell = cell.child(
                        IconButton::new(("compare-take", r * 1000 + c), Icon::ArrowLeft, format!("Copy into {base_name}"))
                            .size(ControlSize::Compact)
                            .on_click(move |_, _, cx| this.update(cx, |v, cx| v.take(key, column, cx))),
                    );
                }
                cell.child(value_text).into_any_element()
            })
            .empty(model::EMPTY)
    }
}

impl Render for CompareView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.ensure_rows(cx);
        let header = self.header_bar(cx);
        let add = self.add_bar(cx);
        let grid = self.grid(cx);
        let add_focus = self.add.read(cx).focus_handle(cx);
        let (dismiss, escape, up, down) = (cx.entity(), cx.entity(), cx.entity(), cx.entity());
        let (f1, f2, f3) = (add_focus.clone(), add_focus.clone(), add_focus);
        let (undo, redo) = (cx.entity(), cx.entity());
        key_scope("CompareView", &self.focus)
            // Ctrl+Z / Ctrl+Y act on the base even with the keyboard in the search box (AP-UNDO-18).
            .capture_action(move |_: &InputUndo, window, cx| {
                cx.stop_propagation();
                undo.update(cx, |c, cx| c.history(true, window, cx));
            })
            .capture_action(move |_: &InputRedo, window, cx| {
                cx.stop_propagation();
                redo.update(cx, |c, cx| c.history(false, window, cx));
            })
            // Esc closes compare when it has the keyboard itself; inside a control, Esc is the control's.
            .on_action(move |_: &Dismiss, window, cx| {
                if dismiss.read(cx).focus.is_focused(window) {
                    dismiss.update(cx, |_, cx| cx.emit(CompareEvent::Close));
                } else {
                    cx.propagate();
                }
            })
            .on_action(move |_: &InputEscape, window, cx| {
                if f1.is_focused(window) {
                    escape.update(cx, |c, cx| c.escape(window, cx));
                } else {
                    cx.propagate();
                }
            })
            .on_action(move |_: &InputMoveUp, window, cx| {
                if f2.is_focused(window) {
                    up.update(cx, |c, cx| c.move_highlight(false, cx));
                } else {
                    cx.propagate();
                }
            })
            .on_action(move |_: &InputMoveDown, window, cx| {
                if f3.is_focused(window) {
                    down.update(cx, |c, cx| c.move_highlight(true, cx));
                } else {
                    cx.propagate();
                }
            })
            .child(
                Card::new()
                    .grow()
                    .child(header)
                    .child(add)
                    .child(vstack().grow().child(grid))
                    .child(vstack().pad_x(Space::S4).pad_y(Space::S2).child(text(Text::Caption, model::FOOTER).fg(Fg::Subtle))),
            )
    }
}
