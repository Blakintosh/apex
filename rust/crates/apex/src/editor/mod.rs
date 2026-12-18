//! The asset editor (AP-EDT, AP-PROP, AP-UNDO): one `AssetEditor` per open tab. It reads the asset from the
//! `Document`, lays out its form with the deffile's run for the asset (`form`), draws a `PropertyRow` per property with
//! the editor its kind takes (`widgets`), and sends every edit through the store, so undo, change counts and the
//! problem index stay one truth.
//!
//! Splits: `form` (pure: sections, states, views, lines), `deck` (pure: the lines as the control deck draws them:
//! flags, LOD cards, the falloff curve), `number` and `values` (pure: number stepping, colours, file
//! paths), `widgets` (the value editors and their events), `render` (header, view tabs, rail, form) and `links`.

mod bounds;
mod buttons;
mod deck;
mod enablers;
#[allow(
    dead_code,
    reason = "the deck draws the form now: form's own current_section and walk_target stay with their tests"
)]
pub(crate) mod form;
mod goto;
mod links;
mod keys;
pub(crate) mod number;
mod picker;
mod parts;
mod records;
mod extensions;
pub(crate) mod slots;
mod render;
mod surface;
mod transient;
pub(crate) mod values;
pub(crate) mod widgets;
mod views;
// ── The xanim editor: the notetracks dock and the properties panel (children of the editor, kept in their own folders) ──
#[path = "../anim_panel/mod.rs"]
mod anim_panel;
#[path = "../notetracks/mod.rs"]
mod notetracks;

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::sync::atomic::AtomicU64;

use ap_gdf::runtime::SchemaOverlay;
use ap_gdf::{AssetSchema, CiMap};
use ap_gdt::edits::fold_key;
use ap_model::placement::Stepped;
use ap_model::record::{KeyChange, RecordId};
use ap_model::store::EditOutcome;
use ap_model::validate;
use titanium::prelude::*;

use crate::clock;
use crate::guard::GuardedSpawn as _;
use ap_files::field_files as files;
use crate::commands::Command;
use crate::document::Document;
use form::{Counts, Filter, Form, Line, PropState, StateInputs, View};
use widgets::Widget;

pub use goto::PropertyChoice;

/// What an editor tells the workbench.
#[derive(Clone, Debug)]
pub enum EditorEvent {
    /// The asset was edited (the tab pins; every view refreshes).
    Edited,
    /// A line for the status bar.
    Status(SharedString),
    /// Open another asset as the preview tab (a reference followed, the parent, a row of Uses, Used by or Family).
    Open(RecordId),
    /// Run a command from the catalogue (the ⋯ menu, Compare).
    Run(Command),
    /// An undo or redo put assets back or took them away (a copy, a move, a delete): tabs and the Explorer follow.
    Restructured,
    // ── Stock (stock/): a Uses row of a stock asset was picked ──
    OpenStock(crate::stock::panel::UseTarget),
}

impl EventEmitter<EditorEvent> for AssetEditor {}

/// Where the asset sits and what it's based on, for the header.
struct Header {
    name: SharedString,
    kind: SharedString,
    gdt: SharedString,
    parent: Option<SharedString>,
    parent_missing: bool,
}

/// What narrows the form besides the view and the query, and how the keyboard gets back to the query.
#[derive(Clone, Copy, Debug, Default)]
struct Narrow {
    /// The Surface filter (surface.rs): off by default, offered for a material; narrows the view to its surface rows.
    surface: bool,
    /// The keyboard left the filter for the rows (↓, Search all properties): Esc in a row with nothing to put back
    /// returns it to the filter, the query kept.
    back_to_filter: bool,
}

