//! The Explorer (AP-BRW): the install's GDTs as a tree (GDT → type → asset, or type → asset; collapsed by default, rows
//! built only for expanded groups), and a search box whose filters become chips. A name word switches to a flat list in
//! search rank with the match highlighted; filters alone keep the tree, narrowed to what matches. Rows select singly
//! or in sets (Ctrl and Shift click), and a right-click opens the row's menu (AP-BRW-33).

use std::collections::HashSet;
use std::ops::Range;

use ap_model::chips::QueryChips;
use ap_model::query::{self, Matcher, QueryToken, TokenKind};
use ap_model::record::{GdtId, RecordId};
use ap_model::store::UNKNOWN_TYPE;
use titanium::prelude::*;

use crate::commands::Command;
use crate::document::Document;

/// Auto-expand filtered groups when the hits are this few or fewer (AP-BRW).
const AUTO_EXPAND: usize = 2000;

/// How the tree is grouped (AP-BRW-09): by GDT file, or by type.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Grouping {
    #[default]
    Gdt,
    Type,
}

#[derive(Clone, Debug)]
enum Row {
    /// A GDT, or a type inside one (`gdt` set, key `t:`), or a type of the by-type tree (`gdt` unset, key `T:`).
    Group {
        key: String,
        label: SharedString,
        depth: u8,
        count: usize,
        gdt: Option<GdtId>,
        tip: Option<SharedString>,
    },
    Asset {
        id: RecordId,
        depth: u8,
        suffix: Option<SharedString>,
        matched: Option<Range<usize>>,
    },
    /// A shipped asset the stock index found (stock/): after the local rows of a name search.
    Stock { hit: ap_stock::StockHit, matched: Option<Range<usize>> },
}

pub struct Explorer {
    document: Option<Entity<Document>>,
    pub input: Entity<TextInput>,
    chips: QueryChips,
    rows: Vec<Row>,
    expanded: HashSet<String>,
    /// Groups expanded because a filter matched few enough; dropped when the filter changes.
    auto: HashSet<String>,
    /// The row the keyboard is on, and the one Paste, Rename and Delete act on.
    pub selected: Option<RecordId>,
    /// Every selected asset (Ctrl+click, Shift+click); headings are never in it (AP-BRW-31).
    selection: Vec<RecordId>,
    /// Where a Shift+click range starts.
    anchor: Option<RecordId>,
    /// A group row picked as the place Paste goes (its key).
    selected_group: Option<String>,
    grouping: Grouping,
    /// "14 of 18,402 assets" while filtering; the cut-off note when the flat list was capped.
    pub count_line: SharedString,
    pub note: SharedString,
    me: WeakEntity<Explorer>,
    /// The stock library's side of the search: the source filter, the cards, the stock rows (stock/explorer.rs).
    pub(crate) stock: crate::stock::explorer::ExplorerStock,
    _input_events: Subscription,
}

