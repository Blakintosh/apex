//! Table mode (AP-TBL-01..34): the Explorer's matches, or its selection, as a grid of one asset type: a row per
//! asset and a column per property, each cell the form's own editor for the kind. Rows can be ticked and one value
//! applied to all of them at once. Every edit goes through the store; the table keeps its own undo stack over the
//! records' histories (AP-UNDO-19), so Ctrl+Z in the table takes back the table's last edit.
//!
//! The C# needed a pool of editors, a cell drawing and slicing to stay smooth; here rows and columns are virtualised by
//! `DataGrid`, and a cell's editor is made the first time the cell is drawn (so opening a table builds the editors of
//! the cells on screen, not of all 400 rows), then kept. Table mode is not a spreadsheet: no arrow-key grid, no
//! rectangular selection, no copy and paste of cells (see the parity notes).
//!
//! Splits: `model` (pure rules and words), `view` (drawing), `columns` (the column picker).

mod columns;
pub(crate) mod model;
mod view;

use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use ap_ext::manifest::{Field, Item};
use ap_gdf::PropertyDef;
use ap_model::history::BatchId;
use ap_model::record::RecordId;
use ap_model::store::AssetStore;
use titanium::prelude::*;

use crate::cells::{self, Cell, CellOutcome, Look};
use crate::clock;
use crate::document::Document;
use crate::guard::GuardedSpawn as _;

/// Batches the table and compare tie their steps to; far from the small numbers tests and other callers use.
static NEXT_BATCH: AtomicU64 = AtomicU64::new(1 << 40);

/// A fresh batch id.
pub fn new_batch() -> BatchId {
    BatchId(NEXT_BATCH.fetch_add(1, Ordering::Relaxed))
}

/// What the table tells the workbench.
#[derive(Clone, Debug)]
pub enum TableEvent {
    /// A line for the status bar (the table's last action, AP-TBL-33).
    Status(SharedString),
    /// Records were written (tabs, the Explorer's marks follow).
    Edited,
    /// Open this asset (a reference followed).
    Open(RecordId),
    /// Close table mode (Close, Esc).
    Close,
}

impl EventEmitter<TableEvent> for TableView {}

/// A property the table can show: its definition, and its extension field when it is one.
#[derive(Clone, Debug)]
pub struct Column {
    pub def: PropertyDef,
    pub field: Option<Field>,
}

/// One entry of the table's undo stack: the batch its steps carry, the records they are on, what it did.
#[derive(Clone, Debug)]
struct Entry {
    batch: BatchId,
    records: Vec<RecordId>,
    text: String,
    /// The cell a run of scrub steps is coalescing in.
    cell: Option<(RecordId, usize)>,
}

/// A built cell: its editor, and what it last showed (so a value that moved is set again).
struct Built {
    cell: Cell,
    _sub: Option<Subscription>,
    /// Scrolls the cell's column in when the keyboard lands in it (AP-TBL-26).
    _focus: Option<Subscription>,
    /// The value last given to the editor (what a text field holds when nothing is being typed).
    last: Option<String>,
    shown: Option<(String, bool)>,
    /// What the cell's suggestion list was made from (a bone cell's model file), to ask again when that moves.
    model: Option<String>,
}

pub struct TableView {
    document: Entity<Document>,
    pub type_name: String,
    /// How many assets of the type matched; more than the rows when capped.
    total: usize,
    other_types: bool,
    /// Every property the table can show (the picker's list), in form order, extension fields last.
    all: Vec<Column>,
    /// The shown columns: indices into `all`, in order.
    shown: Vec<usize>,
    /// The rows in their current order.
    rows: Vec<RecordId>,
    names: HashMap<RecordId, SharedString>,
    selected: HashSet<RecordId>,
    /// The sorted column (index into `all`) and whether descending.
    sort: Option<(usize, bool)>,
    grid: GridState,
    built: HashMap<(RecordId, usize), Built>,
    /// The bulk bar: the column (index into `all`), its editor, the value it holds, that value's problem.
    bulk_column: Option<usize>,
    bulk: Option<Built>,
    bulk_value: String,
    bulk_problem: Option<String>,
    bulk_columns: Entity<ChoiceField>,
    undo: Vec<Entry>,
    redo: Vec<Entry>,
    /// Per row: the keys changed this session (folded), as of a store revision (AP-TBL-22).
    changed: HashMap<RecordId, (u64, Rc<HashSet<String>>)>,
    /// The marks each drawn cell wears, set as it is built and read by the grid.
    marks: HashMap<(RecordId, usize), CellMark>,
    /// A background look for files the cells name is running (AP-TBL-22).
    probing: bool,
    /// The column picker's filter.
    picker: Entity<TextInput>,
    focus: titanium::actions::FocusHandle,
    _subscriptions: Vec<Subscription>,
}