pub struct AssetEditor {
    pub id: RecordId,
    document: Entity<Document>,
    header: Header,
    /// The header's asset name and breadcrumb as read-only inputs, so they can be selected and copied (AP-EDT-08).
    name_input: Entity<TextInput>,
    crumb_input: Entity<TextInput>,
    schema: Option<Arc<AssetSchema>>,
    overlay: Option<Arc<SchemaOverlay>>,
    form: Form,
    states: Vec<PropState>,
    /// Each property's own value (the asset holds the key), for the Set view and the filter.
    own: Vec<Option<String>>,
    counts: Counts,
    /// The form's lines (the xanim panel's cards read them) and the deck drawn from them, one list row per deck line.
    /// Only `set_lines` writes either, so the two never part.
    lines: Vec<Line>,
    deck: Vec<deck::DeckLine>,
    list: FlowListState,
    view: View,
    filter: Entity<TextInput>,
    /// The filter as applied (lower case, trimmed); typing applies 150 ms after it stops.
    query: String,
    filter_task: Option<Task<()>>,
    /// The Surface filter, and where Esc in a row goes back to.
    narrow: Narrow,
    /// Rows brought into the Set view by hand (Add property, an edit made there).
    revealed: HashSet<usize>,
    /// Rows edited since the view or filter last changed: they stay where they are (AP-EDT-21).
    sticky: HashSet<usize>,
    /// Sections with a grid shown as a list (AP-MTX-04).
    as_list: HashSet<usize>,
    selected: Option<usize>,
    /// Each matrix section's selected square.
    matrix_at: HashMap<usize, (usize, usize)>,
    label_column: Option<LabelColumn>,
    /// How many rows showed when the label column was fitted: the deffile's rules showing or hiding rows fit it again.
    label_fit_for: usize,
    /// Sections folded to their heading: by hand from the heading, or an extension's while it holds nothing (AP-EDT-23);
    /// and what each folding-while-empty section held when last counted.
    folded: HashSet<usize>,
    set_counts: HashMap<usize, usize>,
    /// The row whose editor held the keyboard when last drawn: a Tab into another row selects it (AP-EDT-24).
    last_focus: Option<usize>,
    widgets: HashMap<usize, Widget>,
    recent_colors: RecentColors,
    /// An xanim's properties panel is on (Ctrl+Shift+B).
    panel: bool,
    /// A shipped asset's tab: read-only, with the stock header, banner and Uses list (stock/panel.rs).
    pub(crate) stock: Option<crate::stock::panel::StockPanel>,
    focus: titanium::actions::FocusHandle,
    /// The store revision the states were computed at.
    synced: u64,
    /// A file picker in flight (a newer pick replaces it).
    browse: Option<Task<()>>,
    /// The header and toolbar, the form, and an xanim's panel, as views of their own (views.rs).
    header_view: Entity<views::PieceView>,
    form_view: Entity<views::PieceView>,
    panel_view: Entity<views::PieceView>,
    // ── Extensions (extensions.rs, records.rs): the type's extension schemas and each record table's view state ──
    ext_schemas: Arc<Vec<ap_ext::ExtensionSchema>>,
    /// The off lines, notices and exports of the asset's extensions, worked out with its states.
    ext_decor: extensions::Decor,
    records: HashMap<usize, records::Records>,
    /// Each field made of parts: its parts' editors (parts.rs).
    parts: HashMap<usize, parts::PartsRow>,
    /// Where the user came from when this tab was opened by following a reference (the header says so).
    opened_from: Option<SharedString>,
    // ── Buttons (buttons.rs): the deffile's button groups for the asset, and the click running now ──
    groups: Vec<buttons::GroupRow>,
    button_running: Option<String>,
    /// The toolbar row's width and the tabs' (the filter folds when the tabs need the room, AP-EDT-20), and whether
    /// the folded filter is open across the row.
    row_w: std::rc::Rc<std::cell::Cell<f32>>,
    tabs_w: std::rc::Rc<std::cell::Cell<f32>>,
    filter_open: bool,
    /// What each suggest field's list was last made from (a bone field's model), to reload it when that moves.
    suggest_for: HashMap<usize, String>,
    /// The surfaces of each skinOverride row's model, once read (slots.rs).
    surfaces: HashMap<usize, Vec<String>>,
    surfaces_for: HashMap<usize, Vec<String>>,
    /// The colour-map swatches of material slots by lower-case material name, with the source file each was made
    /// from, and the loads in flight (slots.rs).
    thumbs: HashMap<String, (String, Option<Arc<titanium::preview_parts::RenderImage>>)>,
    thumbs_loading: HashSet<(String, String)>,
    // ── Enablers (enablers.rs): what enables each disabled row, once asked ──
    enablers: HashMap<usize, String>,
    enabling: HashSet<usize>,
    /// Bumped whenever the values move, so a search in flight for older values stops and its answer is dropped.
    epoch: Arc<AtomicU64>,
    /// The xanim editor's dock and panel (anim_panel/), made on its first draw.
    anim: Option<anim_panel::AnimUi>,
    // ── Transient marks (transient.rs): the row the last jump landed on with its flash's pulse, and the header's copy
    // confirmation with when it went up and the timer that clears it ──
    arrival: Option<(usize, u64)>,
    confirmed: Option<(&'static str, ap_model::record::Timestamp)>,
    confirm_clear: Option<Task<()>>,
    _subscriptions: Vec<Subscription>,
}

impl AssetEditor {
    #[allow(clippy::too_many_lines, reason = "constructor wires the editor's initial state and subscriptions")]
    pub fn new(
        document: Entity<Document>,
        id: RecordId,
        panel: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let opened = clock::now();
        let filter = cx.new(|cx| text_input("Filter properties", window, cx));
        let mut registry = document.read(cx).extensions.clone();
        let subscriptions = vec![
            cx.subscribe_in(&filter, window, |this: &mut Self, _, event: &TextInputEvent, window, cx| {
                match event {
                    TextInputEvent::Change => this.filter_typed(window, cx),
                    // A folded filter closes once it is empty and loses the keyboard.
                    TextInputEvent::Blur if this.filter_open && this.filter.read(cx).value().is_empty() => {
                        this.filter_open = false;
                        cx.notify();
                    }
                    _ => {}
                }
            }),
            cx.observe_in(&document, window, move |this: &mut Self, document, window, cx| {
                let doc = document.read(cx);
                if !Arc::ptr_eq(&registry, &doc.extensions) && doc.store.record(this.id).is_live() {
                    registry = doc.extensions.clone();
                    this.rebuild(cx);
                    cx.emit(EditorEvent::Restructured);
                    return;
                }
                if doc.store.revision() != this.synced {
                    if !document.read(cx).store.record(this.id).is_live() {
                        // The asset was deleted under the tab: the workbench closes it (AP-EDT-36).
                        this.synced = document.read(cx).store.revision();
                        cx.emit(EditorEvent::Restructured);
                        return;
                    }
                    this.refresh(window, cx);
                }
            }),
        ];
        let header = Self::header_of(&document.read(cx).store, id);
        let stock = document.read(cx).store.is_stock(id).then(crate::stock::panel::StockPanel::default);
        let me = cx.entity();
        let header_view = cx.new(|cx| views::PieceView::new(&me, views::Piece::Header, false, cx));
        let form_view = cx.new(|cx| views::PieceView::new(&me, views::Piece::Form, true, cx));
        let panel_view = cx.new(|cx| views::PieceView::new(&me, views::Piece::Panel, true, cx));
        let name_input = cx.new(|cx| text_input("", window, cx));
        let crumb_input = cx.new(|cx| text_input("", window, cx));
        let mut editor = AssetEditor {
            id,
            document,
            header,
            name_input,
            crumb_input,
            schema: None,
            overlay: None,
            form: Form::default(),
            states: Vec::new(),
            own: Vec::new(),
            counts: Counts::default(),
            lines: Vec::new(),
            deck: Vec::new(),
            list: FlowListState::new(0),
            view: View::All,
            filter,
            query: String::new(),
            filter_task: None,
            narrow: Narrow::default(),
            revealed: HashSet::new(),
            sticky: HashSet::new(),
            as_list: HashSet::new(),
            selected: None,
            matrix_at: HashMap::new(),
            label_column: None,
            label_fit_for: 0,
            folded: HashSet::new(),
            set_counts: HashMap::new(),
            last_focus: None,
            widgets: HashMap::new(),
            recent_colors: RecentColors::new(),
            panel,
            stock,
            focus: cx.focus_handle(),
            synced: u64::MAX,
            browse: None,
            ext_schemas: Arc::default(),
            ext_decor: Default::default(),
            records: HashMap::new(),
            parts: HashMap::new(),
            header_view,
            form_view,
            panel_view,
            opened_from: None,
            groups: Vec::new(),
            button_running: None,
            row_w: Default::default(),
            tabs_w: Default::default(),
            filter_open: false,
            suggest_for: HashMap::new(),
            surfaces: HashMap::new(),
            surfaces_for: HashMap::new(),
            thumbs: HashMap::new(),
            thumbs_loading: HashSet::new(),
            enablers: HashMap::new(),
            enabling: HashSet::new(),
            epoch: Arc::new(AtomicU64::new(0)),
            anim: None,
            arrival: None,
            confirmed: None,
            confirm_clear: None,
            _subscriptions: subscriptions,
        };
        editor.build(cx);
        editor.list.reset(editor.deck.len());
        editor.report_open_time(opened, window, cx);
        editor
    }