impl Explorer {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let input = cx.new(|cx| text_input("Search assets", window, cx));
        let events = cx.subscribe_in(&input, window, |this: &mut Self, _, event: &TextInputEvent, window, cx| {
            match event {
                TextInputEvent::Change => this.on_typed(window, cx),
                // Enter opens the top result as a kept tab (AP-BRW).
                TextInputEvent::PressEnter { .. } => {
                    if let Some(id) = this.first_target(cx) {
                        this.select_only(id, cx);
                        cx.emit(Open { id, preview: false });
                    }
                }
                _ => {}
            }
        });
        Explorer {
            document: None,
            input,
            chips: QueryChips::new(),
            rows: Vec::new(),
            expanded: HashSet::new(),
            auto: HashSet::new(),
            selected: None,
            selection: Vec::new(),
            anchor: None,
            selected_group: None,
            grouping: Grouping::Gdt,
            count_line: SharedString::default(),
            note: SharedString::default(),
            me: cx.weak_entity(),
            stock: Default::default(),
            _input_events: events,
        }
    }

    /// Whether the search has a name word (the stock cards and the source filter show then).
    pub(crate) fn has_name_word(&self) -> bool {
        !query::first_name_word(&self.tokens()).is_empty()
    }

    pub fn set_document(&mut self, document: Entity<Document>, cx: &mut Context<Self>) {
        self.document = Some(document);
        self.rebuild(cx);
    }

    /// The tree follows the document: pins and renames change rows, deletes drop them.
    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        if self.document.is_some() {
            let live = self.selected_assets(cx);
            if live.len() != self.selection.len() {
                self.selection = live;
                if self.selected.is_some_and(|s| !self.selection.contains(&s)) {
                    self.selected = self.selection.last().copied();
                }
            }
            self.rebuild(cx);
        }
    }

    /// The assets the search matches, in the store's order; every asset with no query (table mode's rows, AP-TBL-01).
    pub fn matches(&self, cx: &App) -> Vec<RecordId> {
        let Some(doc) = self.document.as_ref().map(|d| d.read(cx)) else { return Vec::new() };
        let tokens = self.tokens();
        if tokens.is_empty() {
            return doc.store.records().map(|(id, _)| id).collect();
        }
        let mut matcher = Matcher::new(&tokens);
        doc.store.records().map(|(id, _)| id).filter(|&id| matcher.matches(&doc.view(id))).collect()
    }

    pub fn grouping(&self) -> Grouping {
        self.grouping
    }

    /// Group by GDT file (Alt+1) or by type (Alt+2).
    pub fn set_grouping(&mut self, grouping: Grouping, cx: &mut Context<Self>) {
        if self.grouping != grouping {
            self.grouping = grouping;
            self.selected_group = None;
            self.auto.clear();
            self.rebuild(cx);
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
            Grouping::Gdt => format!("g:{}", store.gdt(rec.gdt()).name()),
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
        if at.is_none() && (!self.chips.query().trim().is_empty() || !self.input.read(cx).value().is_empty()) {
            self.chips.clear();
            self.input.update(cx, |input, cx| input.set_value("", window, cx));
            self.chips.set_words("");
            self.auto.clear();
            self.rebuild(cx);
            self.open_groups_of(id, cx);
            cleared = true;
            at = self.row_of(id);
        }
        self.select_only(id, cx);
        (at, cleared)
    }

    fn open_groups_of(&mut self, id: RecordId, cx: &mut Context<Self>) {
        let Some(doc) = self.document.clone() else { return };
        let store = &doc.read(cx).store;
        let rec = store.record(id);
        let gdt_name = store.gdt(rec.gdt()).name().to_owned();
        match self.grouping {
            Grouping::Gdt => {
                self.expanded.insert(format!("g:{gdt_name}"));
                self.expanded.insert(format!("t:{gdt_name}:{}", rec.type_name()));
            }
            Grouping::Type => {
                self.expanded.insert(format!("T:{}", rec.type_name()));
            }
        }
        self.rebuild(cx);
    }

    /// The row showing `id` in the current list.
    pub fn row_of(&self, id: RecordId) -> Option<usize> {
        self.rows.iter().position(|r| matches!(r, Row::Asset { id: i, .. } if *i == id))
    }

    /// The chips for the search box: (label, "Remove {raw}").
    pub fn chips(&self) -> Vec<Chip> {
        self.chips.chips().iter().map(|c| Chip::new(c.label(), c.remove_name())).collect()
    }

    fn on_typed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let text = self.input.read(cx).value().to_string();
        self.chips.set_words(&text);
        if self.chips.strip_finished_filters() {
            // A finished filter became a chip: the box keeps only the words.
            let words = self.chips.words().to_string();
            self.input.update(cx, |input, cx| input.set_value(words, window, cx));
        }
        self.auto.clear();
        crate::stock::explorer::reset_pages(self);
        self.rebuild(cx);
    }

    pub fn chip_event(&mut self, event: ChipEvent, window: &mut Window, cx: &mut Context<Self>) {
        let changed = match event {
            ChipEvent::Remove(i) => self.chips.remove(i),
            ChipEvent::Clear => self.chips.clear(),
            // Down from the search box moves into the results, on the first asset (AP-BRW).
            ChipEvent::FocusOut => {
                focus_tree("explorer", window, cx);
                if let Some(id) = self.first_target(cx) {
                    self.select_only(id, cx);
                    cx.emit(Open { id, preview: true });
                }
                false
            }
        };
        if changed {
            self.auto.clear();
            crate::stock::explorer::reset_pages(self);
            self.rebuild(cx);
        }
    }

    /// What Enter and Down in the search box open: the first asset row, or, when the search found only shipped assets,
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
            Row::Asset { id, .. } => Some(*id),
            Row::Group { .. } | Row::Stock { .. } => None,
        })
    }

    fn tokens(&self) -> Vec<QueryToken> {
        query::parse(&self.chips.query())
    }

    fn rebuild(&mut self, cx: &mut Context<Self>) {
        self.rows.clear();
        self.note = SharedString::default();
        let Some(document) = self.document.clone() else { return };
        let doc = document.read(cx);
        let tokens = self.tokens();
        let total = doc.store.records().count();
        let mut need = None;
        self.stock.flat = false;
        if tokens.is_empty() {
            self.count_line = format!("{} assets", query::group_thousands(total)).into();
            self.build_tree(doc, None);
        } else if !query::first_name_word(&tokens).is_empty() {
            let stock_query = self.stock.query_for(&tokens, cx);
            need = self.build_flat(doc, &tokens, total, stock_query);
        } else {
            let mut matcher = Matcher::new(&tokens);
            let hits: HashSet<RecordId> =
                doc.store.records().map(|(id, _)| id).filter(|&id| matcher.matches(&doc.view(id))).collect();
            self.count_line =
                format!("{} of {} assets", query::group_thousands(hits.len()), query::group_thousands(total)).into();
            self.build_tree(doc, Some(&hits));
        }
        cx.notify();
        if let Some(need) = need {
            crate::stock::explorer::request(self, need, cx);
        }
    }

    fn is_open(&self, key: &str) -> bool {
        self.expanded.contains(key) || self.auto.contains(key)
    }

    fn build_tree(&mut self, doc: &Document, hits: Option<&HashSet<RecordId>>) {
        match self.grouping {
            Grouping::Gdt => self.build_by_gdt(doc, hits),
            Grouping::Type => self.build_by_type(doc, hits),
        }
    }

    /// Type → asset (AP-BRW-11): types in ordinal order, assets by name ignoring case, each with its GDT's short name
    /// as a faint suffix.
    fn build_by_type(&mut self, doc: &Document, hits: Option<&HashSet<RecordId>>) {
        let auto = hits.is_some_and(|h| h.len() <= AUTO_EXPAND);
        let mut by_type: std::collections::BTreeMap<&str, Vec<RecordId>> = std::collections::BTreeMap::new();
        for (id, rec) in doc.store.records() {
            if hits.is_none_or(|h| h.contains(&id)) {
                by_type.entry(rec.type_name()).or_default().push(id);
            }
        }
        let mut rows = Vec::new();
        for (kind, mut ids) in by_type {
            let key = format!("T:{kind}");
            if auto {
                self.auto.insert(key.clone());
            }
            rows.push(Row::Group {
                key: key.clone(),
                label: kind.to_string().into(),
                depth: 0,
                count: ids.len(),
                gdt: None,
                tip: None,
            });
            if !self.is_open(&key) {
                continue;
            }
            ids.sort_by(|a, b| ap_gdf::ci::cmp_ignore_case(doc.store.record(*a).name(), doc.store.record(*b).name()));
            rows.extend(ids.into_iter().map(|id| {
                let gdt = query::short_gdt(doc.store.gdt(doc.store.record(id).gdt()).name()).to_owned();
                Row::Asset { id, depth: 1, suffix: Some(gdt.into()), matched: None }
            }));
        }
        self.rows = rows;
    }

    /// GDT → type → asset. A GDT holding one type lists its assets directly with the type as a faint suffix. Pinned
    /// GDTs lead (AP-BRW-13).
    fn build_by_gdt(&mut self, doc: &Document, hits: Option<&HashSet<RecordId>>) {
        let auto = hits.is_some_and(|h| h.len() <= AUTO_EXPAND);
        let mut rows = Vec::new();
        let mut gdts: Vec<_> = doc.store.gdts().collect();
        gdts.sort_by_key(|(_, g)| !doc.nav.is_gdt_pinned(g.name()));
        for (gid, gdt) in gdts {
            let assets: Vec<RecordId> =
                gdt.assets().iter().copied().filter(|id| hits.is_none_or(|h| h.contains(id))).collect();
            if hits.is_some() && assets.is_empty() {
                continue;
            }
            let key = format!("g:{}", gdt.name());
            if auto {
                self.auto.insert(key.clone());
            }
            let label: SharedString = query::short_gdt(gdt.name()).to_string().into();
            rows.push(Row::Group {
                key: key.clone(),
                label,
                depth: 0,
                count: assets.len(),
                gdt: Some(gid),
                tip: Some(gdt.name().to_string().into()),
            });
            if !self.is_open(&key) {
                continue;
            }
            let mut types: Vec<&str> = assets.iter().map(|&id| doc.store.record(id).type_name()).collect();
            types.sort_unstable();
            types.dedup();
            if types.len() <= 1 {
                rows.extend(assets.iter().map(|&id| Row::Asset {
                    id,
                    depth: 1,
                    suffix: Some(doc.store.record(id).type_name().to_string().into()),
                    matched: None,
                }));
                continue;
            }
            for kind in types {
                let of_kind: Vec<RecordId> =
                    assets.iter().copied().filter(|&id| doc.store.record(id).type_name() == kind).collect();
                let tkey = format!("t:{}:{}", gdt.name(), kind);
                if auto {
                    self.auto.insert(tkey.clone());
                }
                rows.push(Row::Group {
                    key: tkey.clone(),
                    label: kind.to_string().into(),
                    depth: 1,
                    count: of_kind.len(),
                    gdt: Some(gid),
                    tip: None,
                });
                if self.is_open(&tkey) {
                    rows.extend(of_kind.into_iter().map(|id| Row::Asset { id, depth: 2, suffix: None, matched: None }));
                }
            }
        }
        self.rows = rows;
    }

    /// A name search: every hit in search rank, the GDT's short name as a suffix, the first name word highlighted.
    fn build_flat(
        &mut self,
        doc: &Document,
        tokens: &[QueryToken],
        total: usize,
        stock_query: Option<ap_stock::StockQuery>,
    ) -> Option<crate::stock::explorer::StockNeed> {
        use crate::stock::explorer::{StockNeed, locals_of};
        use crate::stock::search;
        let word = query::first_name_word(tokens).to_string();
        let mut matcher = Matcher::new(tokens);
        let views: Vec<_> = doc.store.records().map(|(id, _)| doc.view(id)).filter(|v| matcher.matches(v)).collect();
        let source = self.stock.source;
        let use_local = source.uses_local() || stock_query.is_none();
        let use_stock = stock_query.is_some() && source.uses_stock();
        let local_hits = views.len();
        self.stock.local_hits = local_hits;
        let shown_views: Vec<_> = if use_local { views.iter().collect() } else { Vec::new() };
        let groups = vec![shown_views];
        let ranked = query::rank_results(&groups, None, &word);
        let mut rows: Vec<Row> = ranked
            .rows
            .iter()
            .map(|v| {
                let name = doc.store.record(v.id).name();
                let matched = find_ci(name, &word);
                let gdt = query::short_gdt(doc.store.gdt(doc.store.record(v.id).gdt()).name()).to_string();
                Row::Asset { id: v.id, depth: 0, suffix: Some(gdt.into()), matched }
            })
            .collect();
        let mut note = ranked.note;
        let mut shown = if use_local { local_hits } else { 0 };
        let mut need = None;
        let mut asset_count = None;
        self.stock.more = false;
        if let Some(q) = stock_query {
            let locals = locals_of(
                ranked.rows.iter().map(|v| (doc.store.record(v.id).type_name(), doc.store.record(v.id).name())),
            );
            let type_kinds = search::type_kinds(tokens);
            let answered = self.stock.answer(&q).cloned();
            match answered.as_ref() {
                Some(state) => {
                    asset_count = Some(state.asset_count);
                    if use_stock {
                        shown += state.result.kind_counts.values().sum::<usize>();
                        let has_local = |hit: &ap_stock::StockHit| {
                            let bare = ap_stock::types::bare_name(&hit.engine_type, &hit.name);
                            let kind = hit.kind();
                            doc.store
                                .all_named(bare)
                                .iter()
                                .any(|&id| ap_stock::types::kind_of_apex(doc.store.record(id).type_name()) == kind)
                        };
                        let merged = search::merge(state, has_local);
                        rows.extend(merged.rows.iter().map(|hit| Row::Stock {
                            hit: (*hit).clone(),
                            matched: find_ci(&hit.name, &word),
                        }));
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
        self.count_line = search::count_line(shown, total, asset_count).into();
        self.note = note.into();
        self.rows = rows;
        let _ = TokenKind::Name;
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
                    self.selection = self.rows[lo..=hi]
                        .iter()
                        .filter_map(|r| match r {
                            Row::Asset { id, .. } => Some(*id),
                            Row::Group { .. } | Row::Stock { .. } => None,
                        })
                        .collect();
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
        if ids.len() >= 2 {
            menu.push(MenuEntry::Separator);
            let same_type = ids.iter().all(|&i| store.record(i).type_name().eq_ignore_ascii_case(rec.type_name()));
            if same_type {
                menu.push(self.act_item(format!("Compare {} assets", ids.len()), Command::Compare, &ids, None));
            }
            menu.push(self.act_item(format!("Open {} as table", ids.len()), Command::OpenAsTable, &ids, None));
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

/// The asset kind's colour dot: weapons, surfaces, effects and animation, sound.
pub fn kind_of(type_name: &str) -> Option<Kind> {
    // 0.4.4's TypeStyles families (AP-THEME-03): weapons (D, lime), models (A, sky), surfaces (B, violet), motion
    // (C); any other type has no family.
    match type_name.to_ascii_lowercase().as_str() {
        "weapon" | "bulletweapon" | "projectileweapon" | "grenadeweapon" | "gasweapon" | "riotshieldweapon" | "meleeweapon"
        | "attachment" | "attachmentunique" | "attachment_unique" | "weaponcamo" => Some(Kind::D),
        "xmodel" | "xmodelalias" | "character" | "vehicle" | "zbarrier" => Some(Kind::A),
        "material" | "image" => Some(Kind::B),
        "xanim" | "fx" | "sound" => Some(Kind::C),
        _ => None,
    }
}

/// The asset type's glyph in the palette (C# `TypeStyles.Glyph`, AP-PAL-05); "◈" for a type it doesn't name.
pub fn glyph_of(type_name: &str) -> &'static str {
    match type_name.to_ascii_lowercase().as_str() {
        "weapon" | "bulletweapon" | "projectileweapon" | "grenadeweapon" | "gasweapon" | "riotshieldweapon" | "meleeweapon" => "⌖",
        "attachment" | "attachmentunique" | "attachment_unique" => "⊕",
        "weaponcamo" => "◒",
        "xmodel" | "xmodelalias" => "◇",
        "material" => "▨",
        "image" => "▦",
        "xanim" => "⌁",
        "fx" => "✺",
        "sound" => "◉",
        "character" => "♟",
        "vehicle" => "⬢",
        "zbarrier" => "▤",
        _ => "◈",
    }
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
            Row::Group { key, label, depth, count, tip, .. } => {
                let mut group = TreeGroup::new(label.clone(), !self.is_open(key)).depth(*depth).count(*count);
                if let Some(tip) = tip {
                    group = group.tooltip(tip.clone());
                }
                Some(TreeRow::Group(group))
            }
            Row::Asset { id, depth, suffix, matched } => {
                let doc = self.document.as_ref()?.read(cx);
                let rec = doc.store.record(*id);
                let mut node = TreeNode::new(format!("r{}", id.index()), rec.name().to_string())
                    .depth(*depth)
                    .selected(self.selection.contains(id))
                    .favourite(doc.nav.is_pinned(rec.name()));
                if self.stock.local_overrides_stock(rec.type_name(), rec.name()) {
                    node = node.tag("overrides stock");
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
                if let Some(kind) = kind_of(&ap_stock::types::display_type(&hit.engine_type)) {
                    node = node.kind(kind);
                }
                if let Some(m) = matched {
                    node = node.matched(m.clone());
                }
                Some(TreeRow::Node(node))
            }
        }
    }

    fn context_menu(&self, index: usize, cx: &App) -> Vec<MenuEntry> {
        match self.rows.get(index) {
            Some(Row::Stock { hit, .. }) => self.stock_menu(hit, cx),
            Some(Row::Asset { id, .. }) => self.asset_menu(*id, cx),
            Some(Row::Group { .. }) => self.group_menu(index, cx),
            None => Vec::new(),
        }
    }
}