/// A value as the table shows it: the asset's own, else its parent chain's (dimmed), else the default. An extension
/// field reads the asset's `.gdtx` block, then its ancestors'.
pub fn effective(store: &AssetStore, id: RecordId, def: &PropertyDef, field: Option<&Field>) -> (String, bool) {
    if let Some(f) = field {
        let (value, inherited) = ap_ext::asset::effective(store, id, &def.extension, Item::Field(f));
        let held_up_the_chain = inherited && store.ancestors(id).iter().any(|&a| store.extension_value(a, &def.extension, &def.key).is_some());
        return (value, held_up_the_chain);
    }
    if let Some(own) = store.value(id, &def.key) {
        return (own.to_owned(), false);
    }
    match store.inherited_value(id, &def.key) {
        Some(v) => (v.to_owned(), true),
        None => (def.default.clone(), false),
    }
}

impl TableView {
    pub fn new(
        document: Entity<Document>,
        pick: model::Pick,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let doc = document.read(cx);
        let store = &doc.store;
        // The rows are read inside one pass, a file at a time, and kept (AP-TBL-32).
        store.materialize(&pick.rows);
        let all = columns_of(doc, &pick.type_name, &pick.rows);
        let defs: Vec<PropertyDef> = all.iter().map(|c| c.def.clone()).collect();
        let value = |r: usize, def: &PropertyDef| {
            let field = all.iter().find(|c| c.def.key == def.key).and_then(|c| c.field.as_ref());
            effective(store, pick.rows[r], def, field).0
        };
        let shown = model::initial_columns(&defs, pick.rows.len(), &value);
        let names = pick.rows.iter().map(|&id| (id, SharedString::from(store.record(id).name().to_owned()))).collect();
        let picker = cx.new(|cx| text_input("Find a property", window, cx));
        let bulk_columns = cx.new(|cx| ChoiceField::new("Column", Vec::new(), None, window, cx));
        let subscriptions = vec![
            cx.subscribe_in(&bulk_columns, window, |this: &mut Self, _, ChoiceEvent::Pick(k), window, cx| {
                if let Some(&c) = this.shown.get(*k) {
                    this.set_bulk_column(Some(c), window, cx);
                }
            }),
            cx.subscribe_in(&picker, window, |_: &mut Self, _, event: &TextInputEvent, _, cx| {
                if matches!(event, TextInputEvent::Change) {
                    cx.notify();
                }
            }),
            // Another view edited (an editor tab, undo): the cells show it on the next frame.
            cx.observe(&document, |_, _, cx| cx.notify()),
        ];
        let mut table = TableView {
            document,
            type_name: pick.type_name,
            total: pick.total,
            other_types: pick.other_types,
            all,
            shown,
            rows: pick.rows,
            names,
            selected: HashSet::new(),
            sort: None,
            grid: GridState::new(),
            built: HashMap::new(),
            bulk_column: None,
            bulk: None,
            bulk_value: String::new(),
            bulk_problem: None,
            bulk_columns,
            undo: Vec::new(),
            redo: Vec::new(),
            changed: HashMap::new(),
            marks: HashMap::new(),
            probing: false,
            picker,
            focus: cx.focus_handle(),
            _subscriptions: subscriptions,
        };
        table.grid.reset();
        let first = table.shown.first().copied();
        table.set_bulk_column(first, window, cx);
        table
    }

    /// The table takes the keyboard (it opened over the editor).
    /// The rows ticked, in the order shown (AP-BRW-45 switches an extension over them).
    pub fn ticked(&self) -> Vec<RecordId> {
        self.rows.iter().copied().filter(|r| self.selected.contains(r)).collect()
    }

