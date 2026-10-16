//! Record tables in the form (AP-TBL-35..57): an extension's `wtKick#` list drawn as a `RecordTable` whose cells are
//! the form's own editors. The whole table is one value (its rows joined), so a cell edit, an added, removed, moved
//! or pasted row is one write through `write_extension`: one undo step, one journal entry. ap-ext's `table` and
//! `records` hold the rules (new rows, pasting, problems, words); this is the keyboard and the drawing.

use std::collections::HashMap;

use ap_ext::manifest::{DisplayColumn, RecordList};
use ap_ext::{records, table};
use ap_gdf::{PropertyDef, PropertyKind};
use titanium::prelude::*;

use super::{AssetEditor, EditorEvent};
use crate::cells::{self, Cell, CellOutcome, Look};

/// One record table's view state.
#[derive(Default)]
pub(super) struct Records {
    scroll: HScroll,
    cells: HashMap<(usize, usize), Built>,
    /// Rows marked with Shift+↑↓: where the marking started and where it is now.
    marks: Option<(usize, usize)>,
    /// The keyboard goes to this cell once it is drawn (after a row was added, moved or removed).
    pending: Option<(usize, usize)>,
}

struct Built {
    cell: Cell,
    _sub: Option<Subscription>,
    shown: Option<String>,
}

impl Records {
    fn marked(&self) -> Option<(usize, usize)> {
        self.marks.map(|(a, b)| (a.min(b), a.max(b)))
    }
}

/// A column's width (AP-TBL-38): its longest value (or option) at 7.3 px a character, within its kind's bounds, and
/// at least its title's (6.6 px a character + 10, at most 160), plus a 4 px gap.
pub fn column_width(def: &PropertyDef, values: &[String], title: &str) -> f32 {
    let mut longest = values.iter().map(|v| v.chars().count()).max().unwrap_or(0);
    if def.kind == PropertyKind::Choice {
        let labels = def.choice_labels.as_ref().unwrap_or(&def.choices);
        longest = longest.max(labels.iter().map(|l| l.chars().count()).max().unwrap_or(0));
    }
    let content = longest as f32 * 7.3;
    let fit = match def.kind {
        PropertyKind::Toggle => 76.,
        PropertyKind::Choice => (content + 40.).clamp(64., 220.),
        PropertyKind::Number => (content + 40.).clamp(64., 140.),
        PropertyKind::AssetRef => (content + 56.).clamp(140., 300.),
        PropertyKind::Text => (content + 20.).clamp(90., 280.),
    };
    let title = (title.chars().count() as f32 * 6.6 + 10.).min(160.);
    fit.max(title) + 4.
}

/// The status when Ctrl+V finds a bare value and no text field to put it in (AP-TBL-48).
const PASTE_HINT: &str = "Ctrl+V here pastes rows: one per line, fields separated by commas or tabs.";
const CLIPBOARD_EMPTY: &str = "The clipboard holds no text to paste.";
const CLIPBOARD_HELD: &str = "Apex couldn't read the clipboard: another program has it open. Try again.";

/// Why a clipboard read gave no text (AP-WIN-19): another program holds it open when Windows says text is on it;
/// otherwise there's none.
fn unread(has_text: bool) -> &'static str {
    if has_text { CLIPBOARD_HELD } else { CLIPBOARD_EMPTY }
}

impl AssetEditor {
    /// The record list form row `p` is, when it is one.
    fn list_of(&self, p: usize) -> Option<RecordList> {
        let prop = self.form.props.get(p)?;
        let slot = prop.ext.filter(|s| s.list)?;
        self.ext_schemas.get(slot.schema)?.list(&prop.def.key).cloned()
    }

    fn rows_of(&self, p: usize) -> Vec<String> {
        self.states.get(p).map(|s| records::split(&s.value)).unwrap_or_default()
    }

