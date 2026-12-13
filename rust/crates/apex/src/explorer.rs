//! The Explorer (AP-BRW): the install's GDTs as a tree (GDT → type → asset, or type → asset; collapsed by default, rows
//! built only for expanded groups), and under it the Filters box, as APE has it: Name, Types, GDTs and Values. A
//! filter keeps the tree, narrowed to what matches: a name's hits sit under their GDTs with the match highlighted,
//! shipped hits after them. Rows select singly or in sets (Ctrl and Shift click), and a right-click opens the row's
//! menu (AP-BRW-33).
//!
//! `rows` builds the rows from the document, `filters` is the Filters box's data, and `view` draws the pane and runs
//! its commands.

use std::cell::{Cell, RefCell};
use std::collections::HashSet;
use std::ops::Range;
use std::rc::Rc;
use std::sync::Arc;

use ap_model::chips::QueryChips;
use ap_model::query::{self, Existing, Facet, Matcher, QueryToken};
use ap_model::record::{GdtId, RecordId};
use ap_model::store::UNKNOWN_TYPE;
use titanium::prelude::*;

use crate::commands::Command;
use crate::document::{CorpusKey, Document};
use crate::guard::GuardedSpawn as _;
use crate::palette_scan::{self, Gate};

pub(crate) mod bulk;
pub(crate) mod filters;
pub(crate) mod hidden;
pub(crate) mod pane;
mod rows;
mod types;

pub use types::{code_of, glyph_of, icon_of, kind_of};
pub(crate) use rows::View;
pub(crate) mod view;

use rows::{Row, Tree, group_counts};

/// Auto-expand filtered groups when the hits are this few or fewer (AP-BRW).
const AUTO_EXPAND: usize = 2000;

/// The line an empty result says, with the way back right under it (AP-BRW-28).
pub const NO_MATCH: &str = "No assets match. Shorten the name or remove a filter.";

/// More GDTs than this touched at once is not "a single-asset change": everything is built again.
const SPLICE_LIMIT: usize = 4;

/// How many assets each live GDT holds, to tell which ones a change touched.
fn gdt_counts(doc: &Document) -> std::collections::HashMap<GdtId, usize> {
    doc.store.gdts().filter(|(_, g)| g.is_live()).map(|(id, g)| (id, g.assets().len())).collect()
}

/// How long a search may run before the status bar says "Searching…" (AP-BRW-16): a quick one never flashes it.
const SEARCHING_DELAY: std::time::Duration = std::time::Duration::from_millis(150);

/// The assets a search found, and what it was the answer to: the search's text and the state of the store.
struct Found {
    key: FoundKey,
    /// In record order, as a pass over the store finds them.
    ids: Arc<Vec<RecordId>>,
}

type FoundKey = (String, CorpusKey);

/// A search running off the UI thread (AP-BRW-16): what it answers, and the task that takes its answer.
struct Scan {
    key: FoundKey,
    _task: Task<()>,
    _slow: Task<()>,
}

/// How long the GDTs may load before the Explorer says so (AP-BRW-08): a quick load never flashes the line.
const LOADING_DELAY: std::time::Duration = std::time::Duration::from_millis(150);

/// What the Explorer says in place of its rows while the GDTs load (AP-BRW-08): nothing until the delay has passed.
pub fn loading_line(loading: bool, delay_passed: bool) -> Option<&'static str> {
    (loading && delay_passed).then_some("Loading GDTs…")
}

/// How the tree is grouped (AP-BRW-09): by GDT file, or by type.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Grouping {
    #[default]
    Gdt,
    Type,
}

pub struct Explorer {
    document: Option<Entity<Document>>,
    /// The View options that shape the rows (issue #1), from ui.json.
    pub(crate) view: rows::View,
    /// The Filters box's rows (filters.rs): the Name box, then Types, GDTs and Values.
    pub input: Entity<TextInput>,
    pub(crate) types_input: Entity<TextInput>,
    pub(crate) gdts_input: Entity<TextInput>,
    pub(crate) values_input: Entity<TextInput>,
    /// Which rows are on: one switched off keeps its text and filters nothing.
    pub(crate) rows_on: [bool; 4],
    /// Filters set from elsewhere, which have no row: Show changed assets, the status bar's problems count.
    pub(crate) only: Vec<String>,
    /// The rows as one search (`filters::compose`), which the matcher and the stock search read.
    chips: QueryChips,
    /// How many assets the list shows, of how many there are (the status bar's count).
    shown: (usize, usize),
    /// The Filters box as a place the keyboard can be in (F6, ↓ into the list).
    pub(crate) filters_focus: titanium::actions::FocusHandle,
    rows: Vec<Row>,
    expanded: HashSet<String>,
    /// Groups expanded because a filter matched few enough; dropped when the filter changes.
    auto: HashSet<String>,
    /// Derived assets folded shut (they show under their parent until then, AP-BRW-12).
    folded: HashSet<RecordId>,
    /// The row the keyboard is on, and the one Paste, Rename and Delete act on.
    pub selected: Option<RecordId>,
    /// Every selected asset (Ctrl+click, Shift+click); headings are never in it (AP-BRW-31).
    selection: Vec<RecordId>,
    /// Where a Shift+click range starts.
    anchor: Option<RecordId>,
    /// A group row picked as the place Paste goes (its key).
    selected_group: Option<String>,
    grouping: Grouping,
    /// The cut-off note when the flat list was capped.
    pub note: SharedString,
    /// The type facet over a name search's results (AP-BRW-23), and the row it makes.
    facet: Option<String>,
    facets: Vec<Facet>,
    /// What an empty list says (AP-BRW-28); `None` while there are rows.
    empty: Option<SharedString>,
    /// The types and GDTs that exist: a `type:` or `gdt:` that names one is exact (AP-BRW-18).
    existing: Existing,
    /// What the Types and GDTs lists offer, kept until the document changes.
    options: RefCell<Option<Rc<filters::Options>>>,
    /// The find box of whichever of those lists is open.
    find: Entity<TextInput>,
    /// The Values list's new condition: key, comparison, value; Enter in either adds it to the Values box.
    pub(crate) prop_key: Entity<TextInput>,
    pub(crate) prop_value: Entity<TextInput>,
    pub(crate) prop_op: &'static str,
    _prop_events: Vec<Subscription>,
    /// The list takes the keyboard on its next draw (Show in tree): its focus handle lives in element state, which
    /// only a render can reach.
    pub(crate) focus_pending: bool,
    /// The asset the tabs have open, which the unfiltered tree opens the GDT of (AP-BRW-10). The workbench keeps it.
    pub(crate) active: Rc<Cell<Option<RecordId>>>,
    /// How many assets each GDT held when the list was last built.
    seen: std::collections::HashMap<GdtId, usize>,
    pub(crate) filter_scroll: UniformListScrollHandle,
    /// The list as it was before the open asset was shown (explorer/hidden.rs); Back puts it back. A change to the
    /// filters or the grouping by hand drops it.
    back: Option<hidden::Before>,
    /// Bumped whenever the rows are built, so the hidden-asset answer knows when it is stale.
    rows_gen: u64,
    hidden_memo: Cell<hidden::HiddenMemo>,
    /// What the search last found; good while the search's text and the store stay as they were.
    found: Option<Found>,
    /// The search running off the UI thread, which a newer one overtakes (`gate`). The rows stay as they were until
    /// its answer lands.
    scan: Option<Scan>,
    gate: Gate,
    /// That search has run for [`SEARCHING_DELAY`]: the status bar says so.
    scan_slow: bool,
    /// The state of the store the rows were built from. A search may only wait on another thread while the rows on
    /// screen are still true of the store.
    built: Option<CorpusKey>,
    /// The GDTs are loading, and have been for [`LOADING_DELAY`] (AP-BRW-08).
    loading: bool,
    loading_shown: bool,
    loading_timer: Option<Task<()>>,
    me: WeakEntity<Explorer>,
    /// The stock library's side of the search: the source filter, the cards, the stock rows (stock/explorer.rs).
    pub(crate) stock: crate::stock::explorer::ExplorerStock,
    _input_events: Vec<Subscription>,
    _find_events: Subscription,
}