    pub fn focus(&self, window: &mut Window, cx: &mut Context<Self>) {
        self.focus.focus(window, cx);
    }

    fn name(&self, id: RecordId) -> SharedString {
        self.names.get(&id).cloned().unwrap_or_default()
    }

    fn value_of(&self, id: RecordId, column: usize, cx: &App) -> (String, bool) {
        let c = &self.all[column];
        effective(&self.document.read(cx).store, id, &c.def, c.field.as_ref())
    }

    // ── Cells ───────────────────────────────────────────────────────────────

    /// Row `id`'s cell in column `column` (index into `all`): its editor, made now if it hasn't been, showing the
    /// value now.
    fn cell_element(&mut self, row: usize, column: usize, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let Some(&id) = self.rows.get(row) else { return text(Text::Body, "").into_any_element() };
        let (value, inherited) = self.value_of(id, column, cx);
        let def = self.all[column].def.clone();
        if !self.built.contains_key(&(id, column)) {
            let doc = self.document.clone();
            let (cell, sub) = cells::make(&def, &value, &doc, window, cx, move |this: &mut Self, outcome, window, cx| {
                this.cell_edited(id, column, outcome, window, cx);
            });
            let focus = cells::focus_handle(&cell, cx)
                .map(|h| cx.on_focus_in(&h, window, move |this: &mut Self, _, _| this.cell_focused(id, column)));
            self.built.insert((id, column), Built { cell, _sub: sub, _focus: focus, last: None, shown: None, model: None });
        }
        let look = Look { inherited, disabled: None, can_follow: !value.is_empty(), switch: true, name: Some(model::cell_text(&def.label, &self.name(id)).into()) };
        let Some(built) = self.built.get_mut(&(id, column)) else { return text(Text::Body, "").into_any_element() };
        if built.shown.as_ref() != Some(&(value.clone(), inherited)) {
            // A text field with the keyboard in it keeps what is being typed; but a value that was only the old stored
            // one (an Undo took the edit back) is replaced.
            if let (Cell::Text(input), Some(was)) = (&built.cell, &built.last)
                && input.read(cx).value() == was.as_str()
                && *was != value
            {
                input.update(cx, |input, cx| input.set_value(value.clone(), window, cx));
            }
            cells::sync(&built.cell, &def, &value, &look, window, cx);
            built.last = Some(value.clone());
            built.shown = Some((value.clone(), inherited));
        }
        // A bone, tag, surface or file-list cell offers its list (AP-PROP-19, -59).
        if let Some((source, available, from)) = cells::model_source(&def, self.document.read(cx), id)
            && built.model.as_ref() != Some(&from)
        {
            built.model = Some(from);
            cells::set_model_source(&built.cell, source, available, cx);
        }
        let this = cx.entity();
        let element = cells::element(&built.cell, ("table-toggle", row * 10_000 + column), &value, &look, move |on, window, cx| {
            let value = if on { "1" } else { "0" }.to_owned();
            this.update(cx, |t, cx| t.cell_edited(id, column, CellOutcome::Write { value, continuous: false }, window, cx));
        });
        let mark = self.mark_of(id, column, &value, cx);
        self.marks.insert((id, column), mark);
        element
    }