    /// In probe builds, the status line says how long the open took to its first frame (what perf checks read).
    #[cfg(feature = "chase")]
    fn report_open_time(&self, opened: ap_model::record::Timestamp, window: &mut Window, cx: &mut Context<Self>) {
        cx.on_next_frame(window, move |this, _, cx| {
            let ms = clock::now().since(opened);
            let text = format!("Opened {} ({} properties) in {ms} ms", this.header.name, this.form.props.len());
            cx.emit(EditorEvent::Status(text.into()));
        });
    }

    #[cfg(not(feature = "chase"))]
    fn report_open_time(&self, _: ap_model::record::Timestamp, _: &mut Window, _: &mut Context<Self>) {}

    fn header_of(store: &ap_model::store::AssetStore, id: RecordId) -> Header {
        let rec = store.record(id);
        let gdt = store.gdt(rec.gdt()).file_name().to_owned();
        let parent = rec.parent().map(|p| SharedString::from(p.to_owned()));
        let parent_missing = rec.parent().is_some_and(|p| store.find_typed(rec.type_name(), p).is_none());
        Header {
            name: rec.name().to_owned().into(),
            kind: rec.type_name().to_owned().into(),
            gdt: gdt.into(),
            parent,
            parent_missing,
        }
    }

    /// What a stock tab shows besides its fields has changed (the header words, the banner, the Uses list).
    pub fn set_stock(&mut self, panel: crate::stock::panel::StockPanel, cx: &mut Context<Self>) {
        if self.stock.as_ref() != Some(&panel) {
            self.stock = Some(panel);
            cx.notify();
        }
    }

    /// The record's fields and type changed under the tab (a stock asset was read): lays the form out again.
    pub fn rebuild(&mut self, cx: &mut Context<Self>) {
        self.widgets.clear();
        self.revealed.clear();
        self.sticky.clear();
        self.selected = None;
        self.label_column = None;
        self.folded.clear();
        self.set_counts.clear();
        self.build(cx);
        self.list.reset(self.deck.len());
        cx.notify();
    }

    /// What a disabled row's tooltip says: the stock reason for a shipped asset, else the deffile's.
    pub(crate) fn disabled_text(&self) -> &'static str {
        if self.stock.is_some() { crate::stock::panel::READ_ONLY_REASON } else { widgets::DISABLED }
    }

    /// The tab was opened by following a reference from `name` (AP-EDT-35).
    pub fn set_opened_from(&mut self, name: Option<SharedString>, cx: &mut Context<Self>) {
        if self.opened_from != name {
            self.opened_from = name;
            cx.notify();
        }
    }

    /// The asset's name, for the tab that opened another from it.
    pub fn asset_name(&self) -> SharedString {
        self.header.name.clone()
    }

    /// Shows or hides an xanim's properties panel.
    pub fn set_panel(&mut self, shown: bool, cx: &mut Context<Self>) {
        self.panel = shown;
        cx.notify();
    }

    /// Lays the form out from the asset's schema arranged by the deffile's run for it (AP-EDT-10), then its states.
    fn build(&mut self, cx: &mut Context<Self>) {
        let doc = self.document.read(cx);
        let store = &doc.store;
        let rec = store.record(self.id);
        self.schema = store.schema(rec.type_name()).cloned();
        self.overlay = self.schema.as_ref().and_then(|s| evaluate(doc, self.id, s));
        let arranged = self.schema.as_ref().map(|s| doc.runtime.arrange(s, self.overlay.as_deref()));
        self.ext_schemas = doc.extension_schemas_of(self.id);
        self.form = Form::build_with(arranged.as_deref(), store.values(self.id), &self.ext_schemas);
        self.compute(cx);
    }