    /// Row `p` drawn as its record table, when it is one: the label with its count and problem, then the table.
    #[allow(clippy::too_many_lines, clippy::needless_range_loop, reason = "one table: its cells by row and column")]
    pub(super) fn records_row(&mut self, p: usize, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let list = self.list_of(p)?;
        let rows = self.rows_of(p);
        let st = self.states[p].clone();
        let columns: Vec<DisplayColumn> = list.display_columns().to_vec();
        let fields: Vec<records::RecordFields> = rows.iter().map(|r| records::parse(&list, r)).collect();
        let values: Vec<Vec<String>> =
            columns.iter().map(|&c| fields.iter().map(|f| records::display_cell(&list, f, c)).collect()).collect();
        let validation = {
            let doc = self.document.read(cx);
            let lookup = super::RefLookup { store: &doc.store, shipped: &doc.shipped };
            table::validate(&list, &rows, &lookup)
        };
        let headers: Vec<RecordColumn> = columns
            .iter()
            .enumerate()
            .map(|(c, &col)| {
                let def = list.display_def(col);
                RecordColumn {
                    title: def.label.clone().into(),
                    tip: table::column_tip(&list, col).into(),
                    width: column_width(def, &values[c], &def.label),
                }
            })
            .collect();

        let document = self.document.clone();
        let state = self.records.entry(p).or_default();
        let marked = state.marked();
        let mut table_rows = Vec::with_capacity(rows.len());
        let mut focus_now = None;
        for r in 0..rows.len() {
            let mut cells_out = Vec::with_capacity(columns.len());
            let mut active = false;
            for (c, &col) in columns.iter().enumerate() {
                let def = list.display_def(col).clone();
                let value = values[c][r].clone();
                let built = state.cells.entry((r, c)).or_insert_with(|| {
                    let (cell, sub) = cells::make(&def, &value, &document, window, cx, move |this: &mut Self, outcome, window, cx| {
                        this.record_cell_edited(p, r, c, outcome, window, cx);
                    });
                    Built { cell, _sub: sub, shown: None }
                });
                let look = Look { inherited: !st.own && st.parent.is_some(), disabled: None, can_follow: !value.is_empty() };
                if built.shown.as_deref() != Some(value.as_str()) {
                    cells::sync(&built.cell, &def, &value, &look, window, cx);
                    built.shown = Some(value.clone());
                }
                active |= cells::has_focus(&built.cell, window, cx);
                if state.pending == Some((r, c)) {
                    focus_now = cells::focus_handle(&built.cell, cx);
                }
                let this = cx.entity();
                cells_out.push(cells::element(&built.cell, ("record-toggle", p * 100_000 + r * 100 + c), &value, &look, move |on, window, cx| {
                    let value = if on { "1" } else { "0" }.to_owned();
                    this.update(cx, |e, cx| e.record_cell_edited(p, r, c, CellOutcome::Write { value, continuous: false }, window, cx));
                }));
            }
            table_rows.push(RecordRow {
                cells: cells_out,
                problem: validation.rows.get(r).cloned().flatten().map(SharedString::from),
                marked: marked.is_some_and(|(a, b)| r >= a && r <= b),
                active,
                inherited: !st.own && st.parent.is_some(),
            });
        }
        if focus_now.is_some() || state.pending.is_some_and(|(r, _)| r >= rows.len()) {
            state.pending = None;
        }
        if let Some(handle) = focus_now {
            window.defer(cx, move |window, cx| handle.focus(window, cx));
        }
        let scroll = state.scroll.clone();

        let add = if table::can_add(&list, rows.len()) {
            Ok(table::add_tip(&list, rows.len()).into())
        } else {
            Err(table::add_tip(&list, rows.len()).into())
        };
        let (k, a, press) = (cx.entity(), cx.entity(), cx.entity());
        let table_el = RecordTable::new(("records", p), list.def.label.clone(), &scroll, headers, table_rows)
            .empty("No rows. Add row adds the first.")
            .add_tip(add)
            .on_key(move |key, r, c, window, cx| k.update(cx, |e, cx| e.record_key(p, key, r, c, window, cx)))
            .on_action(move |action, window, cx| a.update(cx, |e, cx| e.record_action(p, action, window, cx)))
            .on_press(move |r, shift, _, cx| {
                press.update(cx, |e, cx| {
                    if !shift && let Some(s) = e.records.get_mut(&p) {
                        s.marks = None;
                        cx.notify();
                    }
                    let _ = r;
                })
            });
        let mut title = hstack()
            .gap(Space::S2)
            .align(Align::Center)
            .child(text(Text::Body, list.def.label.clone()).tooltip(format!("{}\n\n{}", list.def.key, list.def.description)))
            .child(text(Text::Caption, table::count_text(&list, rows.len())).fg(Fg::Subtle));
        if st.was.is_some() {
            title = title.child(text(Text::Caption, "Changed").intent(Intent::Caution));
        }
        if let Some(problem) = &st.problem {
            title = title.child(text(Text::Caption, problem.clone()).intent(Intent::Danger).truncate().tooltip(problem.clone()));
        }
        Some(vstack().gap(Space::S1).pad_x(Space::S4).pad_y(Space::S1).child(title).child(table_el).into_any_element())
    }

