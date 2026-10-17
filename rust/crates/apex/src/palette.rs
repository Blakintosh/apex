//! The command palette (AP-PAL): one box for assets, commands (`>`), the open asset's properties (`@`) and, for
//! Duplicate to… and Move to…, a GDT picker. Ctrl+P opens it on assets, Ctrl+Shift+P on commands, Ctrl+E on recents,
//! Ctrl+T on assets that open as kept tabs. Titanium's `CommandPalette` is the frame; this is what it searches.
//!
//! The ranking is pure and tested here: assets rank as the Explorer's search menu does (`ap_model::query`), commands
//! and properties by [`text_score`], GDTs by [`rank_gdts`].

use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use ap_model::query::{self, Matcher, TopAssets};
use ap_model::record::{GdtId, RecordId};
use ap_model::store::ScanAsset;
use titanium::prelude::*;

use crate::commands::{self, Command, Scope};
use crate::document::Document;
use crate::editor::{AssetEditor, PropertyChoice};
use crate::guard::GuardedSpawn as _;
use crate::palette_scan::{self, Gate, Poll};
use crate::workbench::Workbench;

/// The most rows an asset or GDT list shows (AP-PAL-07).
const LIMIT: usize = 12;
/// The most commands (AP-PAL-12) and properties (AP-PAL-13) a list shows.
const COMMAND_LIMIT: usize = 60;
const PROPERTY_LIMIT: usize = 40;
/// The most deffile buttons of the open asset a `>` list adds after the commands (AP-CMD-50).
const BUTTON_LIMIT: usize = 30;
/// The glyph of a deffile button's row.
const BUTTON_GLYPH: &str = "▸";

/// The glyphs of a property row and a GDT row (AP-PAL-05; commands carry their own, assets their type's).
const PROPERTY_GLYPH: &str = "≡";
const GDT_GLYPH: &str = "▣";

const ASSET_HINT: &str = "↑↓ navigate · ⏎ open · > commands · @ property · Esc dismiss";
const NEW_TAB_HINT: &str = "New tab · type to search · ⏎ opens it in its own tab";

/// What opens the palette.
pub enum Kind {
    /// Ctrl+P.
    Assets,
    /// Ctrl+T: the pick opens as a kept tab.
    NewTab,
    /// Ctrl+E.
    Recent,
    /// Ctrl+Shift+P: `>` already typed.
    Commands,
    /// Go to property…: `@` already typed.
    Properties,
    /// Duplicate to…, Move to…, Paste from the palette: a GDT.
    Gdt(GdtPick),
}

/// What a GDT picker does with the GDT chosen.
pub type GdtPicked = Rc<dyn Fn(GdtId, &mut Window, &mut App)>;

/// A GDT picker's job: what it asks, what the Enter key does, which GDT can't be chosen.
#[derive(Clone)]
pub struct GdtPick {
    /// "Duplicate gun to": the hint's lead.
    pub title: String,
    /// "duplicate", "move", "paste".
    pub verb: &'static str,
    pub exclude: Option<GdtId>,
    pub pick: GdtPicked,
}

/// What the palette needs to know of the window, taken when it opens (the window can't change under a modal).
pub struct Snapshot {
    /// Open tabs, most recent first.
    pub tabs: Vec<RecordId>,
    pub active: Option<RecordId>,
    /// The commands that apply now (the palette leaves the others out).
    pub available: HashSet<Command>,
    /// On or off, for the toggles.
    pub checked: HashMap<Command, bool>,
    pub properties: Vec<PropertyChoice>,
    pub editor: Option<WeakEntity<AssetEditor>>,
    /// The GDT the Explorer's selection sits in, and the open asset's.
    pub explorer_gdt: Option<GdtId>,
    pub active_gdt: Option<GdtId>,
    /// The assets Back and Forward would go to, so their rows can say "Back to ar_base" (AP-EDT-07).
    pub back: Option<String>,
    pub forward: Option<String>,
    /// The open asset's name and the deffile buttons it can run now: (group, button, title) (AP-CMD-50).
    pub asset_name: String,
    pub buttons: Vec<(usize, usize, String)>,
    /// "Turn on <extension> for N assets" over the selection (AP-BRW-45).
    pub bulk: Vec<crate::explorer::bulk::Offer>,
    /// The open asset's extension exports while the extension is on: (extension id, command) (AP-EXT-16).
    pub exports: Vec<(String, String)>,
}