impl Explorer {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        use filters::Row as F;
        // The Filters box comes back as it was left; with nothing saved, the boxes are empty and every row is off.
        let saved = crate::persist::settings::snapshot(cx).explorer_filters.clone().unwrap_or_default();
        let mut boxed = |row: F, value: &str| {
            let value = value.to_owned();
            cx.new(|cx| {
                let mut input = text_input(row.placeholder(), window, cx);
                if !value.is_empty() {
                    input.set_value(value, window, cx);
                }
                input
            })
        };
        let input = boxed(F::Name, &saved.name);
        let types_input = boxed(F::Types, &saved.types);
        let gdts_input = boxed(F::Gdts, &saved.gdts);
        let values_input = boxed(F::Values, &saved.values);
        // Each box filters as it is typed in; Enter in any of them opens the first result as a kept tab (AP-BRW).
        let events = Self::subscribe_filter_inputs([(F::Name, &input), (F::Types, &types_input), (F::Gdts, &gdts_input), (F::Values, &values_input)], window, cx);
        let find = cx.new(|cx| text_input("Find", window, cx));
        let prop_key = cx.new(|cx| text_input("Any property", window, cx));
        let prop_value = cx.new(|cx| text_input("value", window, cx));
        let prop_events = [&prop_key, &prop_value]
            .into_iter()
            .map(|field| {
                cx.subscribe_in(field, window, |this: &mut Explorer, _, event: &TextInputEvent, window, cx| {
                    if matches!(event, TextInputEvent::PressEnter { .. }) {
                        this.commit_prop_fields(window, cx);
                    }
                })
            })
            .collect();
        let find_events = cx.subscribe(&find, |_: &mut Self, _, event: &TextInputEvent, cx| {
            if matches!(event, TextInputEvent::Change) {
                cx.notify();
            }
        });
        let mut this = Explorer {
            document: None,
            input,
            types_input,
            gdts_input,
            values_input,
            rows_on: saved.on,
            only: Vec::new(),
            chips: QueryChips::new(),
            shown: (0, 0),
            filters_focus: cx.focus_handle(),
            rows: Vec::new(),
            expanded: HashSet::new(),
            auto: HashSet::new(),
            folded: HashSet::new(),
            selected: None,
            selection: Vec::new(),
            anchor: None,
            selected_group: None,
            grouping: Grouping::Gdt,
            view: rows::View::default(),
            note: SharedString::default(),
            facet: None,
            facets: Vec::new(),
            empty: None,
            existing: Existing::default(),
            options: RefCell::new(None),
            find,
            prop_key,
            prop_value,
            prop_op: "=",
            _prop_events: prop_events,
            focus_pending: false,
            active: Rc::new(Cell::new(None)),
            seen: std::collections::HashMap::new(),
            filter_scroll: UniformListScrollHandle::new(),
            back: None,
            rows_gen: 0,
            hidden_memo: Cell::new(None),
            found: None,
            scan: None,
            gate: Gate::default(),
            scan_slow: false,
            built: None,
            loading: false,
            loading_shown: false,
            loading_timer: None,
            me: cx.weak_entity(),
            stock: Default::default(),
            _input_events: events,
            _find_events: find_events,
        };
        this.sync_query(cx);
        // Apex starts by loading the GDTs.
        this.set_loading(true, cx);
        this
    }

    fn subscribe_filter_inputs(
        fields: [(filters::Row, &Entity<TextInput>); 4],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<Subscription> {
        fields
            .into_iter()
            .map(|(row, field)| {
                cx.subscribe_in(field, window, move |this: &mut Self, _, event: &TextInputEvent, _, cx| match event {
                    TextInputEvent::Change => this.on_typed(row, cx),
                    TextInputEvent::PressEnter { .. } => {
                        this.settle(cx);
                        if let Some(id) = this.first_target(cx) {
                            this.select_only(id, cx);
                            cx.emit(Open { id, preview: false });
                        }
                    }
                    _ => {}
                })
            })
            .collect()
    }

    /// The GDTs began loading (or stopped): the line that says so shows once [`LOADING_DELAY`] has passed (AP-BRW-08).
    pub fn set_loading(&mut self, loading: bool, cx: &mut Context<Self>) {
        self.loading = loading;
        self.loading_shown = false;
        self.loading_timer = loading.then(|| {
            cx.spawn(async move |this, cx| {
                cx.background_executor().timer(LOADING_DELAY).await;
                this.update(cx, |this, cx| {
                    this.loading_shown = this.loading;
                    cx.notify();
                })
                .ok();
            })
        });
        cx.notify();
    }

    /// The line the rows give way to while the GDTs load, once it is due.
    pub fn loading_line(&self) -> Option<&'static str> {
        loading_line(self.loading, self.loading_shown)
    }

    /// Whether the search has a name word (the stock cards and the source filter show then).
    pub(crate) fn has_name_word(&self) -> bool {
        !query::first_name_word(&self.tokens()).is_empty()
    }

    /// Anything filters the list: a row that is on and holds something, or a filter set from elsewhere.
    pub fn has_filter(&self) -> bool {
        !self.chips.query().trim().is_empty()
    }

    pub fn set_document(&mut self, document: Entity<Document>, cx: &mut Context<Self>) {
        self.set_loading(false, cx);
        self.document = Some(document);
        self.refresh_existing(cx);
        self.reapply(cx);
    }

    /// The tree follows the document: pins and renames change rows, deletes drop them.
    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        if self.document.is_some() {
            self.prune_selection(cx);
            self.refresh_existing(cx);
            self.reapply(cx);
        }
    }

    fn prune_selection(&mut self, cx: &mut Context<Self>) {
        let live = self.selected_assets(cx);
        if live.len() != self.selection.len() {
            self.selection = live;
            if self.selected.is_some_and(|s| !self.selection.contains(&s)) {
                self.selected = self.selection.last().copied();
            }
        }
    }

    /// The store changed by a single-asset change (new, duplicate, rename, delete, an undo of one): `touched` are the
    /// GDTs its events named, and a GDT whose asset count differs from the last time is one too. In the plain
    /// unfiltered GDT tree only those GDTs' rows are built again and spliced in, so the other groups, what is open and
    /// the scroll stay (AP-BRW-15). A filter, a search still being typed, the by-type tree, a GDT that left, a changed
    /// Pinned section or many GDTs at once fall back to building everything.
    pub fn follow_store(&mut self, touched: &[GdtId], cx: &mut Context<Self>) {
        let Some(document) = self.document.clone() else { return };
        let counts = gdt_counts(document.read(cx));
        let mut gdts: Vec<GdtId> = touched.to_vec();
        gdts.extend(counts.iter().filter(|(g, n)| self.seen.get(g) != Some(n)).map(|(g, _)| *g));
        gdts.sort_unstable_by_key(|g| g.index());
        gdts.dedup();
        let vanished = self.seen.keys().any(|g| !counts.contains_key(g));
        let plain = self.grouping == Grouping::Gdt
            && self.scan.is_none()
            && !self.has_filter()
            && !vanished
            && gdts.len() <= SPLICE_LIMIT
            && self.pinned_section_holds(document.read(cx));
        if !plain {
            self.refresh(cx);
            return;
        }
        self.prune_selection(cx);
        self.refresh_existing(cx);
        self.open_active(cx);
        let doc = document.read(cx);
        let tree = Tree { doc, hits: None, grouping: self.grouping, expanded: &self.expanded, folded: &self.folded, auto_limit: AUTO_EXPAND, view: self.view };
        rows::splice_gdts(&mut self.rows, &tree, &mut self.auto, &gdts);
        self.rows_gen += 1;
        let total = doc.store.records().count();
        self.shown = (total, total);
        self.empty = self.empty_text(total, false, total);
        cx.notify();
    }

    /// The Pinned section lists what the pins name now (a pinned asset deleted or renamed would change it).
    fn pinned_section_holds(&self, doc: &Document) -> bool {
        let shown: Vec<RecordId> =
            self.rows.iter().filter_map(|r| if let Row::Asset { id, pinned_entry: true, .. } = r { Some(*id) } else { None }).collect();
        let wanted: Vec<RecordId> = doc.nav.pinned.iter().filter_map(|n| doc.store.find(n)).collect();
        let has_heading = matches!(self.rows.first(), Some(Row::Heading(_)));
        shown == wanted && has_heading != doc.nav.pinned.is_empty()
    }

    fn refresh_existing(&mut self, cx: &App) {
        let Some(doc) = self.document.as_ref().map(|d| d.read(cx)) else { return };
        let store = &doc.store;
        let types: HashSet<&str> = store.records().map(|(_, r)| r.type_name()).collect();
        self.existing = Existing::new(types.iter().copied(), store.gdts().filter(|(_, g)| g.is_live()).map(|(_, g)| g.name()));
        *self.options.borrow_mut() = None;
        self.seen = gdt_counts(doc);
    }

    pub fn grouping(&self) -> Grouping {
        self.grouping
    }

    /// How many assets the list shows, of how many there are.
    pub fn counts(&self) -> (usize, usize) {
        self.shown
    }

    /// A search has been running long enough to say so (AP-BRW-16).
    pub fn searching(&self) -> bool {
        self.scan.is_some() && self.scan_slow
    }

    /// The keyboard is in one of the Filters' boxes.
    pub(crate) fn filters_focused(&self, window: &Window, cx: &App) -> bool {
        self.filters_focus.contains_focused(window, cx)
    }

    /// Enter in the Values list's key or value: the condition joins the Values box, and the fields clear.
    pub(crate) fn commit_prop_fields(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (key, value) = (self.prop_key.read(cx).value().to_string(), self.prop_value.read(cx).value().to_string());
        let Some(condition) = filters::condition_text(&key, self.prop_op, &value) else { return };
        self.prop_key.update(cx, |i, cx| i.set_value("", window, cx));
        self.prop_value.update(cx, |i, cx| i.set_value("", window, cx));
        let text = filters::add_condition(&self.values_input.read(cx).value(), &condition);
        self.set_row_text(filters::Row::Values, &text, window, cx);
    }

    /// The View options changed (issue #1): the rows are built again in the new order and shape.
    pub fn set_view(&mut self, view: View, cx: &mut Context<Self>) {
        if self.view != view {
            self.view = view;
            self.reapply(cx);
        } else {
            // Marks and density are read as the rows draw.
            cx.notify();
        }
    }

    pub fn set_grouping(&mut self, grouping: Grouping, cx: &mut Context<Self>) {
        if self.grouping != grouping {
            self.grouping = grouping;
            self.selected_group = None;
            self.auto.clear();
            self.back = None;
            self.reapply(cx);
        }
    }

    /// The selected assets that are still in the session, in the order they were picked.
    pub fn selected_assets(&self, cx: &App) -> Vec<RecordId> {
        let Some(doc) = &self.document else { return Vec::new() };
        let store = &doc.read(cx).store;
        self.selection.iter().copied().filter(|&id| store.record(id).is_live()).collect()
    }

    /// The GDT Paste goes into: the picked group's, else the selected asset's.
    pub fn paste_target(&self, cx: &App) -> Option<GdtId> {
        let doc = self.document.as_ref()?.read(cx);
        if let Some(key) = &self.selected_group
            && let Some(Row::Group { gdt: Some(g), .. }) =
                self.rows.iter().find(|r| matches!(r, Row::Group { key: k, .. } if k == key))
        {
            return Some(*g);
        }
        let id = self.selected?;
        let rec = doc.store.record(id);
        rec.is_live().then(|| rec.gdt())
    }

    /// Makes `id` the only selected asset without opening it.
    pub fn select_only(&mut self, id: RecordId, cx: &mut Context<Self>) {
        self.selection = vec![id];
        self.selected = Some(id);
        self.anchor = Some(id);
        self.selected_group = None;
        cx.notify();
    }

    /// Whether any group is open (Collapse all has something to do).
    pub fn can_collapse_all(&self) -> bool {
        !self.expanded.is_empty() || !self.auto.is_empty()
    }

    /// Collapse all (Ctrl+←): every group closed. A selected asset gives way to the group that held it.
    pub fn collapse_all(&mut self, cx: &mut Context<Self>) {
        let held = self.selected.take();
        self.expanded.clear();
        self.auto.clear();
        if let Some(id) = held {
            self.selection.clear();
            self.selected_group = self.group_key_of(id, cx);
        }
        self.rebuild(cx);
    }

    fn group_key_of(&self, id: RecordId, cx: &App) -> Option<String> {
        let store = &self.document.as_ref()?.read(cx).store;
        let rec = store.record(id);
        Some(match self.grouping {
            Grouping::Gdt => rows::gdt_key(store.gdt(rec.gdt()).name()),
            Grouping::Type => format!("T:{}", rec.type_name()),
        })
    }

    /// Opens the groups holding `id` and selects it (Reveal in Explorer, Alt+F1). A search that hides it is cleared
    /// first. Returns the row to scroll to, and whether the search was cleared.
    pub fn reveal(&mut self, id: RecordId, window: &mut Window, cx: &mut Context<Self>) -> (Option<usize>, bool) {
        let Some(doc) = self.document.clone() else { return (None, false) };
        if !doc.read(cx).store.record(id).is_live() {
            return (None, false);
        }
        self.open_groups_of(id, cx);
        let mut cleared = false;
        let mut at = self.row_of(id);
        if at.is_none() && self.has_filter() {
            // Every row is emptied, not the name alone: a type or a value left in its box would hide the asset again.
            self.clear_filters(window, cx);
            self.open_groups_of(id, cx);
            cleared = true;
            at = self.row_of(id);
        }
        self.select_only(id, cx);
        (at, cleared)
    }

    /// Selects `id` and opens its groups only if the current search lists it (an asset opened from a Radiant link);
    /// a hidden asset leaves the tree as it was. Returns the row to scroll to.
    pub fn reveal_if_listed(&mut self, id: RecordId, cx: &mut Context<Self>) -> Option<usize> {
        let doc = self.document.clone()?;
        if !doc.read(cx).store.record(id).is_live() {
            return None;
        }
        let before = self.expanded.clone();
        self.open_groups_of(id, cx);
        let Some(at) = self.row_of(id) else {
            self.expanded = before;
            self.rebuild(cx);
            return None;
        };
        self.select_only(id, cx);
        Some(at)
    }

    /// Whether a search is typed or chipped (Reveal asks before clearing it).
    pub fn has_search(&self, cx: &App) -> bool {
        !self.chips.query().trim().is_empty() || !self.input.read(cx).value().is_empty()
    }

    fn open_groups_of(&mut self, id: RecordId, cx: &mut Context<Self>) {
        let Some(doc) = self.document.clone() else { return };
        let store = &doc.read(cx).store;
        let rec = store.record(id);
        let gdt_name = store.gdt(rec.gdt()).name().to_owned();
        match self.grouping {
            Grouping::Gdt => {
                self.expanded.insert(rows::gdt_key(&gdt_name));
                self.expanded.insert(format!("t:{gdt_name}:{}", rec.type_name()));
            }
            Grouping::Type => {
                self.expanded.insert(format!("T:{}", rec.type_name()));
            }
        }
        self.rebuild(cx);
    }

    /// The unfiltered GDT tree opens the GDT of the asset the tabs have open, on top of what was opened by hand
    /// (AP-BRW-10); a filtered tree opens every matching GDT instead.
    fn open_active(&mut self, cx: &App) {
        if self.grouping != Grouping::Gdt || self.has_filter() {
            return;
        }
        let (Some(doc), Some(id)) = (self.document.as_ref().map(|d| d.read(cx)), self.active.get()) else { return };
        let store = &doc.store;
        let rec = store.record(id);
        if rec.is_live() && !rec.is_stock() {
            self.expanded.insert(rows::gdt_key(store.gdt(rec.gdt()).name()));
        }
    }

    /// The row showing `id` in the current list (its place in the tree, not in the Pinned section).
    pub fn row_of(&self, id: RecordId) -> Option<usize> {
        self.rows.iter().position(|r| matches!(r, Row::Asset { id: i, pinned_entry: false, .. } if *i == id))
    }

    /// A row's box.
    pub(crate) fn row_input(&self, row: filters::Row) -> &Entity<TextInput> {
        match row {
            filters::Row::Name => &self.input,
            filters::Row::Types => &self.types_input,
            filters::Row::Gdts => &self.gdts_input,
            filters::Row::Values => &self.values_input,
        }
    }

    /// What the boxes hold now.
    fn fields(&self, cx: &App) -> filters::Fields {
        let text = |row: filters::Row| self.row_input(row).read(cx).value().to_string();
        filters::Fields {
            name: text(filters::Row::Name),
            types: text(filters::Row::Types),
            gdts: text(filters::Row::Gdts),
            values: text(filters::Row::Values),
            only: self.only.clone(),
        }
    }

    /// Reads the rows into the search the list is built from. True when the search changed.
    fn sync_query(&mut self, cx: &App) -> bool {
        let query = filters::compose(&self.fields(cx), self.rows_on);
        if query == self.chips.query() {
            return false;
        }
        self.chips.set_query(&query);
        true
    }

    /// Keeps the Filters box for the next run (written a second after the last change).
    fn save_filters(&self, cx: &mut Context<Self>) {
        let f = self.fields(cx);
        let saved = ap_files::settings::ExplorerFilters { name: f.name, types: f.types, gdts: f.gdts, values: f.values, on: self.rows_on };
        if let Some(settings) = crate::persist::settings::get(cx) {
            settings.update(cx, |s, _| s.update(|ui| ui.explorer_filters = Some(saved)));
        }
    }

    /// A row's box was typed in: the row is on (typing in a box that is off would do nothing), and the list follows
    /// each letter, as APE's does (AP-BRW-16). Over a big install the search runs on another thread ([`Self::hits`]).
    fn on_typed(&mut self, row: filters::Row, cx: &mut Context<Self>) {
        if !self.row_input(row).read(cx).value().trim().is_empty() {
            self.rows_on[row.index()] = true;
        }
        self.save_filters(cx);
        if !self.sync_query(cx) {
            cx.notify();
            return;
        }
        self.auto.clear();
        self.back = None;
        crate::stock::explorer::reset_pages(self);
        self.reapply(cx);
    }

    /// Enter and Down mean the filters as they are now: a search still running is finished here, before they act.
    fn settle(&mut self, cx: &mut Context<Self>) {
        if self.scan.is_some() {
            self.drop_scan();
            // Rows nothing vouches for: the search runs here and now.
            self.built = None;
            self.reapply(cx);
        }
    }

    /// Stops waiting for the search on the other thread; it notices and gives up.
    fn drop_scan(&mut self) {
        if self.scan.take().is_some() {
            self.gate.cancel();
        }
        self.scan_slow = false;
    }

    /// The assets the search finds. `None` while they are being found on another thread: the rows stay as they are
    /// until [`Self::scan_done`] builds them.
    ///
    /// A search waits on another thread only over a big install, and only while the rows on screen are still true of
    /// the store (the search's text changed, nothing else). After a change to the store the rows could name an asset
    /// that is gone, so that search runs here.
    fn hits(&mut self, tokens: &[QueryToken], cx: &mut Context<Self>) -> Option<Arc<Vec<RecordId>>> {
        let document = self.document.clone()?;
        let doc = document.read(cx);
        let store_key = doc.corpus_key();
        let key: FoundKey = (self.chips.query(), store_key);
        if let Some(found) = &self.found
            && found.key == key
        {
            return Some(found.ids.clone());
        }
        if self.built == Some(store_key) && palette_scan::filter_wants_async(doc.store.len()) {
            if self.scan.as_ref().is_none_or(|s| s.key != key) {
                self.start_scan(key, tokens.to_vec(), cx);
            }
            return None;
        }
        self.drop_scan();
        let mut matcher = Matcher::new(tokens);
        let ids: Vec<RecordId> = doc.store.records().map(|(id, _)| id).filter(|&id| matcher.matches(&doc.view(id))).collect();
        let ids = Arc::new(ids);
        self.found = Some(Found { key, ids: ids.clone() });
        Some(ids)
    }

    /// Starts the search for `key` on another thread, overtaking any search before it.
    fn start_scan(&mut self, key: FoundKey, tokens: Vec<QueryToken>, cx: &mut Context<Self>) {
        let Some(document) = self.document.clone() else { return };
        let corpus = document.read(cx).scan_corpus();
        let generation = self.gate.keystroke(0);
        let gate = self.gate.clone();
        let work = cx.guarded_spawn(move || palette_scan::scan_all(&corpus, &tokens, &|| !gate.is_current(generation)));
        let answers = key.clone();
        let task = cx.spawn(async move |this, cx| {
            // None: a newer search overtook it, or it failed. Either way the rows wait for the newer one.
            let ids = work.await.flatten();
            this.update(cx, |this, cx| this.scan_done(&answers, ids, cx)).ok();
        });
        let slow = cx.spawn(async move |this, cx| {
            cx.background_executor().timer(SEARCHING_DELAY).await;
            this.update(cx, |this, cx| {
                this.scan_slow = this.scan.is_some();
                cx.notify();
            })
            .ok();
        });
        self.scan_slow = false;
        self.scan = Some(Scan { key, _task: task, _slow: slow });
    }

    /// The other thread's answer to `key`: the rows are built from it, unless a newer search has been asked for since.
    fn scan_done(&mut self, key: &FoundKey, ids: Option<Vec<RecordId>>, cx: &mut Context<Self>) {
        if self.scan.as_ref().is_none_or(|s| s.key != *key) {
            return;
        }
        self.scan = None;
        self.scan_slow = false;
        match ids {
            Some(ids) => self.found = Some(Found { key: key.clone(), ids: Arc::new(ids) }),
            // The search failed on the other thread: it runs here, so the list is never left showing the old one.
            None => self.built = None,
        }
        self.rebuild(cx);
    }

    /// Down from a Filters box moves into the list, on the first asset (AP-BRW).
    pub(crate) fn step_into_list(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.settle(cx);
        focus_tree("explorer", window, cx);
        if let Some(id) = self.first_target(cx) {
            self.select_only(id, cx);
            cx.emit(Open { id, preview: true });
        }
    }

    /// Switches a row on or off; its text stays.
    pub(crate) fn set_row_on(&mut self, row: filters::Row, on: bool, cx: &mut Context<Self>) {
        self.rows_on[row.index()] = on;
        self.filter_changed(cx);
    }

    /// Writes a row's box (a list ticked an item, a condition was added) and switches the row on.
    pub(crate) fn set_row_text(&mut self, row: filters::Row, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        let text = text.to_owned();
        self.row_input(row).clone().update(cx, |input, cx| input.set_value(text, window, cx));
        self.rows_on[row.index()] = true;
        self.filter_changed(cx);
    }

    /// A list's line was ticked: its item goes into the row's box, or out of it.
    pub(crate) fn toggle_item(&mut self, row: filters::Row, item: &str, window: &mut Window, cx: &mut Context<Self>) {
        let text = filters::toggle_item(&self.row_input(row).read(cx).value(), item);
        self.set_row_text(row, &text, window, cx);
    }

    /// Switches a filter that has no row on or off: `is:changed`, `is:problems` (Show assets with problems).
    pub fn toggle_filter(&mut self, raw: &str, cx: &mut Context<Self>) {
        match self.only.iter().position(|o| o.eq_ignore_ascii_case(raw)) {
            Some(at) => {
                self.only.remove(at);
            }
            None => self.only.push(raw.to_owned()),
        }
        self.filter_changed(cx);
    }

    /// Whether the filter `raw` (in any spelling) is part of the search now.
    pub fn has_chip(&self, raw: &str) -> bool {
        self.chips.contains(raw)
    }

    /// Clear (AP-CMD-45): every row emptied and off, as a first run has them, the filters set from elsewhere dropped;
    /// the whole tree comes back.
    pub fn clear_filters(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.rows_on = [false; 4];
        self.set_query("", window, cx);
    }

    /// Shows `text` as the search: its name words, types, GDTs and conditions each go to their row, and the rest
    /// (`is:changed`) is kept beside them (Show changed assets).
    pub fn set_query(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        let fields = filters::split(text);
        for (row, value) in [
            (filters::Row::Name, &fields.name),
            (filters::Row::Types, &fields.types),
            (filters::Row::Gdts, &fields.gdts),
            (filters::Row::Values, &fields.values),
        ] {
            let value = value.clone();
            if !value.is_empty() {
                self.rows_on[row.index()] = true;
            }
            self.row_input(row).clone().update(cx, |input, cx| input.set_value(value, window, cx));
        }
        self.only = fields.only;
        self.filter_changed(cx);
    }

    /// Find assets with this value: the Filters box asks for `key = value` and nothing else. The condition goes in
    /// the Values box; a value with a comma in it (a colour, a vector) cannot, as the box parts its conditions at
    /// commas, so it is kept beside the rows, as Show changed assets is.
    pub fn find_value(&mut self, key: &str, value: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(token) = filters::prop_token(key, "=", value) else { return };
        self.rows_on = [true; 4];
        if filters::fits_values_box(value) {
            self.set_query(&token, window, cx);
            return;
        }
        for row in filters::Row::ALL {
            self.row_input(row).clone().update(cx, |input, cx| input.set_value("", window, cx));
        }
        self.only = vec![token];
        self.filter_changed(cx);
    }

    fn filter_changed(&mut self, cx: &mut Context<Self>) {
        self.save_filters(cx);
        self.sync_query(cx);
        self.auto.clear();
        self.back = None;
        crate::stock::explorer::reset_pages(self);
        self.reapply(cx);
    }

    /// Picks the type facet over a name search's results, or "All" with `None` (AP-BRW-23).
    pub fn set_facet(&mut self, facet: Option<String>, cx: &mut Context<Self>) {
        self.facet = facet;
        self.rebuild(cx);
    }

    /// What Enter and Down in a Filters box open: the first asset row, or, when the search found only shipped assets,
    /// the first stock row (its record is made now).
    fn first_target(&mut self, cx: &mut Context<Self>) -> Option<RecordId> {
        if let Some(id) = self.first_asset() {
            return Some(id);
        }
        let hit = self.rows.iter().find_map(|r| if let Row::Stock { hit, .. } = r { Some(hit.clone()) } else { None })?;
        let document = self.document.clone()?;
        Some(document.update(cx, |d, _| d.stock_record(&hit.engine_type, &hit.name, &hit.zones)))
    }

    /// The first asset row, in the order shown.
    fn first_asset(&self) -> Option<RecordId> {
        self.rows.iter().find_map(|r| match r {
            Row::Asset { id, pinned_entry: false, .. } => Some(*id),
            _ => None,
        })
    }

    /// The query's tokens, a `type:` or `gdt:` that names one that exists marked exact (AP-BRW-18).
    fn tokens(&self) -> Vec<QueryToken> {
        let mut tokens = query::parse(&self.chips.query());
        self.existing.mark(&mut tokens);
        tokens
    }

    /// Builds the list again, first opening the active asset's GDT in the unfiltered tree.
    fn reapply(&mut self, cx: &mut Context<Self>) {
        self.open_active(cx);
        self.rebuild(cx);
    }

    /// What an empty list says; `None` when something is listed.
    fn empty_text(&self, listed: usize, filtered: bool, total: usize) -> Option<SharedString> {
        if listed > 0 {
            return None;
        }
        Some(if filtered || total > 0 {
            NO_MATCH.into()
        } else {
            format!("No GDTs to list. Make one with New GDT ({}).", Command::NewGdt.gesture_text()).into()
        })
    }

    fn rebuild(&mut self, cx: &mut Context<Self>) {
        self.rows_gen += 1;
        let tokens = self.tokens();
        let Some(document) = self.document.clone() else {
            self.rows.clear();
            self.note = SharedString::default();
            self.empty = None;
            return;
        };
        let hits = if tokens.is_empty() {
            self.drop_scan();
            None
        } else {
            match self.hits(&tokens, cx) {
                Some(hits) => Some(hits),
                // Being found on another thread: the rows stay until the answer builds them.
                None => {
                    cx.notify();
                    return;
                }
            }
        };
        self.rows.clear();
        self.note = SharedString::default();
        self.empty = None;
        let doc = document.read(cx);
        self.built = Some(doc.corpus_key());
        let total = doc.store.records().count();
        let mut need = None;
        let mut listed = total;
        self.stock.flat = false;
        if tokens.is_empty() {
            self.facet = None;
            self.facets.clear();
            self.shown = (total, total);
            let tree = Tree { doc, hits: None, grouping: self.grouping, expanded: &self.expanded, folded: &self.folded, auto_limit: AUTO_EXPAND, view: self.view };
            self.rows = rows::build(&tree, &mut self.auto);
        } else if !query::first_name_word(&tokens).is_empty() {
            let stock_query = self.stock.query_for(&tokens, cx);
            let hits = hits.unwrap_or_default();
            need = self.build_flat(doc, &tokens, &hits, total, stock_query);
            listed = self.rows.len() + usize::from(need.is_some());
        } else {
            self.facet = None;
            self.facets.clear();
            let hits: HashSet<RecordId> = hits.unwrap_or_default().iter().copied().collect();
            self.shown = (hits.len(), total);
            listed = hits.len();
            let tree = Tree { doc, hits: Some(&hits), grouping: self.grouping, expanded: &self.expanded, folded: &self.folded, auto_limit: AUTO_EXPAND, view: self.view };
            self.rows = rows::build(&tree, &mut self.auto);
        }
        self.empty = self.empty_text(listed, !tokens.is_empty(), total);
        cx.notify();
        if let Some(need) = need {
            crate::stock::explorer::request(self, need, cx);
        }
    }

    fn is_open(&self, key: &str) -> bool {
        self.expanded.contains(key) || self.auto.contains(key)
    }

    /// A name search: the hits (as many as the search shows) under their GDTs in the tree, the first name word
    /// highlighted, the stock library's hits after them. The type facets count the whole result and a picked one
    /// narrows the list (AP-BRW-23).
    fn build_flat(
        &mut self,
        doc: &Document,
        tokens: &[QueryToken],
        found: &[RecordId],
        total: usize,
        stock_query: Option<ap_stock::StockQuery>,
    ) -> Option<crate::stock::explorer::StockNeed> {
        use crate::stock::explorer::{StockNeed, locals_of};
        use crate::stock::search;
        let word = query::first_name_word(tokens).to_string();
        let views: Vec<_> = found.iter().map(|&id| doc.view(id)).collect();
        let source = self.stock.source;
        let use_local = source.uses_local() || stock_query.is_none();
        let use_stock = stock_query.is_some() && source.uses_stock();
        let local_hits = views.len();
        self.stock.local_hits = local_hits;
        let groups: Vec<Vec<&_>> = if use_local { vec![views.iter().collect()] } else { Vec::new() };
        // The stock library's side of the same search (None: it does not apply, or its answer is still on its way).
        let answered = stock_query.as_ref().and_then(|q| self.stock.answer(q).cloned());
        let pending = use_stock && answered.is_none();
        // Facets count the whole result set; a selected facet narrows the list, not the query.
        let mut counts: std::collections::HashMap<String, usize> = query::type_counts(&groups).into_iter().collect();
        if use_stock && let Some(state) = &answered {
            for (kind, n) in &state.result.kind_counts {
                *counts.entry(kind.clone()).or_insert(0) += n;
            }
        }
        let by_type = query::sort_counts(counts.into_iter().collect());
        let facet = if pending {
            self.facet.clone()
        } else {
            let effective = query::effective_facet(&by_type, self.facet.as_deref()).map(str::to_owned);
            self.facet = effective.clone();
            effective
        };
        self.facets = query::build_facets(&by_type, facet.as_deref());
        let ranked = query::rank_results(&groups, facet.as_deref(), &word);
        // The hits keep their place in the tree: under their GDT (and type), as a filter's do.
        let hits: HashSet<RecordId> = ranked.rows.iter().map(|v| v.id).collect();
        let tree = Tree { doc, hits: Some(&hits), grouping: self.grouping, expanded: &self.expanded, folded: &self.folded, auto_limit: AUTO_EXPAND, view: self.view };
        let mut rows = rows::build(&tree, &mut self.auto);
        for row in &mut rows {
            if let Row::Asset { id, matched, .. } = row {
                *matched = find_ci(doc.store.record(*id).name(), &word);
            }
        }
        let mut note = ranked.note;
        let mut shown = ranked.shown;
        let mut need = None;
        let mut asset_count = None;
        self.stock.more = false;
        if let Some(q) = stock_query {
            let locals = locals_of(
                ranked.rows.iter().map(|v| (doc.store.record(v.id).type_name(), doc.store.record(v.id).name())),
            );
            let type_kinds = search::type_kinds(tokens);
            match answered.as_ref() {
                Some(state) => {
                    asset_count = Some(state.asset_count);
                    if use_stock {
                        shown += match &facet {
                            Some(f) => state.result.kind_counts.get(f).copied().unwrap_or(0),
                            None => state.result.kind_counts.values().sum::<usize>(),
                        };
                        let has_local = |hit: &ap_stock::StockHit| {
                            let bare = ap_stock::types::bare_name(&hit.engine_type, &hit.name);
                            let kind = hit.kind();
                            doc.store
                                .all_named(bare)
                                .iter()
                                .any(|&id| ap_stock::types::kind_of_apex(doc.store.record(id).type_name()) == kind)
                        };
                        let merged = search::merge(state, has_local);
                        rows.extend(
                            merged
                                .rows
                                .iter()
                                .filter(|hit| {
                                    facet.as_deref().is_none_or(|f| hit.kind().eq_ignore_ascii_case(f))
                                })
                                .map(|hit| Row::Stock { hit: (*hit).clone(), matched: find_ci(&hit.name, &word) }),
                        );
                        self.stock.more = merged.more;
                        if merged.more {
                            note = merged.note;
                        }
                    }
                }
                None => need = Some(StockNeed { query: q, locals, type_kinds }),
            }
        }
        self.stock.flat = true;
        self.shown = (shown, total + asset_count.unwrap_or(0));
        self.note = note.into();
        self.rows = rows;
        need
    }

    fn toggle_key(&mut self, key: &str, cx: &mut Context<Self>) {
        if self.is_open(key) {
            self.expanded.remove(key);
            self.auto.remove(key);
        } else {
            self.expanded.insert(key.to_owned());
        }
        self.rebuild(cx);
    }

    /// Applies a tree event; returns the asset to open and whether as the preview tab (a click) or kept (Enter or a
    /// double-click). Ctrl and Shift clicks only select (AP-BRW-31).
    pub fn handle(&mut self, event: TreeEvent, cx: &mut Context<Self>) -> Option<(RecordId, bool)> {
        let preview = !matches!(event, TreeEvent::Activate { .. });
        let (index, toggle, range) = match event {
            TreeEvent::Select { index, toggle, range } => (index, toggle, range),
            TreeEvent::Activate { index } | TreeEvent::ToggleGroup { index } | TreeEvent::Context { index } => {
                (index, false, false)
            }
            TreeEvent::Check { .. } => return None,
        };
        let context = matches!(event, TreeEvent::Context { .. });
        match self.rows.get(index).cloned() {
            Some(Row::Heading(_)) => None,
            Some(Row::Group { key, .. }) => {
                if context {
                    return None;
                }
                self.selection.clear();
                self.selected = None;
                self.selected_group = Some(key.clone());
                self.toggle_key(&key, cx);
                None
            }
            Some(Row::Asset { id, .. }) => {
                self.selected_group = None;
                // The chevron of an asset with derived assets under it: fold or unfold them.
                if matches!(event, TreeEvent::ToggleGroup { .. }) {
                    if !self.folded.remove(&id) {
                        self.folded.insert(id);
                    }
                    self.rebuild(cx);
                    return None;
                }
                if context {
                    // A right-click on a row outside the selection selects it alone, as a Windows tree does.
                    if !self.selection.contains(&id) {
                        self.select_only(id, cx);
                    }
                    return None;
                }
                if toggle {
                    match self.selection.iter().position(|&s| s == id) {
                        Some(at) => {
                            self.selection.remove(at);
                            self.selected = self.selection.last().copied();
                        }
                        None => {
                            self.selection.push(id);
                            self.selected = Some(id);
                        }
                    }
                    self.anchor = Some(id);
                    cx.notify();
                    return None;
                }
                if range {
                    let from = self.anchor.and_then(|a| self.row_of(a)).unwrap_or(index);
                    let (lo, hi) = (from.min(index), from.max(index));
                    let mut picked: Vec<RecordId> = Vec::new();
                    for r in &self.rows[lo..=hi] {
                        if let Row::Asset { id, .. } = r
                            && !picked.contains(id)
                        {
                            picked.push(*id);
                        }
                    }
                    self.selection = picked;
                    self.selected = Some(id);
                    cx.notify();
                    return None;
                }
                self.select_only(id, cx);
                Some((id, preview))
            }
            Some(Row::Stock { hit, .. }) => {
                self.selected_group = None;
                let doc = self.document.clone()?;
                let id = doc.update(cx, |d, _| d.stock_record(&hit.engine_type, &hit.name, &hit.zones));
                // A right-click on a row outside the selection selects it alone; the menu then acts on it.
                if context && self.selection.contains(&id) {
                    return None;
                }
                self.select_only(id, cx);
                (!context).then_some((id, preview))
            }
            None => None,
        }
    }

    /// What the menu and the keys do, told to whoever owns the document (the workbench).
    fn act_item(
        &self,
        label: impl Into<SharedString>,
        command: Command,
        ids: &[RecordId],
        gdt: Option<GdtId>,
    ) -> MenuEntry {
        let me = self.me.clone();
        let ids = ids.to_vec();
        MenuEntry::item(label, move |_, cx| {
            me.update(cx, |_, cx| cx.emit(Act { command, ids: ids.clone(), gdt })).ok();
        })
        .keys(Some(command.action()))
    }

    /// The menu of an asset row (AP-BRW-33): for the whole selection when the row is in it, else for the row alone.
    fn asset_menu(&self, id: RecordId, cx: &App) -> Vec<MenuEntry> {
        let Some(doc) = self.document.as_ref().map(|d| d.read(cx)) else { return Vec::new() };
        let store = &doc.store;
        let ids: Vec<RecordId> = if self.selection.contains(&id) { self.selection.clone() } else { vec![id] };
        let ids: Vec<RecordId> = ids.into_iter().filter(|&i| store.record(i).is_live()).collect();
        let Some(&first) = ids.first() else { return Vec::new() };
        let one = ids.len() == 1;
        let rec = store.record(first);
        let mut menu = Vec::new();
        if one {
            let me = self.me.clone();
            menu.push(MenuEntry::item("Open", move |_, cx| {
                me.update(cx, |_, cx| cx.emit(Open { id: first, preview: false })).ok();
            }));
            menu.push(
                self.act_item(Command::Pin.info().name, Command::Pin, &ids, None)
                    .checked(doc.nav.is_pinned(rec.name())),
            );
        }
        let copy_name =
            if one { Command::CopyName.info().name.to_owned() } else { format!("Copy {} names", ids.len()) };
        menu.push(self.act_item(copy_name, Command::CopyName, &ids, None));
        // Where the file is, as APE offers it (issue #1).
        let saved = ids.iter().any(|&i| store.gdt(store.record(i).gdt()).path().is_some());
        let unsaved = (!saved).then_some("Its GDT isn't saved yet");
        menu.push(self.act_item(Command::CopyGdtPath.info().name, Command::CopyGdtPath, &ids, None).disabled(unsaved));
        menu.push(self.act_item(Command::ShowInFileExplorer.info().name, Command::ShowInFileExplorer, &ids, None).disabled(unsaved));
        menu.push(MenuEntry::Separator);
        menu.push(self.act_item(Command::CutAssets.info().name, Command::CutAssets, &ids, None));
        menu.push(self.act_item(Command::CopyAssets.info().name, Command::CopyAssets, &ids, None));
        if doc.nav.clip.as_ref().is_some_and(|c| c.ids.iter().any(|&i| store.record(i).is_live())) {
            menu.push(self.act_item(Command::PasteAssets.info().name, Command::PasteAssets, &ids, Some(rec.gdt())));
        }
        menu.push(MenuEntry::Separator);
        if one {
            menu.push(self.act_item(Command::Rename.info().name, Command::Rename, &ids, None));
            menu.push(self.act_item(Command::Duplicate.info().name, Command::Duplicate, &ids, None));
        }
        menu.push(self.act_item(Command::DuplicateTo.info().name, Command::DuplicateTo, &ids, None));
        menu.push(self.act_item(Command::MoveTo.info().name, Command::MoveTo, &ids, None));
        if one {
            if !rec.type_name().eq_ignore_ascii_case(UNKNOWN_TYPE) {
                menu.push(self.act_item(Command::Derive.info().name, Command::Derive, &ids, None));
            }
            if rec.parent().is_some() {
                menu.push(self.act_item(Command::Underive.info().name, Command::Underive, &ids, None));
            }
            if ap_model::store::is_weapon_type(rec.type_name()) && !rec.type_name().eq_ignore_ascii_case(UNKNOWN_TYPE) {
                menu.push(self.act_item(
                    Command::ChangeWeaponClass.info().name,
                    Command::ChangeWeaponClass,
                    &ids,
                    None,
                ));
            }
            menu.push(self.act_item(Command::Delete.info().name, Command::Delete, &ids, None));
        }
        // Revert and reset (issue #1): what changed this session, a derived asset's own values, the deffile defaults.
        menu.push(MenuEntry::Separator);
        let changed = ids.iter().any(|&i| store.record(i).has_session_edits());
        menu.push(
            self.act_item(Command::RevertToSaved.info().name, Command::RevertToSaved, &ids, None)
                .disabled((!changed).then_some("Nothing changed this session")),
        );
        let derived = ids.iter().any(|&i| store.record(i).parent().is_some());
        menu.push(
            self.act_item(Command::RemoveOverrides.info().name, Command::RemoveOverrides, &ids, None)
                .disabled((!derived).then_some("Only a derived asset has overrides")),
        );
        menu.push(self.act_item(Command::ResetToDefaults.info().name, Command::ResetToDefaults, &ids, None));
        if ids.len() >= 2 {
            menu.push(MenuEntry::Separator);
            let same_type = ids.iter().all(|&i| store.record(i).type_name().eq_ignore_ascii_case(rec.type_name()));
            if same_type {
                menu.push(self.act_item(format!("Compare {} assets", ids.len()), Command::Compare, &ids, None));
            }
        }
        menu
    }

    /// The menu of a stock row: Open, Use in map… (when Dragon carries stock assets here), Create local copy…, Copy
    /// name (AP-BRW-33).
    fn stock_menu(&self, hit: &ap_stock::StockHit, cx: &App) -> Vec<MenuEntry> {
        let Some(doc) = self.document.as_ref().map(|d| d.read(cx)) else { return Vec::new() };
        let Some(id) = doc.store.find_stock(&hit.engine_type, &hit.name) else { return Vec::new() };
        let ids = [id];
        let me = self.me.clone();
        let mut menu = vec![MenuEntry::item("Open", move |_, cx| {
            me.update(cx, |_, cx| cx.emit(Open { id, preview: false })).ok();
        })];
        if self.stock.stock.as_ref().is_some_and(|s| s.read(cx).use_ok()) {
            menu.push(self.act_item(Command::UseInMap.info().name, Command::UseInMap, &ids, None));
        }
        menu.push(self.act_item(Command::CreateLocalCopy.info().name, Command::CreateLocalCopy, &ids, None));
        menu.push(self.act_item(Command::CopyName.info().name, Command::CopyName, &ids, None));
        menu
    }

    /// The menu of a group row: fold it, add to its GDT, pin it, collapse everything, paste into it.
    fn group_menu(&self, index: usize, cx: &App) -> Vec<MenuEntry> {
        let Some(Row::Group { key, gdt, .. }) = self.rows.get(index) else { return Vec::new() };
        let Some(doc) = self.document.as_ref().map(|d| d.read(cx)) else { return Vec::new() };
        let me = self.me.clone();
        let toggle_key = key.clone();
        let open = self.is_open(key);
        let mut menu = vec![MenuEntry::item(if open { "Collapse" } else { "Expand" }, move |_, cx| {
            me.update(cx, |e, cx| e.toggle_key(&toggle_key, cx)).ok();
        })];
        let gdt_row = if key.starts_with("g:") { *gdt } else { None };
        if let Some(g) = gdt_row {
            menu.push(self.act_item("New asset in this GDT…", Command::NewAsset, &[], Some(g)));
        }
        if self.can_collapse_all() {
            menu.push(self.act_item(Command::CollapseAll.info().name, Command::CollapseAll, &[], None));
        }
        if let Some(g) = gdt_row {
            let name = doc.store.gdt(g).name();
            menu.push(self.act_item("Pin this GDT", Command::Pin, &[], Some(g)).checked(doc.nav.is_gdt_pinned(name)));
            // Where the file is, and its changes (issue #1).
            let unsaved = doc.store.gdt(g).path().is_none().then_some("This GDT isn't saved yet");
            menu.push(MenuEntry::Separator);
            menu.push(self.act_item(Command::ShowInFileExplorer.info().name, Command::ShowInFileExplorer, &[], Some(g)).disabled(unsaved));
            menu.push(self.act_item(Command::CopyGdtPath.info().name, Command::CopyGdtPath, &[], Some(g)).disabled(unsaved));
            let changed: Vec<RecordId> =
                doc.store.gdt(g).assets().iter().copied().filter(|&i| doc.store.record(i).has_session_edits()).collect();
            let label = match changed.len() {
                0 => Command::RevertToSaved.info().name.to_owned(),
                n => format!("{} ({})", Command::RevertToSaved.info().name, crate::workbench::plural(n, "asset")),
            };
            menu.push(
                self.act_item(label, Command::RevertToSaved, &changed, Some(g))
                    .disabled(changed.is_empty().then_some("Nothing changed this session")),
            );
        }
        if let Some(g) = gdt
            && doc.nav.clip.as_ref().is_some_and(|c| c.ids.iter().any(|&i| doc.store.record(i).is_live()))
        {
            menu.push(MenuEntry::Separator);
            menu.push(self.act_item(Command::PasteAssets.info().name, Command::PasteAssets, &[], Some(*g)));
        }
        menu
    }
}