    /// The marks a cell wears (AP-TBL-22): a change bar while its value differs from where the session began, and the
    /// problem with its value. A file the value names that isn't on disk is a problem from the last background check;
    /// the check runs here, and the cell is drawn again when it lands.
    fn mark_of(&mut self, id: RecordId, column: usize, value: &str, cx: &mut Context<Self>) -> CellMark {
        let c = self.all[column].clone();
        let doc = self.document.read(cx);
        let store = &doc.store;
        let rev = store.revision();
        let keys = match self.changed.get(&id) {
            Some((r, keys)) if *r == rev => keys.clone(),
            _ => {
                let mut set = HashSet::new();
                for change in store.changes(id) {
                    set.insert(change.key.to_ascii_lowercase());
                }
                for (extension, change) in store.extension_changes(id) {
                    set.insert(format!("{}\u{1}{}", extension.to_ascii_lowercase(), change.key.to_ascii_lowercase()));
                }
                let keys = Rc::new(set);
                self.changed.insert(id, (rev, keys.clone()));
                keys
            }
        };
        let key = if c.def.extension.is_empty() {
            c.def.key.to_ascii_lowercase()
        } else {
            format!("{}\u{1}{}", c.def.extension.to_ascii_lowercase(), c.def.key.to_ascii_lowercase())
        };
        let changed = keys.contains(&key);
        let mut problem = None;
        if !store.is_stock(id) {
            let lookup = crate::editor::RefLookup { store, shipped: &doc.shipped };
            let mut queue = Vec::new();
            problem = ap_model::validate::check(&c.def, value, &lookup, false, None)
                .or_else(|| ap_files::field_files::missing_problem(&c.def, value, doc.root.as_deref(), &mut queue));
            if !queue.is_empty() && !self.probing {
                self.probing = true;
                let work = cx.guarded_spawn(move || ap_files::field_files::run(queue));
                cx.spawn(async move |this, cx| {
                    let _ = work.await;
                    this.update(cx, |t, cx| {
                        t.probing = false;
                        cx.notify();
                    })
                    .ok();
                })
                .detach();
            }
        }
        CellMark { changed, problem: problem.map(SharedString::from) }
    }

    /// The marks of the cell last drawn for row `row`, column `column` (index into `all`).
    fn marks_at(&self, row: usize, column: usize) -> CellMark {
        self.rows.get(row).and_then(|&id| self.marks.get(&(id, column))).cloned().unwrap_or_default()
    }

    // ── Keys ────────────────────────────────────────────────────────────────

    /// Esc inside a cell (AP-TBL-27): typing not yet committed is thrown away, a text cell returns to its value.
    /// False when the cell had none (Esc is then the cell's own, or closes the table).
    pub fn escape(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        for b in self.built.values().chain(self.bulk.iter()) {
            if cells::has_focus(&b.cell, window, cx) && cells::revert_typing(&b.cell, b.shown.as_ref().map(|s| s.0.as_str()), window, cx)
            {
                return true;
            }
        }
        false
    }

    /// The keyboard went into a cell (Tab, a click): its column scrolls in, and its row (AP-TBL-26). Tab itself walks
    /// the built cells in order; the grid builds a column's worth beyond the pane, so the next cell is always there.
    fn cell_focused(&mut self, id: RecordId, column: usize) {
        let Some(row) = self.rows.iter().position(|&r| r == id) else { return };
        let Some(pos) = self.shown.iter().position(|&c| c == column) else { return };
        self.grid.reveal_row(row);
        let left: f32 = self.shown[..pos].iter().map(|&c| model::width_of(&self.all[c].def)).sum();
        self.grid.reveal_column(left, model::width_of(&self.all[column].def));
    }

    /// A cell's editor reported an edit: written at once as one table undo entry, "<Label> on <asset>"; a scrub in
    /// one cell coalesces into one (AP-TBL-18).
    fn cell_edited(&mut self, id: RecordId, column: usize, outcome: CellOutcome, window: &mut Window, cx: &mut Context<Self>) {
        match outcome {
            CellOutcome::Write { value, continuous } => {
                let reused = self.undo.last().filter(|e| continuous && e.cell == Some((id, column))).map(|e| e.batch);
                let batch = reused.unwrap_or_else(new_batch);
                let before = self.document.read(cx).store.record(id).history().undo_len();
                let wrote = self.write(id, column, &value, continuous, batch, cx);
                let after = self.document.read(cx).store.record(id).history().undo_len();
                if !wrote {
                    self.resync(id, column);
                    cx.notify();
                    return;
                }
                if after > before || reused.is_none() {
                    let label = self.all[column].def.label.clone();
                    let text = model::cell_text(&label, &self.name(id));
                    self.undo.push(Entry { batch, records: vec![id], text, cell: Some((id, column)) });
                }
                self.redo.clear();
                self.edited(cx);
            }
            CellOutcome::Resync => {
                self.resync(id, column);
                cx.notify();
            }
            CellOutcome::Follow(name) => {
                let ref_type = self.all[column].def.ref_type.clone();
                if let Some(target) = self.document.read(cx).store.find_typed(&ref_type, &name) {
                    cx.emit(TableEvent::Open(target));
                }
            }
            CellOutcome::Status(text) => cx.emit(TableEvent::Status(text.into())),
            CellOutcome::List(text) => cx.emit(TableEvent::Status(format!("‘{text}’ is not a number").into())),
        }
        let _ = window;
    }