impl Snapshot {
    pub fn of(bench: &Workbench, cx: &App) -> Snapshot {
        let document = bench.document.as_ref().map(|d| d.read(cx));
        let mut available = HashSet::new();
        let mut checked = HashMap::new();
        for info in commands::ALL {
            if crate::dialogs::available(bench, info.command, cx) {
                available.insert(info.command);
            }
            if info.toggle
                && let Some(on) = crate::dialogs::checked(bench, info.command, cx)
            {
                checked.insert(info.command, on);
            }
        }
        let active = bench.tabs.active_id();
        let editor = bench.active_editor();
        let properties = editor.as_ref().map(|e| e.read(cx).property_choices()).unwrap_or_default();
        let active_gdt = active.zip(document).map(|(id, d)| d.store.record(id).gdt());
        let explorer_gdt = bench.explorer.read(cx).paste_target(cx);
        let buttons = editor.as_ref().map(|e| e.read(cx).palette_buttons()).unwrap_or_default();
        let asset_name = active.zip(document).map(|(id, d)| d.store.record(id).name().to_owned()).unwrap_or_default();
        let exports = editor.as_ref().map(|e| e.read(cx).palette_exports()).unwrap_or_default();
        Snapshot {
            exports,
            bulk: bench.bulk_offers(cx),
            back: bench.history_target_name(Command::Back, cx),
            forward: bench.history_target_name(Command::Forward, cx),
            asset_name,
            buttons,
            tabs: bench.tabs.mru().iter().copied().filter(|id| bench.tabs.open.iter().any(|t| t.id == *id)).collect(),
            active,
            available,
            checked,
            properties,
            editor: editor.map(|e| e.downgrade()),
            explorer_gdt,
            active_gdt,
        }
    }
}

enum Pick {
    Asset(RecordId),
    Command(Command),
    /// A deffile button of the open asset: its group and its place in it.
    Button(usize, usize),
    Property(String),
    Gdt(GdtId),
    /// An extension's export of the open asset, copied: its place in the snapshot's exports.
    Export(usize),
    /// An extension switched on or off for the selection: its place in the snapshot's offers.
    Bulk(usize),
}

/// What a plain-name query last matched, so typing one more letter searches those and not every asset (AP-PAL-09).
struct Narrow {
    text: String,
    matches: Vec<RecordId>,
    count: usize,
}

/// The slow search (AP-PAL-10): which keystroke it answers, the waiting task, what finished, and the corpus the scan
/// reads (copied once per state of the store).
/// Which state of the store a scan corpus was copied from.
type CorpusKey = (u64, usize);

#[derive(Default)]
struct Scan {
    gate: Gate,
    task: Option<Task<()>>,
    ready: Option<Vec<PaletteItem>>,
    corpus: Option<(CorpusKey, Arc<Vec<Vec<ScanAsset>>>)>,
}

pub struct Palette {
    bench: WeakEntity<Workbench>,
    me: WeakEntity<Palette>,
    document: Entity<Document>,
    snap: Snapshot,
    recent: bool,
    keeps_tab: bool,
    picker: Option<GdtPick>,
    rows: Vec<Pick>,
    hint: SharedString,
    narrow: Option<Narrow>,
    scan: Scan,
    /// An asset was opened from the palette: the keyboard goes to its editor, not back to the window (AP-PAL-11).
    opened_editor: bool,
}

/// Opens the palette. Deferred a beat, so a command that opens it from inside the workbench's own update can still
/// read the workbench.
pub fn open(kind: Kind, bench: &Entity<Workbench>, window: &mut Window, cx: &mut App) {
    let bench = bench.clone();
    window.defer(cx, move |window, cx| {
        if titanium::overlay::is_dialog_open(window, cx) {
            return;
        }
        let Some(document) = bench.read(cx).document.clone() else { return };
        let snap = Snapshot::of(bench.read(cx), cx);
        let (initial, recent, keeps_tab, picker) = match kind {
            Kind::Assets => ("", false, false, None),
            Kind::NewTab => ("", false, true, None),
            Kind::Recent => ("", true, false, None),
            Kind::Commands => (">", false, false, None),
            Kind::Properties => ("@", false, false, None),
            Kind::Gdt(pick) => ("", false, false, Some(pick)),
        };
        let source = cx.new(|cx| Palette {
            bench: bench.downgrade(),
            me: cx.weak_entity(),
            document,
            snap,
            recent,
            keeps_tab,
            picker,
            rows: Vec::new(),
            hint: SharedString::default(),
            narrow: None,
            scan: Scan::default(),
            opened_editor: false,
        });
        titanium::overlay::open_palette_with(source, initial, window, cx);
    });
}

