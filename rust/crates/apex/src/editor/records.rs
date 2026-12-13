//! Record tables in the form (AP-TBL-35..57): an extension's `wtKick#` list drawn as a `RecordTable` whose cells are
//! the form's own editors. The whole table is one value (its rows joined), so a cell edit, an added, removed, moved
//! or pasted row is one write through `write_extension`: one undo step, one journal entry. ap-ext's `table` and
//! `records` hold the rules (new rows, pasting, problems, words); this is the keyboard and the drawing.

use std::cell::Cell as Shared;
use std::collections::HashMap;
use std::rc::Rc;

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
    /// The keyboard goes to + Add row once it is drawn (the last row was removed, AP-TBL-43).
    focus_add: bool,
    /// The cell last scrolled into view, so a Tab into a hidden cell reveals it once (AP-TBL-39).
    revealed: Option<(usize, usize)>,
}

struct Built {
    cell: Cell,
    _sub: Option<Subscription>,
    shown: Option<String>,
    /// The row this cell is in now; its callbacks read it, so a cell that moved with its row reports the new one.
    row: Rc<Shared<usize>>,
}

/// How a write changed the table's rows, so each cell's editor moves with its row's values instead of being rebuilt
/// (AP-TBL-44).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Reshape {
    /// Same rows (a cell edit, a paste over them): the cells are brought to the new values as they are drawn.
    Keep,
    /// A row was added at this index.
    Insert(usize),
    /// The row at this index was removed.
    Remove(usize),
    /// Two rows swapped places.
    Swap(usize, usize),
}

/// `cells` keyed by (row, column), moved to where `how` put their rows.
fn reshape<V>(cells: HashMap<(usize, usize), V>, how: Reshape) -> HashMap<(usize, usize), V> {
    cells
        .into_iter()
        .filter_map(|((r, c), v)| {
            let to = match how {
                Reshape::Keep => r,
                Reshape::Insert(at) => r + usize::from(r >= at),
                Reshape::Remove(at) if r == at => return None,
                Reshape::Remove(at) => r - usize::from(r > at),
                Reshape::Swap(a, b) if r == a => b,
                Reshape::Swap(a, b) if r == b => a,
                Reshape::Swap(..) => r,
            };
            Some(((to, c), v))
        })
        .collect()
}

/// Where Ctrl+V starts (AP-TBL-50): on + Add row (`row` past the last) always at the end; else at the first marked
/// row, else at the focused one.
fn paste_start(marked: Option<(usize, usize)>, row: usize, rows: usize) -> usize {
    if row >= rows { rows } else { marked.map_or(row, |(first, _)| first).min(rows) }
}

/// The left edge and width of column `c` in the cells' pane, for scrolling it into view (AP-TBL-39).
/// The row an arrow moves to from row `r` of `n` (AP-PROP-25): None at either end, where the key falls through to the
/// form.
pub(super) fn step_row(r: usize, n: usize, down: bool) -> Option<usize> {
    if down { (r + 1 < n).then_some(r + 1) } else { r.checked_sub(1) }
}

/// The marked rows after a Shift+arrow to `to` (AP-PROP-26): the anchor stays where the marking began.
pub(super) fn mark_to(marks: Option<(usize, usize)>, r: usize, to: usize) -> (usize, usize) {
    (marks.map_or(r, |(anchor, _)| anchor), to)
}

fn column_span(widths: &[f32], c: usize) -> (f32, f32) {
    (widths.iter().take(c).sum(), widths.get(c).copied().unwrap_or(0.))
}

/// The value typed in a cell and not yet committed, as the record's field would take it: a number must read as one
/// (AP-TBL-42). `stored` is what the cell shows now.
fn committed_text(kind: cells::CellKind, stored: &str, typed: &str) -> Option<String> {
    cells::committed_text(kind, stored, typed)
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

/// The heights the form reserves for the deck's own lines: a row of flags, the falloff card, and a row of LOD cards
/// (its frame, then each row of its tallest card).
const FLAGS_ROW_HEIGHT: f32 = 34.;
const LOD_CURVE_HEIGHT: f32 = 112.;
const LOD_CARD_FRAME: f32 = 56.;
const LOD_CARD_ROW: f32 = 46.;
/// A section's heading row: a boxed heading's bar, or a folding section's compact header with its 2 px of air.
const HEADING_HEIGHT: f32 = 40.;
const FOLD_HEADER_HEIGHT: f32 = 42.;

/// Why a clipboard read gave no text (AP-WIN-19): another program holds it open when Windows says text is on it;
/// otherwise there's none.
fn unread(has_text: bool) -> &'static str {
    if has_text { CLIPBOARD_HELD } else { CLIPBOARD_EMPTY }
}