    /// The cell shows its stored value again on its next frame.
    fn resync(&mut self, id: RecordId, column: usize) {
        if let Some(b) = self.built.get_mut(&(id, column)) {
            b.shown = None;
        }
    }

    /// Writes `value` to row `id`'s property in `column` as part of `batch`. Returns whether anything was recorded.
    /// A GDT key goes through the store's edit (a derived asset brought back to what it inherits inherits again); an
    /// extension field's value equal to what the key reads without it, on a key the block didn't hold when the session
    /// began, is removed rather than written (AP-TBL-19).
    fn write(&mut self, id: RecordId, column: usize, value: &str, continuous: bool, batch: BatchId, cx: &mut Context<Self>) -> bool {
        let c = self.all[column].clone();
        let now = clock::now();
        self.document.update(cx, |d, cx| {
            let wrote = match &c.field {
                None => {
                    let before = d.store.record(id).history().undo_len();
                    let outcome = d.store.set_value_in(id, &c.def.key, Some(value), continuous, Some(batch), now);
                    matches!(outcome, ap_model::store::EditOutcome::Written { recorded: true, .. })
                        || d.store.record(id).history().undo_len() != before
                }
                Some(_) => {
                    let schemas = d.extension_schemas(d.store.record(id).type_name());
                    let ext = ap_ext::AssetExtensions::read(&d.store, id, schemas);
                    let Some((i, item)) = ext.item(&c.def.key) else { return false };
                    let block = &ext.blocks[i];
                    let held = block.baseline.contains_key(&c.def.key);
                    let write = model::extension_write(held, value, &block.unowned(item.def()));
                    let extension = ext.schemas[i].id().to_owned();
                    d.store
                        .apply_extension_step(id, &extension, &[(c.def.key.clone(), write)], continuous, Some(batch), now)
                        .is_ok_and(|changes| !changes.is_empty())
                }
            };
            if wrote {
                cx.notify();
            }
            wrote
        })
    }

    fn edited(&mut self, cx: &mut Context<Self>) {
        cx.emit(TableEvent::Edited);
        cx.notify();
    }

    // ── Selection, sorting, columns ─────────────────────────────────────────

    fn toggle_row(&mut self, id: RecordId, on: bool, cx: &mut Context<Self>) {
        if on {
            self.selected.insert(id);
        } else {
            self.selected.remove(&id);
        }
        cx.notify();
    }

    fn toggle_all(&mut self, cx: &mut Context<Self>) {
        if model::select_all_target(self.selected.len(), self.rows.len()) {
            self.selected = self.rows.iter().copied().collect();
        } else {
            self.selected.clear();
        }
        cx.notify();
    }

    /// A header click: ascending, the same header again descending (AP-TBL-11).
    fn sort_by(&mut self, column: usize, cx: &mut Context<Self>) {
        let descending = self.sort == Some((column, false));
        self.sort = Some((column, descending));
        let values: Vec<String> = self.rows.iter().map(|&id| self.value_of(id, column, cx).0).collect();
        let names: Vec<SharedString> = self.rows.iter().map(|&id| self.name(id)).collect();
        let name_refs: Vec<&str> = names.iter().map(SharedString::as_ref).collect();
        let order = model::sorted(&values, &name_refs, model::sorts_numerically(&self.all[column].def), descending);
        self.rows = order.into_iter().map(|i| self.rows[i]).collect();
        cx.notify();
    }

    /// Shows or hides a column (AP-TBL-13). The bulk bar falls back to the first column when its column goes.
    fn set_shown(&mut self, column: usize, shown: bool, window: &mut Window, cx: &mut Context<Self>) {
        let at = self.shown.iter().position(|&c| c == column);
        match (shown, at) {
            (true, None) => self.shown.push(column),
            (false, Some(i)) => {
                self.shown.remove(i);
            }
            _ => return,
        }
        let next = model::bulk_column_after(&self.shown, self.bulk_column);
        if next == self.bulk_column {
            self.refresh_bulk_columns(cx);
        } else {
            self.set_bulk_column(next, window, cx);
        }
        cx.notify();
    }