impl Palette {
    fn asset_item(&self, doc: &Document, id: RecordId) -> PaletteItem {
        let rec = doc.store.record(id);
        let gdt = query::short_gdt(doc.store.gdt(rec.gdt()).name());
        PaletteItem {
            title: rec.name().to_owned().into(),
            detail: format!("{} · {gdt}", rec.type_name()).into(),
            mono: true,
            glyph: Some(crate::explorer::glyph_of(rec.type_name()).into()),
            glyph_kind: crate::explorer::kind_of(rec.type_name()),
            ..Default::default()
        }
    }

    /// Open tabs, or recents; else the Explorer's query ranked like the search menu (AP-PAL-07, AP-PAL-08).
    fn assets(&mut self, text: &str, cx: &mut App) -> Vec<PaletteItem> {
        let tokens = query::parse(text);
        let slow = {
            let doc = self.document.read(cx);
            palette_scan::wants_async(&tokens, doc.root.is_some(), doc.store.len())
        };
        if slow {
            return self.start_scan(tokens, cx);
        }
        let doc = self.document.read(cx);
        self.hint = if self.keeps_tab {
            NEW_TAB_HINT.into()
        } else if !text.is_empty() {
            ASSET_HINT.into()
        } else if self.recent {
            "Recently opened · type to search · > commands · @ property".into()
        } else {
            "Open tabs · type to search · > commands · @ property".into()
        };
        let ids: Vec<RecordId> = if tokens.is_empty() {
            self.narrow = None;
            let seed: Vec<RecordId> = if self.recent {
                doc.nav
                    .recent
                    .iter()
                    .filter_map(|n| doc.store.find(n))
                    .filter(|id| Some(*id) != self.snap.active)
                    .collect()
            } else {
                self.snap.tabs.clone()
            };
            let mut seen = HashSet::new();
            seed.into_iter().filter(|id| seen.insert(*id)).take(LIMIT).collect()
        } else {
            self.search(doc, text, &tokens)
        };
        self.rows = ids.iter().map(|&id| Pick::Asset(id)).collect();
        ids.iter().map(|&id| self.asset_item(doc, id)).collect()
    }

    fn search(&mut self, doc: &Document, text: &str, tokens: &[query::QueryToken]) -> Vec<RecordId> {
        // Name words only narrow: `is:chang` turning into `is:changed` is a new question.
        let narrowable = !text.contains('"') && tokens.iter().all(|t| t.kind == query::TokenKind::Name);
        let count = doc.store.len();
        let source: Vec<RecordId> = match &self.narrow {
            Some(n) if narrowable && n.count == count && text.to_lowercase().starts_with(&n.text) => n.matches.clone(),
            _ => doc.store.records().map(|(id, _)| id).collect(),
        };
        let views: Vec<_> = source.iter().map(|&id| doc.view(id)).collect();
        let word = query::first_name_word(tokens);
        let mut matcher = Matcher::new(tokens);
        let mut top = TopAssets::new(word, LIMIT);
        let mut kept = Vec::new();
        for view in &views {
            if matcher.matches(view) {
                kept.push(view.id);
                top.offer(view);
            }
        }
        self.narrow = narrowable.then(|| Narrow { text: text.to_lowercase(), matches: kept, count });
        top.into_result().into_iter().map(|v| v.id).collect()
    }