    /// A cell's editor reported an edit: the row's record rewritten (only that cell's fields) and the table written.
    fn record_cell_edited(&mut self, p: usize, r: usize, c: usize, outcome: CellOutcome, window: &mut Window, cx: &mut Context<Self>) {
        let Some(list) = self.list_of(p) else { return };
        match outcome {
            CellOutcome::Write { value, continuous } => {
                let mut rows = self.rows_of(p);
                let Some(&column) = list.display_columns().get(c) else { return };
                let Some(record) = rows.get(r) else { return };
                match table::edit_cell(&list, record, column, &value) {
                    Some(next) => {
                        rows[r] = next;
                        self.write(p, Some(records::join(&rows)), continuous, window, cx);
                    }
                    None => self.resync_record_cell(p, r, c),
                }
            }
            CellOutcome::Resync => self.resync_record_cell(p, r, c),
            CellOutcome::Follow(name) => {
                let ref_type = list.display_columns().get(c).map(|&col| list.display_def(col).ref_type.clone()).unwrap_or_default();
                if let Some(id) = self.document.read(cx).store.find_typed(&ref_type, &name) {
                    cx.emit(EditorEvent::Open(id));
                }
            }
            CellOutcome::Status(text) => cx.emit(EditorEvent::Status(text.into())),
        }
        cx.notify();
    }

    fn resync_record_cell(&mut self, p: usize, r: usize, c: usize) {
        if let Some(b) = self.records.get_mut(&p).and_then(|s| s.cells.get_mut(&(r, c))) {
            b.shown = None;
        }
    }

    /// The table's rows are now `rows` (added, removed, moved, pasted): one write; the cells are made again and the
    /// keyboard goes to `focus`.
    fn set_records(&mut self, p: usize, rows: &[String], focus: Option<(usize, usize)>, window: &mut Window, cx: &mut Context<Self>) {
        self.write(p, Some(records::join(rows)), false, window, cx);
        let state = self.records.entry(p).or_default();
        state.cells.clear();
        state.pending = focus;
        cx.notify();
    }

    /// ↑ ↓ ✕ and + Add row (AP-TBL-41, -43, -44).
    fn record_action(&mut self, p: usize, action: RecordAction, window: &mut Window, cx: &mut Context<Self>) {
        let Some(list) = self.list_of(p) else { return };
        let rows = self.rows_of(p);
        match action {
            RecordAction::Add => {
                if let Some(next) = table::insert(&list, &rows, rows.len()) {
                    self.set_records(p, &next, Some((rows.len(), 0)), window, cx);
                }
            }
            RecordAction::Up(r) | RecordAction::Down(r) => {
                let delta = if matches!(action, RecordAction::Up(_)) { -1 } else { 1 };
                if let Some(next) = table::move_row(&rows, r, delta) {
                    self.set_records(p, &next, None, window, cx);
                }
            }
            RecordAction::Remove(r) => {
                let mut next = rows.clone();
                if r < next.len() {
                    next.remove(r);
                    self.set_records(p, &next, None, window, cx);
                }
            }
        }
    }