    /// Every property's state from the store now, then the counts and lines.
    fn compute(&mut self, cx: &mut Context<Self>) {
        let doc = self.document.read(cx);
        let store = &doc.store;
        let id = self.id;
        let own_values = store.values(id);
        let parent = store.parent_chain_values(id);
        let changes: HashMap<String, KeyChange> =
            store.changes(id).into_iter().map(|c| (fold_key(&c.key).into_owned(), c)).collect();
        let lookup = RefLookup { store, shipped: &doc.shipped };
        let read_only = self.stock.is_some();
        // A file that isn't on disk is a problem too, from the last background check (files.rs).
        let install = doc.root.clone();
        let probes = std::cell::RefCell::new(Vec::new());
        let check = |def: &ap_gdf::PropertyDef, value: &str, options: Option<&[String]>| {
            // A shipped asset is shown whole and nothing about it is checked (AP-LIB-08).
            if read_only {
                return None;
            }
            validate::check(def, value, &lookup, false, options)
                .or_else(|| files::missing_problem(def, value, install.as_deref(), &mut probes.borrow_mut()))
        };
        let overlay = self.overlay.clone();
        let mut states = Vec::with_capacity(self.form.props.len());
        let mut own = Vec::with_capacity(self.form.props.len());
        // ── Extensions: their rows read the asset's .gdtx block (extensions.rs) ──
        let ext = (!self.ext_schemas.is_empty())
            .then(|| extensions::Read::new(store, id, self.ext_schemas.clone()));
        for prop in &self.form.props {
            if let (Some(slot), Some(ext)) = (prop.ext, ext.as_ref()) {
                let (state, own_value) = ext.state(prop, slot, &lookup);
                states.push(state);
                own.push(own_value);
                continue;
            }
            let key = &prop.def.key;
            let own_value = own_values.get(key).map(String::as_str);
            let change = changes.get(fold_key(key).as_ref());
            let unowned = change.map(|_| store.unowned_value(id, key).to_owned()).unwrap_or_default();
            let inputs = StateInputs {
                own: own_value,
                parent: parent.as_ref().and_then(|p| p.get(key)).map(String::as_str),
                change,
                unowned: &unowned,
                rule: overlay.as_ref().and_then(|o| o.rules.get(key)),
            };
            let mut state = form::state_of(prop, &inputs, &check);
            if read_only {
                state.disabled = true;
            }
            states.push(state);
            own.push(own_value.map(str::to_owned));
        }
        self.synced = store.revision();
        self.groups = match (&self.overlay, read_only) {
            (Some(overlay), false) => buttons::place(&self.form, &overlay.buttons, self.header.kind.eq_ignore_ascii_case("xanim")),
            _ => Vec::new(),
        };
        self.states = states;
        self.own = own;
        self.mark_inverted_ranges();
        self.ext_decor = ext.as_ref().map(|e| e.decor(&self.form, install.as_deref())).unwrap_or_default();
        let own_of = |i: usize| self.own[i].clone();
        // The deffile's rules showed or hid rows: the label column fits the labels shown now (AP-EDT-42).
        let shown = self.states.iter().filter(|s| !s.hidden).count();
        if shown != self.label_fit_for {
            self.label_fit_for = shown;
            self.label_column = None;
        }
        // A section that folds while it holds nothing starts folded; one that had nothing and now has something opens
        // by itself (AP-EDT-23).
        for s in 0..self.form.sections.len() {
            if !self.form.sections[s].collapsible {
                continue;
            }
            let now = form::set_count(&self.form, &self.states, &own_of, s);
            match self.set_counts.insert(s, now) {
                None if now == 0 => {
                    self.folded.insert(s);
                }
                Some(0) if now > 0 => {
                    self.folded.remove(&s);
                }
                _ => {}
            }
        }
        self.counts = form::counts(&self.states, &own_of);
        let problems = self.counts.problems;
        let id = self.id;
        self.document.update(cx, |d, cx| {
            // The Explorer's ⚠ marks and the status bar's count follow.
            if d.set_problem_count(id, problems) {
                cx.notify();
            }
        });
        let lines = self.compute_lines();
        self.set_lines(lines);
        let requests = probes.into_inner();
        if !requests.is_empty() {
            self.probe_files(requests, cx);
        }
    }

    /// A stored range whose minimum is above its maximum (bounds.rs) is a problem of its minimum, unless it has one
    /// already: it counts, the Problems view lists it, and the rail marks its section.
    fn mark_inverted_ranges(&mut self) {
        for i in 0..self.form.props.len() {
            let Some((bounds::Bound::Min, max)) = bounds::pair_of(&self.form, i) else { continue };
            let (min_st, max_st) = (&self.states[i], &self.states[max]);
            if min_st.problem.is_some() || min_st.hidden || max_st.hidden {
                continue;
            }
            if let Some(problem) = bounds::problem(&min_st.value, &max_st.value) {
                self.states[i].problem = Some(problem);
            }
        }
    }

    /// Looks for the files the form names that aren't known to exist, off the UI thread; the ⚠s follow the answers.
    fn probe_files(&mut self, requests: Vec<files::Request>, cx: &mut Context<Self>) {
        let probe = cx.guarded_spawn(move || files::run(requests));
        cx.spawn(async move |this, cx| {
            if probe.await == Some(true) {
                this.update(cx, |e, cx| e.problems_moved(cx)).ok();
            }
        })
        .detach();
    }

    /// A background check found a file present or missing: the problems are worked out again.
    fn problems_moved(&mut self, cx: &mut Context<Self>) {
        if !self.document.read(cx).store.record(self.id).is_live() {
            return;
        }
        let before = std::mem::take(&mut self.deck);
        self.compute(cx);
        self.splice_lines(&before);
        cx.notify();
    }