    /// Every command that applies, ranked by "Category: Name" then keywords (AP-PAL-12).
    fn commands(&mut self, q: &str, cx: &App) -> Vec<PaletteItem> {
        self.hint = "↑↓ navigate · ⏎ run · Esc dismiss".into();
        let mut ranked: Vec<(usize, usize, &'static commands::Info)> = Vec::new();
        for (order, info) in commands::ALL.iter().enumerate() {
            if !self.snap.available.contains(&info.command) || !wired(info.command) {
                continue;
            }
            let score = text_score(&palette_title(info), q).or_else(|| {
                (!info.keywords.is_empty()).then(|| text_score(info.keywords, q).map(|k| 10 + k)).flatten()
            });
            if let Some(s) = score {
                ranked.push((s, order, info));
            }
        }
        ranked.sort_by_key(|r| (r.0, r.1));
        let _ = cx;
        self.rows = ranked.iter().take(COMMAND_LIMIT).map(|r| Pick::Command(r.2.command)).collect();
        let mut items: Vec<PaletteItem> = ranked
            .iter()
            .take(COMMAND_LIMIT)
            .map(|(_, _, info)| PaletteItem {
                title: self.command_title(info).into(),
                shortcut: (info.scope == Scope::Window && !info.keys.is_empty())
                    .then(|| info.command.gesture_text().into()),
                detail: command_detail(info, self.snap.checked.get(&info.command).copied()).into(),
                glyph: Some(info.glyph.into()),
                ..Default::default()
            })
            .collect();
        // The open asset's deffile buttons ("Medal 4 → Add Item"), after the app's own commands (AP-CMD-50).
        let mut buttons: Vec<(usize, usize, &(usize, usize, String))> = Vec::new();
        for (order, b) in self.snap.buttons.iter().enumerate() {
            if let Some(score) = text_score(&b.2, q) {
                buttons.push((score, order, b));
            }
        }
        buttons.sort_by_key(|b| (b.0, b.1));
        buttons.truncate(BUTTON_LIMIT);
        for (_, _, (g, k, title)) in buttons {
            self.rows.push(Pick::Button(*g, *k));
            items.push(PaletteItem {
                title: title.clone().into(),
                detail: format!("deffile button on {}", self.snap.asset_name).into(),
                glyph: Some(BUTTON_GLYPH.into()),
                ..Default::default()
            });
        }
        // The open asset's extension exports (AP-EXT-16, AP-CMD-50).
        for (i, (_, command)) in self.snap.exports.iter().enumerate() {
            if text_score(command, q).is_some() {
                self.rows.push(Pick::Export(i));
                items.push(PaletteItem {
                    title: command.clone().into(),
                    detail: format!("{}, its own and inherited values", self.snap.asset_name).into(),
                    glyph: Some("⧉".into()),
                    ..Default::default()
                });
            }
        }
        // Extensions switched on or off for the selected assets (AP-BRW-45).
        for (i, offer) in self.snap.bulk.iter().enumerate() {
            let label = offer.label();
            if text_score(&label, q).is_some() {
                self.rows.push(Pick::Bulk(i));
                items.push(PaletteItem {
                    title: label.into(),
                    detail: "extension".into(),
                    glyph: Some(BUTTON_GLYPH.into()),
                    ..Default::default()
                });
            }
        }
        items
    }

    /// The row's title: "Go: Back", or "Go: Back to ar_base" when there is somewhere to go (AP-EDT-07).
    fn command_title(&self, info: &commands::Info) -> String {
        let target = match info.command {
            Command::Back => self.snap.back.as_deref(),
            Command::Forward => self.snap.forward.as_deref(),
            _ => None,
        };
        history_title(info, target)
    }

    // ── The slow search (AP-PAL-10) ──────────────────────────────────────────────────────────────────────────────

    /// Waits for the typing to go quiet, then scans the corpus off the UI thread; the list stays empty (the footer says
    /// "Searching") until the answer lands, if it is still the answer wanted.
    fn start_scan(&mut self, tokens: Vec<query::QueryToken>, cx: &mut App) -> Vec<PaletteItem> {
        self.hint = "Searching…".into();
        self.rows.clear();
        self.narrow = None;
        let generation = self.scan.gate.keystroke(crate::clock::now().0);
        let (gate, me) = (self.scan.gate.clone(), self.me.clone());
        self.scan.task = Some(cx.spawn(async move |cx| {
            // Quiet for 150 ms first; a newer keystroke makes this one stale.
            loop {
                match gate.poll(generation, crate::clock::now().0) {
                    Poll::Stale => return,
                    Poll::Run => break,
                    Poll::Wait(ms) => cx.background_executor().timer(Duration::from_millis(ms)).await,
                }
            }
            let work = me.update(cx, |p, cx| p.begin_scan(generation, tokens, cx)).ok().flatten();
            let Some(work) = work else { return };
            // None: a newer keystroke cancelled it between chunks, or it failed.
            let Some(Some(ids)) = work.await else { return };
            me.update(cx, |p, cx| p.finish_scan(generation, &ids, cx)).ok();
        }));
        Vec::new()
    }

    /// The copy of the corpus the scan reads, made again only when the store has changed.
    fn corpus(&mut self, cx: &App) -> Arc<Vec<Vec<ScanAsset>>> {
        let doc = self.document.read(cx);
        let key = (doc.store.revision(), doc.problems.len());
        if let Some((have, groups)) = &self.scan.corpus
            && *have == key
        {
            return groups.clone();
        }
        let groups = Arc::new(doc.store.scan_snapshot(&doc.problems));
        self.scan.corpus = Some((key, groups.clone()));
        groups
    }

    /// The quiet time is over: starts the scan on a background thread (None when a keystroke got in first).
    fn begin_scan(
        &mut self,
        generation: u64,
        tokens: Vec<query::QueryToken>,
        cx: &mut Context<Self>,
    ) -> Option<Task<Option<Option<Vec<RecordId>>>>> {
        if !self.scan.gate.is_current(generation) {
            return None;
        }
        let groups = self.corpus(cx);
        let gate = self.scan.gate.clone();
        Some(cx.guarded_spawn(move || {
            let found = palette_scan::scan(&groups, &tokens, LIMIT, &|| !gate.is_current(generation))?;
            Some(found.iter().map(|a| a.id).collect::<Vec<RecordId>>())
        }))
    }

    /// The scan's answer, unless a newer keystroke overtook it: the list the palette shows now.
    fn finish_scan(&mut self, generation: u64, ids: &[RecordId], cx: &mut Context<Self>) {
        if !self.scan.gate.is_current(generation) {
            return;
        }
        self.hint = ASSET_HINT.into();
        self.rows = ids.iter().map(|&id| Pick::Asset(id)).collect();
        let doc = self.document.read(cx);
        self.scan.ready = Some(ids.iter().map(|&id| self.asset_item(doc, id)).collect());
        cx.notify();
    }

    /// The open asset's properties, by label or key (AP-PAL-13).
    fn properties(&mut self, q: &str) -> Vec<PaletteItem> {
        self.hint = if self.snap.active.is_none() {
            "Open an asset first to jump to one of its properties".into()
        } else {
            "↑↓ navigate · ⏎ jump to property · Esc dismiss".into()
        };
        let mut ranked: Vec<(usize, usize, &PropertyChoice)> = Vec::new();
        for (order, p) in self.snap.properties.iter().enumerate() {
            let score = match (text_score(&p.label, q), text_score(&p.key, q)) {
                (Some(a), Some(b)) => Some(a.min(b)),
                (a, b) => a.or(b),
            };
            if let Some(s) = score {
                ranked.push((s, order, p));
            }
        }
        ranked.sort_by_key(|r| (r.0, r.1));
        ranked.truncate(PROPERTY_LIMIT);
        self.rows = ranked.iter().map(|r| Pick::Property(r.2.key.clone())).collect();
        ranked
            .iter()
            .map(|(_, _, p)| PaletteItem {
                title: p.label.clone().into(),
                detail: format!("{} · {}", p.key, p.section).into(),
                glyph: Some(PROPERTY_GLYPH.into()),
                ..Default::default()
            })
            .collect()
    }

    /// The GDTs matching what was typed; with nothing typed, the ones in play first (AP-PAL-14).
    fn gdts(&mut self, text: &str, pick: &GdtPick, cx: &App) -> Vec<PaletteItem> {
        let doc = self.document.read(cx);
        let store = &doc.store;
        let q = text.trim();
        let candidates: Vec<(GdtId, String)> = store
            .gdts()
            .filter(|(id, _)| Some(*id) != pick.exclude)
            .map(|(id, g)| (id, query::short_gdt(g.name()).to_owned()))
            .collect();
        let last = doc.nav.last_gdt.as_deref().and_then(|n| store.find_gdt(n));
        let first = [last, self.snap.explorer_gdt, self.snap.active_gdt];
        let top: Vec<GdtId> = if q.is_empty() {
            let mut out: Vec<GdtId> = Vec::new();
            for g in first.into_iter().flatten() {
                if candidates.iter().any(|(id, _)| *id == g) && !out.contains(&g) {
                    out.push(g);
                }
            }
            let mut rest: Vec<&(GdtId, String)> = candidates.iter().filter(|(id, _)| !out.contains(id)).collect();
            rest.sort_by(|a, b| ap_gdf::ci::cmp_ignore_case(&a.1, &b.1));
            out.extend(rest.into_iter().map(|(id, _)| *id));
            out.truncate(LIMIT);
            out
        } else {
            let mut ranked = rank_gdts(&candidates, q);
            ranked.truncate(LIMIT);
            ranked
        };
        self.hint = if top.is_empty() {
            format!("{}… · no GDT matches · Esc dismiss", pick.title).into()
        } else {
            format!("{}… · ↑↓ navigate · ⏎ {} · Esc dismiss", pick.title, pick.verb).into()
        };
        self.rows = top.iter().map(|&g| Pick::Gdt(g)).collect();
        top.iter()
            .map(|&g| {
                let n = store.gdt(g).assets().len();
                let count = if n == 1 { "1 asset".to_owned() } else { format!("{} assets", query::group_thousands(n)) };
                let detail = if Some(g) == last { format!("last used · {count}") } else { count };
                PaletteItem {
                    title: query::short_gdt(store.gdt(g).name()).to_owned().into(),
                    detail: detail.into(),
                    glyph: Some(GDT_GLYPH.into()),
                    ..Default::default()
                }
            })
            .collect()
    }
}

impl PaletteSource for Palette {
    fn items(&mut self, text: &str, cx: &mut App) -> Vec<PaletteItem> {
        // Any keystroke overtakes a scan in flight; only a slow query starts another.
        self.scan.gate.cancel();
        self.scan.task = None;
        self.scan.ready = None;
        if let Some(pick) = self.picker.clone() {
            return self.gdts(text, &pick, cx);
        }
        if let Some(rest) = text.strip_prefix('>') {
            return self.commands(rest.trim(), cx);
        }
        if let Some(rest) = text.strip_prefix('@') {
            return self.properties(rest.trim());
        }
        self.assets(text, cx)
    }