impl AssetEditor {
    /// The record list form row `p` is, when it is one.
    pub(super) fn list_of(&self, p: usize) -> Option<RecordList> {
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
        let widths: Vec<f32> = headers.iter().map(|h| h.width).collect();
        let state = self.records.entry(p).or_default();
        state.cells.retain(|&(r, _), _| r < rows.len());
        let marked = state.marked();
        let mut keyboard_in = None;
        let mut table_rows = Vec::with_capacity(rows.len());
        let mut focus_now = None;
        for r in 0..rows.len() {
            let mut cells_out = Vec::with_capacity(columns.len());
            let mut active = false;
            for (c, &col) in columns.iter().enumerate() {
                let def = list.display_def(col).clone();
                let value = values[c][r].clone();
                let built = state.cells.entry((r, c)).or_insert_with(|| {
                    let row = Rc::new(Shared::new(r));
                    let at = row.clone();
                    let (cell, sub) = cells::make(&def, &value, &document, window, cx, move |this: &mut Self, outcome, window, cx| {
                        this.record_cell_edited(p, at.get(), c, outcome, window, cx);
                    });
                    Built { cell, _sub: sub, shown: None, row }
                });
                built.row.set(r);
                let look =
                    Look { inherited: !st.own && st.parent.is_some(), disabled: None, can_follow: !value.is_empty(), switch: true, name: None };
                if built.shown.as_deref() != Some(value.as_str()) {
                    cells::sync(&built.cell, &def, &value, &look, window, cx);
                    built.shown = Some(value.clone());
                }
                if cells::has_focus(&built.cell, window, cx) {
                    active = true;
                    keyboard_in = Some((r, c));
                }
                if state.pending == Some((r, c)) {
                    focus_now = cells::focus_handle(&built.cell, cx);
                    keyboard_in = Some((r, c));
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
        // A cell the keyboard is in (a Tab, an arrow, a new row) is scrolled into view once (AP-TBL-39).
        if keyboard_in != state.revealed {
            state.revealed = keyboard_in;
            if let Some((_, c)) = keyboard_in {
                let (left, width) = column_span(&widths, c);
                state.scroll.reveal(left, width);
            }
        }
        let focus_add = std::mem::take(&mut state.focus_add);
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
            .focus_add(focus_add)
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
        Some(vstack().gap(Space::S1).pad_x(Space::S3).pad_y(Space::S1).child(title).child(table_el).into_any_element())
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
            CellOutcome::List(text) => cx.emit(EditorEvent::Status(format!("‘{text}’ is not a number").into())),
        }
        cx.notify();
    }

    fn resync_record_cell(&mut self, p: usize, r: usize, c: usize) {
        if let Some(b) = self.records.get_mut(&p).and_then(|s| s.cells.get_mut(&(r, c))) {
            b.shown = None;
        }
    }

    /// The table's rows are now `rows` (added, removed, moved, pasted): one write; the cells' editors move with their
    /// rows (`how`) and the keyboard goes to `focus`, or to + Add row when the table is empty.
    fn set_records(
        &mut self,
        p: usize,
        rows: &[String],
        how: Reshape,
        focus: Option<(usize, usize)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.write(p, Some(records::join(rows)), false, window, cx);
        let state = self.records.entry(p).or_default();
        state.cells = reshape(std::mem::take(&mut state.cells), how);
        state.pending = focus;
        state.focus_add = rows.is_empty() && matches!(how, Reshape::Remove(_));
        cx.notify();
    }

    /// The heights the form reserves for its headings and its table, matrix, flag and LOD lines, each with what its
    /// part of its section's box adds (`SectionSlice::chrome_height`), so a jump to a row below them lands (AP-TBL-57,
    /// AP-MTX-05). Said on every frame; the list ignores what it already knows.
    pub(super) fn reserve_heights(&self) {
        use super::deck::DeckLine;
        for (i, line) in self.deck.iter().enumerate() {
            let height = match line {
                DeckLine::Prop(p) if self.list_of(*p).is_some() => Some(table::reserved_height(self.rows_of(*p).len())),
                DeckLine::Prop(p) if self.parts_count(*p).is_some() => {
                    Some(super::parts::row_height(self.parts_count(*p).unwrap_or(0)))
                }
                DeckLine::Matrix(s) => self.form.sections[*s].grid.as_ref().map(|grid| KeyMatrix::row_height(grid.rows.len())),
                DeckLine::Section(s) => {
                    Some(if self.form.sections[*s].collapsible { FOLD_HEADER_HEIGHT } else { HEADING_HEIGHT })
                }
                DeckLine::Flags(_) => Some(FLAGS_ROW_HEIGHT),
                DeckLine::LodCurve => Some(LOD_CURVE_HEIGHT),
                DeckLine::LodRow(cards) => {
                    let rows = cards.iter().map(|c| c.props.len()).max().unwrap_or(0);
                    Some(LOD_CARD_FRAME + rows as f32 * LOD_CARD_ROW)
                }
                _ => None,
            };
            if let Some(height) = height {
                let (edge, first, body_top) = super::deck::slice_edge(&self.deck, i);
                self.list.hint_height(i, height + SectionSlice::chrome_height(edge, first, body_top));
            }
        }
    }

    /// ↑ ↓ ✕ and + Add row (AP-TBL-41, -43, -44).
    fn record_action(&mut self, p: usize, action: RecordAction, window: &mut Window, cx: &mut Context<Self>) {
        let Some(list) = self.list_of(p) else { return };
        let rows = self.rows_of(p);
        match action {
            RecordAction::Add => {
                if let Some(next) = table::insert(&list, &rows, rows.len()) {
                    self.set_records(p, &next, Reshape::Insert(rows.len()), Some((rows.len(), 0)), window, cx);
                }
            }
            RecordAction::Up(r) | RecordAction::Down(r) => {
                let delta = if matches!(action, RecordAction::Up(_)) { -1 } else { 1 };
                if let Some(next) = table::move_row(&rows, r, delta) {
                    self.set_records(p, &next, Reshape::Swap(r, r.saturating_add_signed(delta)), None, window, cx);
                }
            }
            RecordAction::Remove(r) => {
                let mut next = rows.clone();
                if r < next.len() {
                    next.remove(r);
                    self.set_records(p, &next, Reshape::Remove(r), None, window, cx);
                }
            }
        }
    }

    /// Row `r` with what is typed in its cell `c` committed, when something is (AP-TBL-42).
    fn pending_row(&self, p: usize, list: &RecordList, rows: &[String], r: usize, c: usize, cx: &App) -> Option<String> {
        let built = self.records.get(&p)?.cells.get(&(r, c))?;
        let column = *list.display_columns().get(c)?;
        let record = rows.get(r)?;
        let stored = records::display_cell(list, &records::parse(list, record), column);
        let typed = cells::pending_edit(&built.cell, &stored, cx)?;
        let value = committed_text(cells::kind_of(list.display_def(column)), &stored, &typed)?;
        table::edit_cell(list, record, column, &value)
    }

    /// The table's keys (AP-TBL-42..50); returns whether the key was used.
    #[allow(clippy::too_many_lines, reason = "one arm per key")]
    fn record_key(&mut self, p: usize, key: RecordKey, r: usize, c: usize, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(list) = self.list_of(p) else { return false };
        let rows = self.rows_of(p);
        let n = rows.len();
        match key {
            RecordKey::Up | RecordKey::Down => {
                let Some(to) = step_row(r, n, key == RecordKey::Down) else { return false };
                let state = self.records.entry(p).or_default();
                state.marks = None;
                state.pending = Some((to, c));
                cx.notify();
                true
            }
            RecordKey::MarkUp | RecordKey::MarkDown => {
                if let Some(to) = step_row(r, n, key == RecordKey::MarkDown) {
                    let state = self.records.entry(p).or_default();
                    state.marks = Some(mark_to(state.marks, r, to));
                    state.pending = Some((to, c));
                    cx.notify();
                }
                true
            }
            RecordKey::MoveUp | RecordKey::MoveDown => {
                let delta = if key == RecordKey::MoveUp { -1 } else { 1 };
                if let Some(next) = table::move_row(&rows, r, delta) {
                    let to = r.saturating_add_signed(delta);
                    self.set_records(p, &next, Reshape::Swap(r, to), Some((to, c)), window, cx);
                }
                true
            }
            RecordKey::Remove => {
                if r < n {
                    let mut next = rows.clone();
                    next.remove(r);
                    let focus = (!next.is_empty()).then(|| (r.min(next.len() - 1), c));
                    self.set_records(p, &next, Reshape::Remove(r), focus, window, cx);
                }
                true
            }
            RecordKey::InsertBelow => {
                // Typing not yet committed is part of the row that gets copied, and of the same undo step.
                let mut rows = rows;
                if let Some(next) = self.pending_row(p, &list, &rows, r, c, cx) {
                    rows[r] = next;
                }
                match table::insert(&list, &rows, r + 1) {
                    Some(next) => self.set_records(p, &next, Reshape::Insert(r + 1), Some((r + 1, c)), window, cx),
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
                self.confirm(super::transient::COPIED, cx);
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
                let at = paste_start(self.records.get(&p).and_then(Records::marked), r, n);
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
                    self.set_records(
                        p,
                        &pasted.rows,
                        Reshape::Keep,
                        Some((at, c.min(list.display_columns().len().saturating_sub(1)))),
                        window,
                        cx,
                    );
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

    #[test]
    fn ap_tbl_44_a_moved_row_takes_its_cells_editors_with_it() {
        let cells: HashMap<(usize, usize), &str> = HashMap::from([((0, 0), "a0"), ((0, 1), "a1"), ((1, 0), "b0"), ((2, 0), "c0")]);
        let swapped = reshape(cells.clone(), Reshape::Swap(0, 1));
        assert_eq!(swapped[&(1, 0)], "a0");
        assert_eq!(swapped[&(1, 1)], "a1");
        assert_eq!(swapped[&(0, 0)], "b0");
        assert_eq!(swapped[&(2, 0)], "c0");
        // A row added at 1: the rows from 1 on move down; the new row has no cells yet.
        let inserted = reshape(cells.clone(), Reshape::Insert(1));
        assert_eq!((inserted[&(0, 0)], inserted[&(2, 0)], inserted[&(3, 0)]), ("a0", "b0", "c0"));
        assert!(!inserted.contains_key(&(1, 0)));
        // Row 1 removed: its cells go, the rows after it move up.
        let removed = reshape(cells.clone(), Reshape::Remove(1));
        assert_eq!((removed[&(0, 0)], removed[&(1, 0)]), ("a0", "c0"));
        assert_eq!(removed.len(), 3);
        assert_eq!(reshape(cells.clone(), Reshape::Keep), cells);
    }

    #[test]
    fn ap_prop_25_arrows_walk_rows_and_fall_through_at_the_ends() {
        assert_eq!(step_row(0, 3, true), Some(1));
        assert_eq!(step_row(1, 3, true), Some(2));
        assert_eq!(step_row(2, 3, true), None, "past the last row the form takes the key");
        assert_eq!(step_row(2, 3, false), Some(1));
        assert_eq!(step_row(0, 3, false), None, "above the first row the form takes the key");
        assert_eq!(step_row(0, 0, true), None);
    }

    #[test]
    fn ap_prop_26_marks_extend_from_the_row_marking_began() {
        // The first Shift+arrow anchors at the row it starts on; later ones keep that anchor.
        assert_eq!(mark_to(None, 2, 3), (2, 3));
        assert_eq!(mark_to(Some((2, 3)), 3, 4), (2, 4));
        // Walking back up past the anchor keeps it too, so the marked run is the span between.
        assert_eq!(mark_to(Some((2, 4)), 4, 1), (2, 1));
    }

    #[test]
    fn ap_tbl_50_paste_on_add_row_always_appends_otherwise_from_the_marks_or_the_focused_row() {
        assert_eq!(paste_start(Some((1, 2)), 4, 4), 4, "on + Add row the marks are ignored");
        assert_eq!(paste_start(None, 4, 4), 4);
        assert_eq!(paste_start(Some((1, 2)), 3, 5), 1);
        assert_eq!(paste_start(None, 3, 5), 3);
    }

    #[test]
    fn ap_tbl_39_a_column_scrolls_into_view_by_its_span() {
        let widths = [80., 100., 64.];
        assert_eq!(column_span(&widths, 0), (0., 80.));
        assert_eq!(column_span(&widths, 2), (180., 64.));
        let scroll = HScroll::new();
        assert!(!scroll.reveal(180., 64.), "a pane not yet measured scrolls nothing");
    }

    #[test]
    fn ap_tbl_42_typing_not_yet_committed_is_read_as_the_field_would_take_it() {
        assert_eq!(committed_text(cells::CellKind::Number, "1", " 2.5 ").as_deref(), Some("2.5"));
        assert_eq!(committed_text(cells::CellKind::Number, "1", "x"), None);
        assert_eq!(committed_text(cells::CellKind::Number, "1", "1"), None);
        assert_eq!(committed_text(cells::CellKind::Text, "a", "ab").as_deref(), Some("ab"));
    }

    #[test]
    fn ap_tbl_57_the_form_reserves_a_tables_row_height() {
        assert!((table::reserved_height(0) - (30. + 20. + 28. + 26. + 6.)).abs() < 0.01);
        assert!((table::reserved_height(24) - (30. + 20. + 24. * 28. + 26. + 6.)).abs() < 0.01);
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