    fn compute_lines(&self) -> Vec<Line> {
        let own_of = |i: usize| self.own[i].clone();
        let places: Vec<(usize, Option<usize>)> = self.groups.iter().map(|g| (g.section, g.anchor)).collect();
        let filter = Filter {
            view: self.view,
            query: &self.query,
            revealed: &self.revealed,
            sticky: &self.sticky,
            as_list: &self.as_list,
            buttons: &places,
            folded: &self.folded,
            surface: self.surface_on(),
        };
        let lines = form::lines(&self.form, &self.states, &own_of, &filter);
        extensions::decorate(lines, &self.ext_decor, self.view)
    }

    /// The store changed under this asset from outside the editor (the Explorer's Revert to saved, Remove all
    /// overrides, Reset to defaults): the form follows.
    pub(crate) fn store_changed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.refresh(window, cx);
        cx.emit(EditorEvent::Edited);
    }

    /// The store changed (an edit here or elsewhere, undo): re-run the deffile if the asset's values moved what it
    /// reads, recompute states, splice the lines that changed and bring the editors up to date.
    fn refresh(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.document.read(cx).store.record(self.id).is_live() {
            return;
        }
        let overlay = {
            let doc = self.document.read(cx);
            self.schema.as_ref().and_then(|s| evaluate(doc, self.id, s))
        };
        let moved = match (&overlay, &self.overlay) {
            (Some(a), Some(b)) => !Arc::ptr_eq(a, b),
            (None, None) => false,
            _ => true,
        };
        self.overlay = overlay;
        if moved {
            // The deffile laid the form out differently for the new values: start over (keeping the view).
            let doc = self.document.read(cx);
            let arranged = self.schema.as_ref().map(|s| doc.runtime.arrange(s, self.overlay.as_deref()));
            let form = Form::build_with(arranged.as_deref(), doc.store.values(self.id), &self.ext_schemas);
            if form.props.iter().map(|p| &p.def.key).ne(self.form.props.iter().map(|p| &p.def.key)) {
                self.widgets.clear();
                self.revealed.clear();
                self.sticky.clear();
                self.selected = None;
                self.label_column = None;
                // Sections folded by hand stay folded when the deffile lays the form out again (found by name).
                let folded: HashSet<String> = self.folded.iter().filter_map(|&s| self.form.sections.get(s)).map(|x| x.name.clone()).collect();
                self.folded = form.sections.iter().enumerate().filter(|(_, x)| folded.contains(&x.name)).map(|(s, _)| s).collect();
                self.set_counts.clear();
            }
            self.form = form;
        }
        self.header = Self::header_of(&self.document.read(cx).store, self.id);
        self.forget_enablers();
        let before = std::mem::take(&mut self.deck);
        self.compute(cx);
        self.splice_lines(&before);
        self.sync_widgets(window, cx);
        self.anim_refreshed(window, cx);
        cx.notify();
    }

    /// Tells the list which lines changed, so the rest keep their realized rows and the scroll position holds: only
    /// the runs that differ are spliced, or the list starts over when there are more than 24 (AP-EDT-32).
    fn splice_lines(&self, before: &[deck::DeckLine]) {
        match deck::splice_plan(before, &self.deck) {
            form::Splice::Same => {}
            form::Splice::Reset => self.list.reset(self.deck.len()),
            form::Splice::Runs(runs) => {
                for (start, end, count) in runs {
                    self.list.splice(start, end, count);
                }
            }
        }
    }

    /// The view or filter changed: the lines that differ are spliced.
    fn relist(&mut self, cx: &mut Context<Self>) {
        self.sticky.clear();
        self.resplice();
        cx.notify();
    }

    /// Works the lines out again and splices what differs.
    pub(super) fn resplice(&mut self) {
        let before = std::mem::take(&mut self.deck);
        let lines = self.compute_lines();
        self.set_lines(lines);
        self.splice_lines(&before);
    }

    /// The form's lines are now `lines`, and the deck is drawn from them again. The list is told right after, by
    /// `splice_lines` or a reset.
    fn set_lines(&mut self, lines: Vec<Line>) {
        self.lines = lines;
        self.deck = deck::build(&self.form, &self.states, &self.lines);
    }

    /// A section heading's fold toggle: opens or folds it.
    pub(super) fn toggle_section(&mut self, s: usize, cx: &mut Context<Self>) {
        if !self.folded.remove(&s) && s < self.form.sections.len() {
            self.folded.insert(s);
        }
        self.resplice();
        cx.notify();
    }

    /// Opens the folded section holding property `i`, if it is folded (picking it in the rail, going to it). True when
    /// it opened.
    pub(super) fn open_fold_of(&mut self, i: usize) -> bool {
        let opened = self.form.props.get(i).is_some_and(|p| self.folded.remove(&p.section));
        if opened {
            self.resplice();
        }
        opened
    }

    /// The view the form shows now (the View menu's check).
    pub fn view(&self) -> View {
        self.view
    }

    /// How many problems this asset has now (the status bar's amber count).
    pub(crate) fn problem_count(&self) -> usize {
        self.counts.problems
    }

    /// The status bar's problems count was clicked: the editor lists only the properties with problems.
    pub(crate) fn show_problems(&mut self, cx: &mut Context<Self>) {
        self.set_view(View::Problems, cx);
    }

    pub fn set_view(&mut self, view: View, cx: &mut Context<Self>) {
        if self.view != view {
            self.view = view;
            self.relist(cx);
        }
    }

    fn filter_typed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let text = self.filter.read(cx).value().trim().to_lowercase();
        if text.is_empty() {
            // Clearing applies at once; typing waits for a pause (AP-EDT-20).
            self.filter_task = None;
            self.apply_filter(text, cx);
            return;
        }
        let _ = window;
        self.filter_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(std::time::Duration::from_millis(150)).await;
            this.update(cx, |this, cx| this.apply_filter(text, cx)).ok();
        }));
    }

    fn apply_filter(&mut self, query: String, cx: &mut Context<Self>) {
        if self.query != query {
            if query.is_empty() {
                self.narrow.back_to_filter = false;
            }
            self.query = query;
            self.relist(cx);
        }
    }

    // ── The Surface filter (surface.rs) ──

    /// How many surface rows the Surface chip offers: 0 when it isn't offered (not a material, or none shown).
    pub(super) fn surface_count(&self) -> usize {
        if !surface::offered_for(&self.header.kind) {
            return 0;
        }
        surface::count(&self.form, &|i| self.states.get(i).is_none_or(|s| s.hidden))
    }

    /// The Surface filter applies now: switched on, and offered for this asset.
    fn surface_on(&self) -> bool {
        self.narrow.surface && surface::offered_for(&self.header.kind)
    }

    /// The Surface chip: narrows the view to the material's surface rows, or shows them all again.
    pub(super) fn set_surface(&mut self, on: bool, cx: &mut Context<Self>) {
        if self.narrow.surface != on {
            self.narrow.surface = on;
            self.relist(cx);
        }
    }

    /// Search all properties, from a filtered view that found nothing: the view widens to All and the Surface filter
    /// goes off, the query stays, and the keyboard goes to the first row found; Esc from there returns to the filter.
    pub(super) fn search_all(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.view = View::All;
        self.narrow.surface = false;
        self.relist(cx);
        if deck::first_field(&self.deck).is_some() {
            self.narrow.back_to_filter = true;
            // The empty state still owns the focus until the virtual list replaces it.
            self.focus_form(window, cx);
            cx.on_next_frame(window, |e, window, cx| {
                if e.narrow.back_to_filter && e.focus.is_focused(window) {
                    e.focus_first_row(window, cx);
                }
            });
        } else {
            self.focus_filter(window, cx);
        }
    }

    /// Esc in a row with nothing typed to put back, after the keyboard came from the filter: back to the filter with
    /// the query as it was. False when it didn't come from there.
    fn escape_to_filter(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if !self.narrow.back_to_filter || self.query.is_empty() {
            return false;
        }
        self.narrow.back_to_filter = false;
        self.filter_open = true;
        cx.notify();
        self.filter.update(cx, |input, cx| input.focus(window, cx));
        true
    }

    /// F6: the keyboard goes to the form (chrome/).
    pub fn focus_form(&self, window: &mut Window, cx: &mut Context<Self>) {
        self.focus.focus(window, cx);
    }

    /// What the card holds on this editor's right now (AP-SHELL-26) in a window `window` wide: an xanim's properties
    /// panel, while it is on and fits beside the notetracks (else the editor switches between the two).
    pub(crate) fn right_contents(&self, window: f32, cx: &App) -> crate::chrome::layout::Right {
        let alongside = self.is_anim_tab() && crate::chrome::anim_alongside(window, cx);
        crate::chrome::layout::right_contents(true, self.is_anim_tab(), self.anim_panel_on(cx), alongside)
    }

    /// An xanim's properties are on (Ctrl+Shift+B), and not tucked away by the Preview layout.
    pub(crate) fn anim_panel_on(&self, cx: &App) -> bool {
        self.panel && !crate::preview::maximized(cx)
    }

    /// The pane of this editor the keyboard is in, for F6: an xanim's properties, else the editor.
    pub(crate) fn focused_pane(&self, window: &Window, cx: &App) -> Option<crate::chrome::panes::Pane> {
        use crate::chrome::panes::Pane;
        // Beside the notetracks the properties are a pane of their own; behind the switch they are the editor's.
        let beside = self.right_contents(f32::from(window.bounds().size.width), cx) == crate::chrome::layout::Right::Properties;
        if beside && self.anim_panel_focus().is_some_and(|f| f.contains_focused(window, cx)) {
            Some(Pane::Properties)
        } else if self.focus.contains_focused(window, cx) {
            Some(Pane::Editor)
        } else {
            None
        }
    }

    /// F6 into a pane of this editor.
    pub(crate) fn focus_pane(&self, pane: crate::chrome::panes::Pane, window: &mut Window, cx: &mut Context<Self>) {
        use crate::chrome::panes::Pane;
        match pane {
            Pane::Properties => {
                if let Some(f) = self.anim_panel_focus() {
                    f.focus(window, cx);
                }
            }
            _ => self.focus_form(window, cx),
        }
    }

    /// ⌕ (the filter folded): opens the box across the row with the keyboard in it.
    pub(super) fn open_filter(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.focus_filter(window, cx);
    }

    /// Ctrl+F: the filter takes the keyboard with its text selected (opening it first when it is folded).
    pub fn focus_filter(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.filter_open = true;
        self.anim_open_filter(cx);
        cx.notify();
        self.filter.update(cx, |input, cx| {
            input.focus(window, cx);
            input.select_all(window, cx);
        });
    }

    /// Esc in the filter: clears it, then (when already empty) gives the keyboard back to the form.
    fn filter_escape(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.filter.read(cx).value().is_empty() {
            self.filter_open = false;
            self.focus.focus(window, cx);
            cx.notify();
        } else {
            self.filter.update(cx, |input, cx| input.set_value("", window, cx));
            self.filter_task = None;
            self.apply_filter(String::new(), cx);
        }
    }

    // ── Edits ───────────────────────────────────────────────────────────────

    /// Writes property `i` (`None` removes the key: "Use the parent's value") through the store. `continuous` joins a
    /// scrub or arrow-step run into one undo step (AP-UNDO-02).
    fn write(
        &mut self,
        i: usize,
        value: Option<String>,
        continuous: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.stock.is_some() {
            return;
        }
        let Some(prop) = self.form.props.get(i) else { return };
        if prop.ext.is_some() {
            self.write_extension(i, value, continuous, window, cx);
            return;
        }
        let key = prop.def.key.clone();
        let (id, now) = (self.id, clock::now());
        let outcome = self.document.update(cx, |d, _| d.store.set_value(id, &key, value.as_deref(), continuous, now));
        if outcome == EditOutcome::Unchanged {
            // Nothing moved, but an editor may hold what was typed: show the value again.
            self.sync_widgets(window, cx);
            return;
        }
        self.sticky.insert(i);
        self.refresh(window, cx);
        self.keep_in_set(i);
        self.document.update(cx, |_, cx| cx.notify());
        cx.emit(EditorEvent::Edited);
    }

    /// A value cleared in the Set view stays listed where the user is working; it goes with the next refresh of the view
    /// (AP-EDT-19). An edit that leaves the row holding a value needs no keeping.
    pub(super) fn keep_in_set(&mut self, i: usize) {
        let held = self.states.get(i).is_some_and(|st| st.held(self.own[i].as_deref()));
        if form::keeps_in_set(self.view, held) {
            self.revealed.insert(i);
        }
    }

    /// ↶ on a row: back to what it held when the session began.
    fn undo_row(&mut self, i: usize, window: &mut Window, cx: &mut Context<Self>) {
        let key = self.form.props[i].def.key.clone();
        let was = if self.form.props[i].ext.is_some() {
            self.states[i].was.clone()
        } else {
            self.document.read(cx).store.baseline_value(self.id, &key).map(str::to_owned)
        };
        self.write(i, was, false, window, cx);
    }

    /// ↑ on a row: the parent's value again (the key is removed, so the asset inherits).
    fn use_parent(&mut self, i: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.write(i, None, false, window, cx);
    }

    /// Ctrl+Z / Ctrl+Y (AP-UNDO-05, -13, -14): typing in a field is thrown away first; else the store's routing
    /// (a newer placement step, else this asset's own step). The status says what was undone.
    pub fn history(&mut self, undo: bool, window: &mut Window, cx: &mut Context<Self>) {
        if undo && self.discard_typing(window, cx) {
            return;
        }
        let (id, now) = (self.id, clock::now());
        let stepped = self.document.update(cx, |d, _| {
            let running = d.save_running;
            if undo { d.store.undo(Some(id), running, now) } else { d.store.redo(Some(id), running, now) }
        });
        let text = match &stepped {
            Stepped::Value(u) => {
                let changes: Vec<(String, Option<String>, String)> = u
                    .changes
                    .iter()
                    .map(|c| {
                        let (label, default) = match self.form.find(&c.key) {
                            Some(i) => (parts::part_name(&self.form.props[i].def), self.form.props[i].def.default.clone()),
                            None => (c.key.clone(), String::new()),
                        };
                        (label, if undo { c.before.clone() } else { c.after.clone() }, default)
                    })
                    .collect();
                if let Some(last) = u.changes.last().and_then(|c| self.form.find(&c.key)) {
                    self.reveal(last, window, cx);
                }
                // A record table's step reads by its rows ("Undid Kick patterns row 2", extensions.rs).
                Some(
                    self.table_history_text(undo, &u.changes)
                        .unwrap_or_else(|| form::history_text(undo, &changes, &self.header.name)),
                )
            }
            Stepped::Placement { text, .. } | Stepped::Dropped(text) => Some(text.clone()),
            Stepped::Blocked => Some(ap_model::placement::WAIT_FOR_SAVE.to_owned()),
            Stepped::Nothing => None,
        };
        if !matches!(stepped, Stepped::Nothing) {
            self.refresh(window, cx);
            self.document.update(cx, |_, cx| cx.notify());
            cx.emit(EditorEvent::Edited);
            if matches!(stepped, Stepped::Placement { .. } | Stepped::Dropped(_)) {
                cx.emit(EditorEvent::Restructured);
            }
        }
        if let Some(text) = text {
            cx.emit(EditorEvent::Status(text.into()));
        }
    }

    /// Undo all changes on the asset (AP-UNDO-07).
    pub fn undo_all(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (id, now) = (self.id, clock::now());
        let n = self.document.update(cx, |d, _| d.store.undo_all(id, now));
        if n == 0 {
            return;
        }
        self.refresh(window, cx);
        self.document.update(cx, |_, cx| cx.notify());
        cx.emit(EditorEvent::Edited);
        cx.emit(EditorEvent::Status(form::undo_all_text(n, &self.header.name).into()));
    }

    /// Brings row `i` into view and selects it: a section folded into a matrix shows its square, a view that hides
    /// the row gives way (AP-EDT-25).
    fn reveal(&mut self, i: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.selected = Some(i);
        // A folded section holding the row opens.
        self.open_fold_of(i);
        self.anim_reveal(i, cx);
        let line = self.line_of(i).or_else(|| {
            if self.states.get(i).is_some_and(|s| s.hidden) {
                return None;
            }
            self.sticky.insert(i);
            if self.view == View::Set {
                self.revealed.insert(i);
            }
            self.resplice();
            self.line_of(i)
        });
        if let Some(line) = line {
            self.list.reveal(line);
        }
        let _ = window;
        cx.notify();
    }

    /// The deck line showing property `i` (its own row, its flags', its LOD card's, its vector's, or its section's
    /// matrix).
    fn line_of(&self, i: usize) -> Option<usize> {
        deck::line_of(&self.deck, &self.form, i)
    }

    /// The selected property's key and the value its field shows, when it shows one (Find assets with this value).
    pub fn selected_value(&self) -> Option<(String, String)> {
        let p = self.selected?;
        let (prop, st) = (self.form.props.get(p)?, self.states.get(p)?);
        (!st.hidden && !st.value.trim().is_empty()).then(|| (prop.def.key.clone(), st.value.clone()))
    }

    /// Why Find assets with this value can't run; `None` when it can.
    pub fn find_by_value_reason(&self) -> Option<&'static str> {
        find_reason(self.selected.is_some(), self.selected_value().is_some())
    }

    fn select(&mut self, i: usize, cx: &mut Context<Self>) {
        if self.selected != Some(i) {
            self.selected = Some(i);
            cx.notify();
        }
    }

    /// Runs an editor command routed from the workbench.
    pub fn run(&mut self, command: Command, window: &mut Window, cx: &mut Context<Self>) {
        // A shipped asset has nothing to undo, add or revert.
        if self.stock.is_some() && matches!(command, Command::Undo | Command::Redo | Command::AddProperty | Command::UndoAllChanges) {
            return;
        }
        match command {
            Command::Undo => self.history(true, window, cx),
            Command::Redo => self.history(false, window, cx),
            Command::FilterProperties => self.focus_filter(window, cx),
            Command::ShowAllProperties => self.set_view(View::All, cx),
            Command::ShowSetProperties => self.set_view(View::Set, cx),
            Command::ShowChangedProperties => self.set_view(View::Changed, cx),
            Command::ShowProblemProperties => self.set_view(View::Problems, cx),
            Command::ShowOverrides if self.header.parent.is_some() => self.set_view(View::Overrides, cx),
            Command::AddProperty => {
                // 0.4.4 switches to the Set view first, then opens the list (AP-CMD-31).
                self.set_view(View::Set, cx);
                picker::open(cx.entity(), window, cx)
            }
            Command::UndoAllChanges => self.undo_all(window, cx),
            Command::GoToParent => self.open_parent(cx),
            Command::GoToReference => self.follow_focused(window, cx),
            Command::CopyName => self.copy_name(cx),
            _ => {}
        }
    }

    fn open_parent(&mut self, cx: &mut Context<Self>) {
        let store = &self.document.read(cx).store;
        let rec = store.record(self.id);
        if let Some(parent) = rec.parent().and_then(|p| store.find_typed(rec.type_name(), p)) {
            cx.emit(EditorEvent::Open(parent));
        }
    }
}