    fn run(&mut self, index: usize, window: &mut Window, cx: &mut App) {
        let Some(pick) = self.rows.get(index) else { return };
        match pick {
            Pick::Asset(id) => {
                let (id, preview) = (*id, !self.keeps_tab);
                // The keyboard goes to the opened editor's first field, not back to the window (AP-PAL-11).
                self.opened_editor = true;
                self.bench
                    .update(cx, |b, cx| {
                        b.open_asset(id, preview, window, cx);
                        b.focus_editor(id, window, cx);
                    })
                    .ok();
            }
            Pick::Command(command) => {
                let command = *command;
                // Run from the palette, Next tab is one step: there is no held Ctrl to let go of (AP-CMD-34).
                self.bench
                    .update(cx, |b, cx| {
                        b.run(command, window, cx);
                        b.end_tab_walk(cx);
                    })
                    .ok();
            }
            Pick::Button(group, button) => {
                let (group, button) = (*group, *button);
                if let Some(editor) = self.snap.editor.as_ref().and_then(WeakEntity::upgrade) {
                    editor.update(cx, |e, cx| e.press_button(group, button, window, cx));
                }
            }
            Pick::Export(i) => {
                if let Some((id, _)) = self.snap.exports.get(*i).cloned()
                    && let Some(editor) = self.snap.editor.as_ref().and_then(WeakEntity::upgrade)
                {
                    editor.update(cx, |e, cx| e.copy_export(&id, cx));
                }
            }
            Pick::Bulk(i) => {
                if let Some(offer) = self.snap.bulk.get(*i).cloned() {
                    self.bench.update(cx, |b, cx| b.run_bulk_switch(&offer.manifest.id, offer.on, cx)).ok();
                }
            }
            Pick::Property(key) => {
                let key = key.clone();
                if let Some(editor) = self.snap.editor.as_ref().and_then(WeakEntity::upgrade) {
                    editor.update(cx, |e, cx| e.go_to_property(&key, window, cx));
                }
            }
            Pick::Gdt(gdt) => {
                if let Some(pick) = &self.picker {
                    (pick.pick.clone())(*gdt, window, cx);
                }
            }
        }
    }