    // ── Bulk apply ──────────────────────────────────────────────────────────

    fn refresh_bulk_columns(&mut self, cx: &mut Context<Self>) {
        let options = self.shown.iter().map(|&c| ChoiceOption::new(self.all[c].def.label.clone())).collect();
        let at = self.bulk_column.and_then(|b| self.shown.iter().position(|&c| c == b));
        self.bulk_columns.update(cx, |f, cx| f.set_options(options, at, cx));
    }

    /// The bulk bar's column: its editor starts at the default, checked (AP-TBL-16).
    fn set_bulk_column(&mut self, column: Option<usize>, window: &mut Window, cx: &mut Context<Self>) {
        self.bulk_column = column;
        self.bulk = None;
        if let Some(c) = column {
            let def = self.all[c].def.clone();
            self.bulk_value = def.default.clone();
            let doc = self.document.clone();
            let (cell, sub) = cells::make(&def, &self.bulk_value, &doc, window, cx, |this: &mut Self, outcome, window, cx| {
                this.bulk_edited(outcome, window, cx);
            });
            // An empty default leaves the box blank: it says what it is for (and names it for assistive tech).
            if let Cell::Text(input) = &cell
                && def.default.is_empty()
            {
                input.update(cx, |input, cx| input.set_placeholder("New value", window, cx));
            }
            self.bulk = Some(Built { cell, _sub: sub, _focus: None, last: None, shown: None, model: None });
            self.check_bulk(cx);
        }
        self.refresh_bulk_columns(cx);
        cx.notify();
    }

    fn check_bulk(&mut self, cx: &mut Context<Self>) {
        let Some(c) = self.bulk_column else { return };
        let doc = self.document.read(cx);
        let lookup = crate::editor::RefLookup { store: &doc.store, shipped: &doc.shipped };
        self.bulk_problem = ap_model::validate::check(&self.all[c].def, &self.bulk_value, &lookup, false, None);
    }

    fn bulk_edited(&mut self, outcome: CellOutcome, _: &mut Window, cx: &mut Context<Self>) {
        match outcome {
            CellOutcome::Write { value, .. } => self.bulk_value = value,
            CellOutcome::Status(text) => cx.emit(TableEvent::Status(text.into())),
            CellOutcome::List(text) => cx.emit(TableEvent::Status(format!("‘{text}’ is not a number").into())),
            CellOutcome::Resync | CellOutcome::Follow(_) => {}
        }
        if let Some(b) = &mut self.bulk {
            b.shown = None;
        }
        self.check_bulk(cx);
        cx.notify();
    }