/// Why Find assets with this value can't run: it needs a property picked, and a value in it to look for.
pub(crate) fn find_reason(selected: bool, has_value: bool) -> Option<&'static str> {
    match (selected, has_value) {
        (false, _) => Some("Click a property first"),
        (true, false) => Some("The selected property has no value to look for"),
        (true, true) => None,
    }
}

/// What the menu calls Find assets with this value for a picked property: "Find assets with damage = 30", a long
/// value cut short.
pub(crate) fn find_label(key: &str, value: &str) -> String {
    const ROOM: usize = 32;
    let value = value.trim();
    if value.chars().count() > ROOM {
        format!("Find assets with {key} = {}…", value.chars().take(ROOM).collect::<String>().trim_end())
    } else {
        format!("Find assets with {key} = {value}")
    }
}

/// Re-runs the type's deffile over the asset's effective values (own over its parent chain).
fn evaluate(doc: &Document, id: RecordId, schema: &Arc<AssetSchema>) -> Option<Arc<SchemaOverlay>> {
    let rec = doc.store.record(id);
    if !doc.runtime.has(rec.type_name()) {
        return None;
    }
    let mut seed = CiMap::new();
    for (k, v) in doc.store.effective_values(id).iter() {
        seed.insert(k, v.clone());
    }
    doc.runtime.evaluate_overlay(rec.type_name(), rec.name(), &Arc::new(seed), schema, false)
}