    fn ready(&mut self, _: &str, _: &mut App) -> Option<Vec<PaletteItem>> {
        self.scan.ready.take()
    }

    fn closed(&mut self, window: &mut Window, cx: &mut App) {
        self.scan.gate.cancel();
        self.scan.task = None;
        // The palette ran its pick before it closed; the keys the window owns go back to it, unless the pick opened a
        // dialog, which keeps the keyboard so Escape and Enter reach it (AP-WIN-08), or an editor, which has it (AP-PAL-11).
        if !self.opened_editor && !titanium::overlay::is_dialog_open(window, cx) {
            self.bench.update(cx, |b, cx| b.refocus(window, cx)).ok();
        }
    }

    fn placeholder(&self) -> SharedString {
        if self.picker.is_some() { "Type a GDT name".into() } else { commands::PALETTE_SENTENCE.into() }
    }

    fn label(&self) -> SharedString {
        self.placeholder()
    }

    fn footer(&self, _: &str, _: &[PaletteItem]) -> SharedString {
        self.hint.clone()
    }
}

// ── Pure parts ───────────────────────────────────────────────────────────────────────────────────────────────────

/// "View: Show Explorer"; the category is left off when the name already says it ("Close tab") (AP-PAL-12).
pub fn palette_title(info: &commands::Info) -> String {
    if info.name.to_lowercase().contains(&info.category.to_lowercase()) {
        info.name.to_owned()
    } else {
        format!("{}: {}", info.category, info.name)
    }
}

/// A command's title with the asset Back or Forward would go to ("Go: Back to ar_base"); other commands, and a history
/// with nowhere to go, keep [`palette_title`].
fn history_title(info: &commands::Info, target: Option<&str>) -> String {
    let base = palette_title(info);
    match (info.command, target) {
        (Command::Back | Command::Forward, Some(name)) => format!("{base} to {name}"),
        _ => base,
    }
}

/// A row's detail: "On" or "Off" for a toggle, else where a scoped key works.
fn command_detail(info: &commands::Info, checked: Option<bool>) -> &'static str {
    if info.toggle {
        return if checked.unwrap_or(false) { "On" } else { "Off" };
    }
    match info.scope {
        Scope::Explorer => "in the Explorer",
        Scope::AnimPreview => "in the anim preview",
        Scope::Viewport => "in the preview",
        Scope::RecoilPreview => "in the recoil preview",
        Scope::Window => "",
    }
}