/// Where `needle` first occurs in `haystack`, ignoring ASCII case, as a byte range.
fn find_ci(haystack: &str, needle: &str) -> Option<Range<usize>> {
    if needle.is_empty() {
        return None;
    }
    let h = haystack.to_ascii_lowercase();
    let at = h.find(&needle.to_ascii_lowercase())?;
    Some(at..at + needle.len())
}

/// Open this asset: as the preview tab, or kept (AP-EDT).
pub struct Open {
    pub id: RecordId,
    pub preview: bool,
}

impl EventEmitter<Open> for Explorer {}

/// A command from the Explorer's menu: on these assets, or on this GDT's row.
pub struct Act {
    pub command: Command,
    pub ids: Vec<RecordId>,
    pub gdt: Option<GdtId>,
}

impl EventEmitter<Act> for Explorer {}

impl TreeSource for Explorer {
    fn row_count(&self) -> usize {
        self.rows.len()
    }

    fn row(&self, index: usize, cx: &App) -> Option<TreeRow> {
        match self.rows.get(index)? {
            Row::Heading(label) => Some(TreeRow::Group(TreeGroup::heading(label.clone()))),
            Row::Group { label, depth, count, tip, suffix, pinned, open, members, .. } => {
                let doc = self.document.as_ref()?.read(cx);
                let (changed, problems) = group_counts(doc, members);
                let mut group = TreeGroup::new(label.clone(), !*open).depth(*depth).count(*count).pinned(*pinned).counts(changed, problems);
                if let Some(tip) = tip {
                    group = group.tooltip(tip.clone());
                }
                if let Some(s) = suffix {
                    group = group.suffix(s.clone());
                }
                Some(TreeRow::Group(group))
            }
            Row::Asset { id, depth, suffix, matched, kids, pinned_entry, slot, nested } => {
                let doc = self.document.as_ref()?.read(cx);
                let rec = doc.store.record(*id);
                // The Pinned section lists an asset a second time: its key differs, so the two rows keep their own state.
                let key = if *pinned_entry { format!("pin{}", id.index()) } else { format!("r{}", id.index()) };
                let mut node = TreeNode::new(key, rec.name().to_string())
                    .depth(*depth)
                    .selected(self.selection.contains(id))
                    .favourite(doc.nav.is_pinned(rec.name()))
                    .changed(rec.has_session_edits())
                    .problem(doc.problems.contains(id))
                    .chevron_gap(*slot)
                    // The type's mark, in its family's colour: a shape as well as a hue (issue #1).
                    .glyph(glyph_of(rec.type_name()))
                    .derived(*nested);
                if let Some(icon) = icon_of(rec.type_name()) {
                    node = node.icon(icon);
                } else if let Some(code) = code_of(rec.type_name()) {
                    node = node.code(code);
                }
                if let Some(folded) = kids {
                    node = node.chevron(*folded);
                }
                if crate::persist::settings::snapshot(cx).explorer_stock_marks && self.stock.local_overrides_stock(rec.type_name(), rec.name()) {
                    node = node.tag("stock");
                }
                if let Some(kind) = kind_of(rec.type_name()) {
                    node = node.kind(kind);
                }
                if let Some(s) = suffix {
                    node = node.suffix(s.clone());
                }
                if let Some(m) = matched {
                    node = node.matched(m.clone());
                }
                Some(TreeRow::Node(node))
            }
            Row::Stock { hit, matched } => {
                let doc = self.document.as_ref()?.read(cx);
                let selected = doc
                    .store
                    .find_stock(&hit.engine_type, &hit.name)
                    .is_some_and(|id| self.selection.contains(&id));
                let mut node = TreeNode::new(crate::stock::explorer::row_key(hit), hit.name.clone())
                    .selected(selected)
                    .italic(true)
                    .suffix(crate::stock::search::source_line(hit));
                let shown_type = ap_stock::types::display_type(&hit.engine_type);
                node = node.glyph(glyph_of(&shown_type));
                if let Some(icon) = icon_of(&shown_type) {
                    node = node.icon(icon);
                } else if let Some(code) = code_of(&shown_type) {
                    node = node.code(code);
                }
                if let Some(kind) = kind_of(&shown_type) {
                    node = node.kind(kind);
                }
                if let Some(m) = matched {
                    node = node.matched(m.clone());
                }
                Some(TreeRow::Node(node))
            }
        }
    }