/// What validation asks the install: loaded assets, and the ones the game ships.
pub(crate) struct RefLookup<'a> {
    pub(crate) store: &'a ap_model::store::AssetStore,
    pub(crate) shipped: &'a ap_files::shipped::ShippedAssets,
}

impl validate::Lookup for RefLookup<'_> {
    fn asset_exists(&self, ref_type: &str, name: &str) -> bool {
        ref_exists(self.store, ref_type, name)
    }

    fn shipped(&self, ref_type: &str, name: &str) -> bool {
        self.shipped.contains(ref_type, name)
    }
}

/// An asset of `ref_type` named `name` is loaded (C# `RefExists`): `weapon` takes any weapon type when no type is
/// called that.
pub fn ref_exists(store: &ap_model::store::AssetStore, ref_type: &str, name: &str) -> bool {
    store.find_typed(ref_type, name).is_some_and(|a| {
        let t = store.record(a).type_name();
        ap_gdt::edits::eq_ignore_case(t, ref_type)
            || ref_type.eq_ignore_ascii_case("weapon")
                && store.schema(ref_type).is_none()
                && ap_model::store::is_weapon_type(t)
    })
}

fn grid_holds(grid: &ap_model::key_grid::KeyGrid, key: &str) -> bool {
    (0..grid.rows.len())
        .any(|r| (0..grid.columns.len()).any(|c| grid.key(r, c).is_some_and(|k| ap_gdt::edits::eq_ignore_case(k, key))))
}