/// Commands no part of the app runs yet; the palette leaves them out rather than list a row that does nothing.
/// Whoever wires one removes it here.
const NOT_WIRED: &[Command] = &[];

pub fn wired(command: Command) -> bool {
    !NOT_WIRED.contains(&command)
}

/// Scores a command title or property label against what was typed (lower is better): starts with it, then a word
/// starting with it, then contains it, then its letters in order with fewer skipped characters better. `None` when
/// the letters aren't all there (C# `TextScore`).
pub fn text_score(text: &str, query: &str) -> Option<usize> {
    if query.is_empty() {
        return Some(0);
    }
    let t: Vec<char> = text.chars().flat_map(char::to_lowercase).collect();
    let q: Vec<char> = query.chars().flat_map(char::to_lowercase).collect();
    let find = |from: usize| {
        (from..=t.len().saturating_sub(q.len())).find(|&i| t.len() >= q.len() && t[i..i + q.len()] == q[..])
    };
    if let Some(at) = find(0) {
        if at == 0 {
            return Some(0);
        }
        // A later word starting with the query ("Explorer: Group by type" for "group").
        let mut i = Some(at);
        while let Some(pos) = i {
            if !t[pos - 1].is_alphanumeric() {
                return Some(1);
            }
            i = find(pos + 1);
        }
        return Some(2);
    }
    // Letters in order ("gbt" → Group By Type); fewer skipped characters rank higher.
    let (mut qi, mut gaps, mut last) = (0, 0usize, None::<usize>);
    for (i, c) in t.iter().enumerate() {
        if qi >= q.len() {
            break;
        }
        if *c != q[qi] {
            continue;
        }
        if let Some(l) = last {
            gaps += i - l - 1;
        }
        last = Some(i);
        qi += 1;
    }
    (qi == q.len()).then(|| 3 + gaps.min(1000))
}

/// A candidate with its rank.
type Ranked<'a, T> = ((u8, usize), &'a (T, String));