    /// Why Apply can't run now, or `None` (AP-TBL-16).
    fn apply_blocked(&self) -> Option<&'static str> {
        model::apply_blocked(self.selected.len(), self.bulk_column.is_some(), self.bulk_problem.is_some())
    }

    /// Writes the bulk value to every selected row whose value differs, as one undo step across them (AP-TBL-17).
    fn apply(&mut self, cx: &mut Context<Self>) {
        // Clicking Apply doesn't take the keyboard from the value field, so what was typed there and not yet
        // committed is taken now (0.4.4's editor lost focus first).
        if let (Some(built), Some(column)) = (&self.bulk, self.bulk_column)
            && let Some(typed) = cells::pending_edit(&built.cell, &self.bulk_value, cx)
            && let Some(value) = cells::committed_text(cells::kind_of(&self.all[column].def), &self.bulk_value, &typed)
        {
            self.bulk_value = value.clone();
            if let Some(b) = &mut self.bulk {
                // The field shows it already: Ctrl+Z must not read it as typing to throw away.
                b.shown = Some((value, false));
            }
            self.check_bulk(cx);
        }
        let Some(column) = self.bulk_column.filter(|_| self.apply_blocked().is_none()) else { return };
        let value = self.bulk_value.clone();
        let label = self.all[column].def.label.clone();
        let batch = new_batch();
        let mut edited = Vec::new();
        let targets: Vec<RecordId> = self.rows.iter().copied().filter(|id| self.selected.contains(id)).collect();
        for id in targets {
            if ap_model::query::values_equal(&self.value_of(id, column, cx).0, &value) {
                continue;
            }
            if self.write(id, column, &value, false, batch, cx) {
                edited.push(id);
            }
        }
        if edited.is_empty() {
            cx.emit(TableEvent::Status(model::already_status(self.selected.len(), &label, &value).into()));
            return;
        }
        let undo_key = crate::commands::Command::Undo.gesture_text();
        let status = model::applied_status(&label, &value, edited.len(), &undo_key);
        self.undo.push(Entry { batch, records: edited.clone(), text: model::applied_text(&label, &value, edited.len()), cell: None });
        self.redo.clear();
        for id in edited {
            for c in 0..self.all.len() {
                self.resync(id, c);
            }
        }
        cx.emit(TableEvent::Status(status.into()));
        self.edited(cx);
    }

    // ── Undo ────────────────────────────────────────────────────────────────

    /// An edit made from outside the table (the bulk extension switch, AP-TBL-21) joins the table's undo stack and the
    /// touched cells reload.
    pub fn record_external(&mut self, batch: BatchId, records: Vec<RecordId>, text: String, cx: &mut Context<Self>) {
        for &id in &records {
            for c in 0..self.all.len() {
                self.resync(id, c);
            }
        }
        self.undo.push(Entry { batch, records, text, cell: None });
        self.redo.clear();
        self.edited(cx);
    }

    /// Ctrl+Z / Ctrl+Y with the table open (AP-TBL-20): typing not yet committed is thrown away first; else the
    /// table's last edit, on each record whose newest step is still the table's.
    pub fn history(&mut self, undo: bool, window: &mut Window, cx: &mut Context<Self>) {
        if undo {
            let mut discarded = false;
            for b in self.built.values_mut().chain(self.bulk.iter_mut()) {
                if !cells::has_focus(&b.cell, window, cx) {
                    continue;
                }
                discarded |= cells::discard_typing(&b.cell, window, cx);
                // A text field holding typing it hasn't committed shows its value again.
                if let (Cell::Text(input), Some((shown, _))) = (&b.cell, &b.shown)
                    && input.read(cx).value() != shown.as_str()
                {
                    let shown = shown.clone();
                    input.update(cx, |input, cx| input.set_value(shown, window, cx));
                    discarded = true;
                }
            }
            if discarded {
                return;
            }
        }
        let entry = if undo { self.undo.pop() } else { self.redo.pop() };
        let Some(entry) = entry else { return };
        let now = clock::now();
        let done = self.document.update(cx, |d, cx| {
            let done = if undo {
                d.store.undo_batch(&entry.records, entry.batch, now)
            } else {
                d.store.redo_batch(&entry.records, entry.batch)
            };
            cx.notify();
            done
        });
        for &id in &done {
            for c in 0..self.all.len() {
                self.resync(id, c);
            }
        }
        cx.emit(TableEvent::Status(model::history_status(undo, &entry.text).into()));
        if undo {
            self.redo.push(entry);
        } else {
            self.undo.push(entry);
        }
        self.edited(cx);
    }
}

/// The properties a table of `type_name` can show (AP-TBL-08, -13): the schema's, then its extension fields; a type
/// without a schema takes the keys its rows hold, as text.
fn columns_of(doc: &Document, type_name: &str, rows: &[RecordId]) -> Vec<Column> {
    let store = &doc.store;
    let Some(schema) = store.schema(type_name) else {
        let keys = rows.iter().flat_map(|&id| store.values(id).iter().map(|(k, _)| k.to_owned()).collect::<Vec<_>>());
        return model::raw_columns(keys).into_iter().map(|def| Column { def, field: None }).collect();
    };
    let mut out: Vec<Column> = schema
        .properties
        .iter()
        .map(|d| {
            let mut def = d.clone();
            if def.label.is_empty() {
                def.label = crate::editor::form::prettify(&def.key);
            }
            Column { def, field: None }
        })
        .collect();
    let schemas: Arc<Vec<ap_ext::ExtensionSchema>> = doc.extension_schemas(type_name);
    for s in schemas.iter() {
        for f in s.fields() {
            out.push(Column { def: f.def.clone(), field: Some(f.clone()) });
        }
    }
    out
}