    /// The table's keys (AP-TBL-42..50); returns whether the key was used.
    #[allow(clippy::too_many_lines, reason = "one arm per key")]
    fn record_key(&mut self, p: usize, key: RecordKey, r: usize, c: usize, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(list) = self.list_of(p) else { return false };
        let rows = self.rows_of(p);
        let n = rows.len();
        match key {
            RecordKey::Up | RecordKey::Down => {
                let to = if key == RecordKey::Up { r.checked_sub(1) } else { (r + 1 < n).then_some(r + 1) };
                let Some(to) = to else { return false };
                let state = self.records.entry(p).or_default();
                state.marks = None;
                state.pending = Some((to, c));
                cx.notify();
                true
            }
            RecordKey::MarkUp | RecordKey::MarkDown => {
                let to = if key == RecordKey::MarkUp { r.checked_sub(1) } else { (r + 1 < n).then_some(r + 1) };
                if let Some(to) = to {
                    let state = self.records.entry(p).or_default();
                    let anchor = state.marks.map_or(r, |(a, _)| a);
                    state.marks = Some((anchor, to));
                    state.pending = Some((to, c));
                    cx.notify();
                }
                true
            }
            RecordKey::MoveUp | RecordKey::MoveDown => {
                let delta = if key == RecordKey::MoveUp { -1 } else { 1 };
                if let Some(next) = table::move_row(&rows, r, delta) {
                    self.set_records(p, &next, Some((r.saturating_add_signed(delta), c)), window, cx);
                }
                true
            }
            RecordKey::Remove => {
                if r < n {
                    let mut next = rows.clone();
                    next.remove(r);
                    let focus = (!next.is_empty()).then(|| (r.min(next.len() - 1), c));
                    self.set_records(p, &next, focus, window, cx);
                }
                true
            }
            RecordKey::InsertBelow => {
                match table::insert(&list, &rows, r + 1) {
                    Some(next) => self.set_records(p, &next, Some((r + 1, c)), window, cx),
                    None => cx.emit(EditorEvent::Status(table::add_tip(&list, n).into())),
                }
                true
            }
            RecordKey::Copy => {
                let state = self.records.entry(p).or_default();
                if state.cells.get(&(r, c)).is_some_and(|b| cells::has_selection(&b.cell, cx)) {
                    return false;
                }
                let (first, last) = state.marked().unwrap_or((r, r));
                let last = last.min(n.saturating_sub(1));
                if first >= n {
                    return true;
                }
                cx.write_to_clipboard(ClipboardItem::new_string(table::copy(&rows[first..=last])));
                cx.emit(EditorEvent::Status(table::copy_status(&list, first + 1, last + 1).into()));
                true
            }
            RecordKey::Paste => {
                let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) else {
                    cx.emit(EditorEvent::Status(unread(winx::clipboard::has_text()).into()));
                    return true;
                };
                if text.is_empty() {
                    cx.emit(EditorEvent::Status(CLIPBOARD_EMPTY.into()));
                    return true;
                }
                if !table::is_rows(&text) {
                    let in_text = self.records.get(&p).and_then(|s| s.cells.get(&(r, c))).is_some_and(|b| matches!(b.cell, Cell::Text(_)));
                    if in_text {
                        return false;
                    }
                    cx.emit(EditorEvent::Status(PASTE_HINT.into()));
                    return true;
                }
                let pasted_records = records::parse_rows(&list, &text);
                let at = self.records.get(&p).and_then(Records::marked).map_or(r, |(a, _)| a).min(n);
                let pasted = table::paste(&list, &rows, at, &pasted_records);
                let count = pasted.replaced + pasted.added;
                if count > 0 {
                    let validation = {
                        let doc = self.document.read(cx);
                        let lookup = super::RefLookup { store: &doc.store, shipped: &doc.shipped };
                        table::validate(&list, &pasted.rows, &lookup)
                    };
                    let bad = validation.rows[at..at + count].iter().filter(|p| p.is_some()).count();
                    let undo = crate::commands::Command::Undo.gesture_text();
                    let status = table::paste_status(&list, at, &pasted, bad, &undo);
                    self.set_records(p, &pasted.rows, Some((at, c.min(list.display_columns().len().saturating_sub(1)))), window, cx);
                    self.records.entry(p).or_default().marks = Some((at, at + count - 1));
                    cx.emit(EditorEvent::Status(status.into()));
                } else {
                    cx.emit(EditorEvent::Status(table::paste_status(&list, at, &pasted, 0, "").into()));
                }
                true
            }
            RecordKey::Escape => {
                let state = self.records.entry(p).or_default();
                if state.cells.get(&(r, c)).is_some_and(|b| cells::discard_typing(&b.cell, window, cx)) {
                    return true;
                }
                if state.marks.take().is_some() {
                    cx.notify();
                    return true;
                }
                false
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ap_win_19_a_clipboard_held_open_says_it_couldnt_be_read() {
        assert_eq!(unread(true), CLIPBOARD_HELD);
        assert_eq!(unread(false), CLIPBOARD_EMPTY);
    }

    fn def(kind: PropertyKind) -> PropertyDef {
        PropertyDef::new("k", "K", "S", kind, "")
    }

    #[test]
    fn ap_tbl_38_columns_fit_their_content_within_their_kinds_bounds() {
        let v = |s: &[&str]| s.iter().map(|x| (*x).to_owned()).collect::<Vec<_>>();
        assert!((column_width(&def(PropertyKind::Toggle), &v(&["1"]), "On") - 80.).abs() < 0.01);
        // A number of 3 characters: 3 × 7.3 + 40 = 61.9, raised to 64, plus 4.
        assert!((column_width(&def(PropertyKind::Number), &v(&["1.5"]), "") - 68.).abs() < 0.01);
        assert!((column_width(&def(PropertyKind::Number), &v(&["123456789012345678"]), "") - 144.).abs() < 0.01);
        assert!((column_width(&def(PropertyKind::Text), &v(&[]), "") - 94.).abs() < 0.01);
        // A long title wins, up to 160.
        let title = "A very long column title indeed, longer than any";
        assert!((column_width(&def(PropertyKind::Toggle), &v(&[]), title) - 164.).abs() < 0.01);
        let mut choice = def(PropertyKind::Choice);
        choice.choices = vec!["Hip view".into(), "ADS gun".into()];
        assert!((column_width(&choice, &v(&[]), "") - (8. * 7.3 + 40. + 4.)).abs() < 0.01);
    }
}