/// GDTs matching `q` by short name, best first: exact, starts with, contains, shorter first, then by name
/// (AP-PAL-14).
pub fn rank_gdts<T: Copy>(candidates: &[(T, String)], q: &str) -> Vec<T> {
    let mut ranked: Vec<Ranked<'_, T>> =
        candidates.iter().filter_map(|c| query::name_rank(&c.1, q).map(|r| (r, c))).collect();
    ranked.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| ap_gdf::ci::cmp_ignore_case(&a.1.1, &b.1.1)));
    ranked.into_iter().map(|r| r.1.0).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn gdts(names: &[&str]) -> Vec<(usize, String)> {
        names.iter().enumerate().map(|(i, n)| (i, (*n).to_owned())).collect()
    }

    #[test]
    fn ap_pal_12_scores_start_then_word_start_then_contains_then_letters_in_order() {
        assert_eq!(text_score("Group by type", ""), Some(0));
        assert_eq!(text_score("Group by type", "grou"), Some(0));
        assert_eq!(text_score("Explorer: Group by type", "group"), Some(1));
        assert_eq!(text_score("Explorer: Group by type", "plorer"), Some(2));
        // g(0) b(6) t(9): gaps 5 + 2.
        assert_eq!(text_score("Group by type", "gbt"), Some(3 + 5 + 2));
        assert_eq!(text_score("Group by type", "zzz"), None);
    }

    #[test]
    fn ap_pal_12_the_title_leaves_off_a_category_the_name_already_says() {
        assert_eq!(palette_title(Command::CloseTab.info()), "Close tab");
        assert_eq!(palette_title(Command::Rename.info()), "Asset: Rename…");
        assert_eq!(palette_title(Command::GroupByType.info()), "Explorer: Group by type");
    }

    #[test]
    fn ap_pal_12_keywords_match_after_the_title_and_ties_keep_catalogue_order() {
        // "palette" is a keyword of Show all commands, not part of its title.
        let info = Command::ShowCommands.info();
        assert!(text_score(&palette_title(info), "palette").is_none());
        assert!(text_score(info.keywords, "palette").is_some());
    }

    #[test]
    fn ap_pal_12_every_command_with_a_handler_is_listed() {
        // These had handlers while the list still hid them: the tab list, the preview's window and layout, the anim
        // transport, Frame and the recoil commands.
        for command in [
            Command::ShowAllTabs,
            Command::MaximizePreview,
            Command::PreviewWindow,
            Command::PlayPause,
            Command::PreviousFrame,
            Command::NextFrame,
            Command::FirstFrame,
            Command::LastFrame,
            Command::FramePreview,
            Command::Fire,
            Command::AimDownSights,
            Command::ResetRecoil,
        ] {
            assert!(wired(command), "{command:?} runs but the palette hides it");
        }
    }

    #[test]
    fn ap_pal_12_a_ranked_title_names_where_back_and_forward_go() {
        let back = Command::Back.info();
        assert_eq!(palette_title(back), "Go: Back");
        assert_eq!(history_title(back, Some("ar_base")), "Go: Back to ar_base");
        assert_eq!(history_title(back, None), "Go: Back");
        assert_eq!(history_title(Command::Forward.info(), Some("smg")), "Go: Forward to smg");
        // Other commands never take a target.
        assert_eq!(history_title(Command::Rename.info(), Some("x")), "Asset: Rename…");
    }

    #[test]
    fn ap_pal_12_scoped_commands_say_where_their_key_works() {
        assert_eq!(command_detail(Command::Delete.info(), None), "in the Explorer");
        assert_eq!(command_detail(Command::GroupByGdt.info(), Some(true)), "On");
        assert_eq!(command_detail(Command::GroupByType.info(), Some(false)), "Off");
        assert_eq!(command_detail(Command::Rename.info(), None), "");
    }

    #[test]
    fn ap_pal_05_every_listed_command_has_a_glyph_and_asset_glyphs_follow_their_type() {
        for info in commands::ALL.iter().filter(|i| wired(i.command) && !i.name.starts_with("Open the ")) {
            assert!(!info.glyph.is_empty(), "{:?} has no glyph", info.command);
        }
        assert_eq!(Command::QuickOpen.info().glyph, "⌕");
        assert_eq!(Command::Rename.info().glyph, "✎");
        assert_eq!(crate::explorer::glyph_of("BulletWeapon"), "⌖");
        assert_eq!(crate::explorer::glyph_of("xmodel"), "◇");
        assert_eq!(crate::explorer::glyph_of("aitype"), "◈");
        assert_eq!((PROPERTY_GLYPH, GDT_GLYPH), ("≡", "▣"));
    }

    #[test]
    fn ap_pal_14_gdts_rank_exact_then_prefix_then_contains_then_shorter() {
        let list = gdts(&["zm_weapons", "weapons", "t7_weapons_extra", "weapons_zm", "other"]);
        let names: Vec<&str> = rank_gdts(&list, "weapons").iter().map(|&g| list[g].1.as_str()).collect();
        assert_eq!(names, vec!["weapons", "weapons_zm", "zm_weapons", "t7_weapons_extra"]);
        assert!(rank_gdts(&list, "nothing").is_empty());
    }
}