    /// Ticks on the scrollbar where a row is changed or has problems (a folded group counts for what is under it), so
    /// they can be found without scrolling (issue #1). At most one of each per row.
    fn scroll_marks(&self, cx: &App) -> Vec<titanium::list::ScrollMark> {
        let Some(doc) = self.document.as_ref().map(|d| d.read(cx)) else { return Vec::new() };
        if !crate::persist::settings::snapshot(cx).explorer_scroll_marks {
            return Vec::new();
        }
        #[allow(clippy::cast_precision_loss, reason = "a position on a scrollbar")]
        let at = |i: usize| i as f32 / self.rows.len().max(1) as f32;
        let mut marks = Vec::new();
        for (i, row) in self.rows.iter().enumerate() {
            let (changed, problem) = match row {
                Row::Asset { id, .. } => (doc.store.record(*id).has_session_edits(), doc.problems.contains(id)),
                Row::Group { open: false, members, .. } => {
                    let (c, p) = group_counts(doc, members);
                    (c > 0, p > 0)
                }
                _ => continue,
            };
            if changed {
                marks.push(titanium::list::ScrollMark { at: at(i), intent: Intent::Caution });
            }
            if problem {
                marks.push(titanium::list::ScrollMark { at: at(i), intent: Intent::Danger });
            }
        }
        marks
    }

    fn context_menu(&self, index: usize, cx: &App) -> Vec<MenuEntry> {
        match self.rows.get(index) {
            Some(Row::Stock { hit, .. }) => self.stock_menu(hit, cx),
            Some(Row::Asset { id, .. }) => self.asset_menu(*id, cx),
            Some(Row::Group { .. }) => self.group_menu(index, cx),
            Some(Row::Heading(_)) | None => Vec::new(),
        }
    }
}
