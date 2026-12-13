//! The command palette (AP-PAL): one box for assets, commands (`>`), the open asset's properties (`@`) and, for
//! Duplicate to… and Move to…, a GDT picker. Ctrl+P opens it on assets, Ctrl+Shift+P on commands, Ctrl+E on recents,
//! Ctrl+T on assets that open as kept tabs. Titanium's `CommandPalette` is the frame; this is what it searches.
//!
//! The ranking is pure and tested here: assets rank as the Explorer's search menu does (`ap_model::query`), commands
//! and properties by [`text_score`], GDTs by [`rank_gdts`].

use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::time::Duration;

use ap_model::query::{self, Matcher, TopAssets};
use ap_model::record::{GdtId, RecordId};
use ap_model::view::RecordView;
use titanium::palette::PaletteMode;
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
/// The icon of a deffile button's row and of an extension switched on or off: an action.
const BUTTON_ICON: Icon = Icon::Action;

/// The icons of a property row and a GDT row (AP-PAL-05; commands carry their own glyphs, assets their type's mark).
const PROPERTY_ICON: Icon = Icon::Property;
const GDT_ICON: Icon = Icon::Gdt;

/// A command row's vector icon, where the kit draws what the command's glyph stands for (AP-PAL-05): the row keeps
/// its glyph as the fallback, so a command with no icon here still has its mark.
fn command_icon(command: Command, glyph: &str) -> Option<Icon> {
    // Commands whose glyph is shared with other commands or maps directly to a dedicated kit icon.
    match command {
        Command::SaveAll => return Some(Icon::Save),
        Command::ShowCommands => return Some(Icon::Command),
        Command::Back => return Some(Icon::ArrowLeft),
        Command::Forward => return Some(Icon::ArrowRight),
        Command::NewGdt | Command::GroupByGdt => return Some(Icon::Gdt),
        Command::GroupByType => return Some(Icon::Tag),
        Command::Compare | Command::SyncWithRadiant => return Some(Icon::Compare),
        Command::Rename => return Some(Icon::Pencil),
        Command::CopyAssets | Command::CopyName | Command::CopyGdtPath | Command::Duplicate | Command::DuplicateTo | Command::CreateLocalCopy => {
            return Some(Icon::Copy);
        }
        Command::PasteAssets => return Some(Icon::Paste),
        Command::Pin => return Some(Icon::Pin),
        Command::Reveal | Command::ToggleInspector => return Some(Icon::PanelOpen),
        Command::ShowInFileExplorer => return Some(Icon::Folder),
        Command::ResetToDefaults | Command::ResetRecoil => return Some(Icon::Refresh),
        Command::ShowSetProperties => return Some(Icon::CircleCheck),
        Command::ShowChangedProperties | Command::ShowChangedAssets => return Some(Icon::Dot),
        Command::ShowOverrides => return Some(Icon::Layers),
        Command::ShowPreview => return Some(Icon::Eye),
        Command::PreviewWindow => return Some(Icon::PopOut),
        Command::CheckForUpdates => return Some(Icon::Download),
        Command::WhatsNew => return Some(Icon::Star),
        Command::Components => return Some(Icon::Build),
        Command::ThemeLight => return Some(Icon::Sun),
        Command::PlayPause => return Some(Icon::Play),
        Command::PreviousFrame => return Some(Icon::ArrowLeft),
        Command::NextFrame => return Some(Icon::ArrowRight),
        Command::FirstFrame => return Some(Icon::StepBack),
        Command::LastFrame => return Some(Icon::StepForward),
        Command::FramePreview => return Some(Icon::Maximize),
        Command::CompareSaved => return Some(Icon::Compare),
        Command::ShowAllTabs => return Some(Icon::ChevronDown),
        Command::CollapseAll => return Some(Icon::Minus),
        _ => {}
    }
    Some(match glyph {
        "⌕" => Icon::Search,
        "+" => Icon::Plus,
        "✕" => Icon::Close,
        "→" => Icon::ArrowRight,
        "←" => Icon::ArrowLeft,
        "↑" => Icon::ArrowUp,
        "↓" => Icon::ArrowDown,
        "↶" => Icon::Undo,
        "↷" => Icon::Redo,
        "⚠" => Icon::Warning,
        "≡" => Icon::Property,
        "⤢" => Icon::Maximize,
        "✂" => Icon::Cut,
        "⚙" => Icon::Settings,
        "♪" => Icon::Sound,
        "◷" => Icon::History,
        "ⓘ" => Icon::Info,
        "⌖" => Icon::Weapon,
        _ => return None,
    })
}

const ASSET_HINT: &str = "↑↓ navigate · ⏎ open · Ctrl+⏎ filter the Explorer · > commands · @ property · Esc dismiss";
/// The hint while the list holds assets of one name from different GDTs: each row leads with its GDT.
const SAME_NAME_HINT: &str = "Same name in several GDTs: each row leads with its GDT · add gdt:<name> to narrow · Ctrl+⏎ filter the Explorer";
const NEW_TAB_HINT: &str = "New tab · type to search · ⏎ opens it in its own tab";
const RECENT_HINT: &str = "Recently opened · type to search · > commands · @ property";
const TABS_HINT: &str = "Open tabs · type to search · > commands · @ property";
const COMMAND_HINT: &str = "↑↓ navigate · ⏎ run · Esc dismiss";
const PROPERTY_HINT: &str = "↑↓ navigate · ⏎ jump to property · Esc dismiss";
const NO_ASSET_HINT: &str = "Open an asset first to jump to one of its properties";
/// The box's sentence in a GDT picker.
const GDT_PLACEHOLDER: &str = "Type a GDT name";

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

/// The slow search (AP-PAL-10): which keystroke it answers, the waiting task and what finished. The corpus the scan
/// reads is the document's (copied once per state of the store).
#[derive(Default)]
struct Scan {
    gate: Gate,
    task: Option<Task<()>>,
    ready: Option<Vec<PaletteItem>>,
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
    /// The row highlighted when the list lands: among assets sharing the best match's name, the one in the open
    /// asset's GDT (else the Explorer's).
    prefer: Option<usize>,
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
            prefer: None,
        });
        titanium::overlay::open_palette_with(source, initial, window, cx);
    });
}

impl Palette {
    fn asset_item(&self, doc: &Document, id: RecordId) -> PaletteItem {
        let rec = doc.store.record(id);
        let gdt = query::short_gdt(doc.store.gdt(rec.gdt()).name());
        let others = other_gdts(doc, id);
        PaletteItem {
            title: rec.name().to_owned().into(),
            detail: asset_detail(rec.type_name(), gdt, &others).into(),
            mono: true,
            // The type's icon where the kit has one; its 2-char code tile for niche types; its glyph otherwise.
            icon: crate::explorer::icon_of(rec.type_name()),
            code: crate::explorer::code_of(rec.type_name()).map(Into::into),
            glyph: Some(crate::explorer::glyph_of(rec.type_name()).into()),
            glyph_kind: crate::explorer::kind_of(rec.type_name()),
            ..Default::default()
        }
    }

    /// The asset rows' items, with the hint saying so when some share a name across GDTs, and the row to highlight.
    fn asset_items(&mut self, doc: &Document, ids: &[RecordId], typed: bool) -> Vec<PaletteItem> {
        let keyed: Vec<(String, GdtId)> =
            ids.iter().map(|&id| (doc.store.record(id).name().to_ascii_lowercase(), doc.store.record(id).gdt())).collect();
        self.prefer = if typed { prefer_in_gdt(&keyed, &[self.snap.active_gdt, self.snap.explorer_gdt]) } else { None };
        if typed && shares_a_name(&keyed) {
            self.hint = SAME_NAME_HINT.into();
        }
        ids.iter().map(|&id| self.asset_item(doc, id)).collect()
    }

    /// Open tabs, or recents; else the Explorer's query ranked like the search menu (AP-PAL-07, AP-PAL-08).
    fn assets(&mut self, text: &str, cx: &mut App) -> Vec<PaletteItem> {
        let tokens = query::parse(text);
        self.prefer = None;
        let slow = {
            let doc = self.document.read(cx);
            palette_scan::wants_async(&tokens, doc.root.is_some(), doc.store.len())
        };
        if slow {
            return self.start_scan(tokens, cx);
        }
        let doc = self.document.read(cx);
        self.hint = assets_hint(self.keeps_tab, !text.is_empty(), self.recent).into();
        let ids: Vec<RecordId> = if tokens.is_empty() {
            self.narrow = None;
            if self.recent {
                // In the GDT each was opened from, so two assets of one name are two recents (nav.rs).
                let store = &doc.store;
                let resolved = doc.nav.resolve_recent(
                    |name, gdt| store.find_gdt(gdt).and_then(|g| store.find_in_gdt(g, name)),
                    |name| store.find(name),
                );
                seed_rows(resolved, self.snap.active)
            } else {
                seed_rows(self.snap.tabs.clone(), None)
            }
        } else {
            self.search(doc, text, &tokens)
        };
        self.rows = ids.iter().map(|&id| Pick::Asset(id)).collect();
        let typed = !tokens.is_empty();
        let document = self.document.clone();
        self.asset_items(document.read(cx), &ids, typed)
    }

    fn search(&mut self, doc: &Document, text: &str, tokens: &[query::QueryToken]) -> Vec<RecordId> {
        // Name words only narrow: `is:chang` turning into `is:changed` is a new question.
        let narrowable = narrowable(text, tokens);
        let count = doc.store.len();
        let source: Vec<RecordId> = match &self.narrow {
            Some(n) if narrowable && narrows(n, text, count) => n.matches.clone(),
            _ => doc.store.records().map(|(id, _)| id).collect(),
        };
        let views: Vec<_> = source.iter().map(|&id| doc.view(id)).collect();
        let (top, kept) = match_views(&views, tokens, LIMIT);
        self.narrow = narrowable.then(|| Narrow { text: text.to_lowercase(), matches: kept, count });
        top
    }

    /// Every command that applies, ranked by "Category: Name" then keywords (AP-PAL-12).
    fn commands(&mut self, q: &str, cx: &App) -> Vec<PaletteItem> {
        self.hint = COMMAND_HINT.into();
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
                icon: command_icon(info.command, info.glyph),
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
                icon: Some(BUTTON_ICON),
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
                    icon: Some(Icon::Copy),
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
                    icon: Some(BUTTON_ICON),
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
        let groups = self.document.read(cx).scan_corpus();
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
        let document = self.document.clone();
        self.scan.ready = Some(self.asset_items(document.read(cx), ids, true));
        cx.notify();
    }

    /// The open asset's properties, by label or key (AP-PAL-13).
    fn properties(&mut self, q: &str) -> Vec<PaletteItem> {
        self.hint = properties_hint(self.snap.active.is_some()).into();
        let labels: Vec<(&str, &str)> = self.snap.properties.iter().map(|p| (p.label.as_str(), p.key.as_str())).collect();
        let order = rank_properties(&labels, q);
        self.rows = order.iter().map(|&i| Pick::Property(self.snap.properties[i].key.clone())).collect();
        order
            .iter()
            .map(|&i| {
                let p = &self.snap.properties[i];
                PaletteItem {
                    title: p.label.clone().into(),
                    detail: format!("{} · {}", p.key, p.section).into(),
                    icon: Some(PROPERTY_ICON),
                    ..Default::default()
                }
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
        let top = gdt_order(&candidates, q, &first);
        self.hint = gdt_hint(&pick.title, pick.verb, top.is_empty()).into();
        self.rows = top.iter().map(|&g| Pick::Gdt(g)).collect();
        top.iter()
            .map(|&g| {
                let n = store.gdt(g).assets().len();
                let detail = gdt_detail(n, Some(g) == last);
                PaletteItem {
                    title: query::short_gdt(store.gdt(g).name()).to_owned().into(),
                    detail: detail.into(),
                    icon: Some(GDT_ICON),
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

    /// Among assets sharing the best match's name, the one in the GDT being worked in is highlighted.
    fn initial(&self, _: &str, items: &[PaletteItem]) -> Option<usize> {
        self.prefer.filter(|&i| i < items.len()).or_else(|| items.iter().position(PaletteItem::selectable))
    }

    /// Ctrl+Enter on an asset query: the Explorer keeps it as its filter, so the search goes on there with every
    /// match listed under its GDT. Commands, properties and a GDT picker have no such filter.
    fn accept_query(&mut self, query: &str, window: &mut Window, cx: &mut App) -> bool {
        if !keeps_as_filter(self.picker.is_some(), query) {
            return false;
        }
        let text = query.trim().to_owned();
        self.bench.update(cx, |b, cx| b.keep_search_in_explorer(&text, window, cx)).is_ok()
    }

    fn closed(&mut self, window: &mut Window, cx: &mut App) {
        self.scan.gate.cancel();
        self.scan.task = None;
        // The palette ran its pick before it closed; the keys the window owns go back to it, unless the pick opened a
        // dialog, which keeps the keyboard so Escape and Enter reach it (AP-WIN-08), or an editor, which has it (AP-PAL-11).
        // A pick that opens the next palette does so a beat later (see [`open`]): wait that beat, or this would hand the
        // keyboard back to the window under the new palette and the chain's start would be forgotten.
        if self.opened_editor {
            return;
        }
        let bench = self.bench.clone();
        window.defer(cx, move |window, cx| {
            if !titanium::overlay::is_dialog_open(window, cx) {
                bench.update(cx, |b, cx| b.refocus(window, cx)).ok();
            }
        });
    }

    fn placeholder(&self) -> SharedString {
        if self.picker.is_some() { GDT_PLACEHOLDER.into() } else { commands::PALETTE_SENTENCE.into() }
    }

    fn label(&self) -> SharedString {
        self.placeholder()
    }

    fn footer(&self, _: &str, _: &[PaletteItem]) -> SharedString {
        self.hint.clone()
    }

    /// `>` commands and `@` properties badge the query row; a GDT picker takes neither, so it has no modes.
    fn modes(&self) -> Vec<PaletteMode> {
        modes_for(self.picker.is_some())
    }
}

// ── Pure parts ───────────────────────────────────────────────────────────────────────────────────────────────────

/// The query modes the palette badges (`>` Commands, `@` Properties), or none for a GDT picker, which reads every
/// keystroke as part of a GDT's name.
fn modes_for(picker: bool) -> Vec<PaletteMode> {
    if picker { Vec::new() } else { PaletteMode::defaults() }
}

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

/// The hint line for an asset query (AP-PAL-06).
fn assets_hint(keeps_tab: bool, typed: bool, recent: bool) -> &'static str {
    if keeps_tab {
        NEW_TAB_HINT
    } else if typed {
        ASSET_HINT
    } else if recent {
        RECENT_HINT
    } else {
        TABS_HINT
    }
}

/// The hint line of the `@` list (AP-PAL-13, AP-CMD-10): it asks for an asset first when none is open.
fn properties_hint(has_active: bool) -> &'static str {
    if has_active { PROPERTY_HINT } else { NO_ASSET_HINT }
}

/// The hint line of a GDT picker (AP-PAL-14).
fn gdt_hint(title: &str, verb: &str, none: bool) -> String {
    if none {
        format!("{title}… · no GDT matches · Esc dismiss")
    } else {
        format!("{title}… · ↑↓ navigate · ⏎ {verb} · Esc dismiss")
    }
}

/// The rows an empty asset query lists (AP-PAL-07): the recents that still resolve, without `exclude` (the active
/// asset), or the open tabs; each once, at most [`LIMIT`].
fn seed_rows(ids: impl IntoIterator<Item = RecordId>, exclude: Option<RecordId>) -> Vec<RecordId> {
    let mut seen = HashSet::new();
    ids.into_iter().filter(|id| Some(*id) != exclude).filter(|id| seen.insert(*id)).take(LIMIT).collect()
}

/// The other GDTs (short names) holding an asset named as `id` is, in load order; shipped assets aren't in a GDT.
fn other_gdts(doc: &Document, id: RecordId) -> Vec<String> {
    let store = &doc.store;
    let rec = store.record(id);
    let named = store.all_named(rec.name());
    if named.len() < 2 {
        return Vec::new();
    }
    named
        .iter()
        .filter(|&&o| o != id && store.record(o).is_live() && !store.is_stock(o) && store.record(o).gdt() != rec.gdt())
        .map(|&o| query::short_gdt(store.gdt(store.record(o).gdt()).name()).to_owned())
        .collect()
}

/// An asset row's detail: "bulletweapon · zm_weapons"; when other GDTs hold an asset of the same name, the GDT leads
/// and they are named ("zm_weapons · bulletweapon · also in mp_weapons"), so the rows read apart (AP-PAL-07).
fn asset_detail(type_name: &str, gdt: &str, others: &[String]) -> String {
    if others.is_empty() {
        format!("{type_name} · {gdt}")
    } else {
        format!("{gdt} · {type_name} · also in {}", crate::persist::name_list(others))
    }
}

/// Whether two of the rows (lower-cased name, GDT) share a name.
fn shares_a_name<G>(rows: &[(String, G)]) -> bool {
    rows.iter().enumerate().any(|(i, (n, _))| rows[..i].iter().any(|(m, _)| m == n))
}

/// The row to highlight: when other rows share the first row's name, the first of them in the first GDT of `prefer`
/// that has one; else `None` (the first row, as usual).
fn prefer_in_gdt<G: Copy + PartialEq>(rows: &[(String, G)], prefer: &[Option<G>]) -> Option<usize> {
    let (first, _) = rows.first()?;
    let same: Vec<usize> = (0..rows.len()).filter(|&i| rows[i].0 == *first).collect();
    if same.len() < 2 {
        return None;
    }
    prefer.iter().flatten().find_map(|g| same.iter().copied().find(|&i| rows[i].1 == *g))
}

/// Whether Ctrl+Enter hands `query` to the Explorer: an asset query with something in it, outside a GDT picker.
fn keeps_as_filter(picker: bool, query: &str) -> bool {
    let q = query.trim();
    !picker && !q.is_empty() && !q.starts_with('>') && !q.starts_with('@')
}

/// Whether a query is only name words (no quotes, no `type:` or `is:`), so a longer one can search the last matches
/// (AP-PAL-09).
fn narrowable(text: &str, tokens: &[query::QueryToken]) -> bool {
    !text.contains('"') && tokens.iter().all(|t| t.kind == query::TokenKind::Name)
}

/// Whether the last matches can answer `text` now: the same asset count, and `text` extends the last query (AP-PAL-09).
/// Backspacing, or a store that changed, searches everything again.
fn narrows(last: &Narrow, text: &str, count: usize) -> bool {
    last.count == count && text.to_lowercase().starts_with(&last.text)
}

/// The best `limit` assets for `tokens`, ranked as the Explorer's search menu ranks them, and every match (what a
/// narrowing query searches next) (AP-PAL-08).
fn match_views(views: &[RecordView<'_>], tokens: &[query::QueryToken], limit: usize) -> (Vec<RecordId>, Vec<RecordId>) {
    let mut matcher = Matcher::new(tokens);
    let mut top = TopAssets::new(query::first_name_word(tokens), limit);
    let mut kept = Vec::new();
    for view in views {
        if matcher.matches(view) {
            kept.push(view.id);
            top.offer(view);
        }
    }
    (top.into_result().into_iter().map(|v| v.id).collect(), kept)
}

/// The `@` list's rows: the properties whose label or key scores (the better of the two, lower is better), best first,
/// ties in form order, at most [`PROPERTY_LIMIT`]. `props` is (label, key) per property, in form order (AP-PAL-13).
fn rank_properties(props: &[(&str, &str)], q: &str) -> Vec<usize> {
    let mut ranked: Vec<(usize, usize)> = Vec::new();
    for (order, (label, key)) in props.iter().enumerate() {
        let score = match (text_score(label, q), text_score(key, q)) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        };
        if let Some(s) = score {
            ranked.push((s, order));
        }
    }
    ranked.sort_by_key(|r| (r.0, r.1));
    ranked.truncate(PROPERTY_LIMIT);
    ranked.into_iter().map(|r| r.1).collect()
}

/// The GDT picker's rows (AP-PAL-14). With nothing typed: the GDTs in `first` that exist (in that order, once each),
/// then the rest by name. Typed: [`rank_gdts`]. At most [`LIMIT`].
fn gdt_order<T: Copy + PartialEq>(candidates: &[(T, String)], q: &str, first: &[Option<T>]) -> Vec<T> {
    if !q.is_empty() {
        let mut ranked = rank_gdts(candidates, q);
        ranked.truncate(LIMIT);
        return ranked;
    }
    let mut out: Vec<T> = Vec::new();
    for g in first.iter().flatten() {
        if candidates.iter().any(|(id, _)| id == g) && !out.contains(g) {
            out.push(*g);
        }
    }
    let mut rest: Vec<&(T, String)> = candidates.iter().filter(|(id, _)| !out.contains(id)).collect();
    rest.sort_by(|a, b| ap_gdf::ci::cmp_ignore_case(&a.1, &b.1));
    out.extend(rest.into_iter().map(|(id, _)| *id));
    out.truncate(LIMIT);
    out
}

/// A GDT row's detail: its asset count, led by "last used" when it was the last GDT used (AP-PAL-14).
fn gdt_detail(assets: usize, last_used: bool) -> String {
    let count = if assets == 1 { "1 asset".to_owned() } else { format!("{} assets", query::group_thousands(assets)) };
    if last_used { format!("last used · {count}") } else { count }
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
    use ap_model::store::AssetStore;

    use super::*;
    use crate::test_assets::{id, root, store};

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
            Command::CompareSaved,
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
    fn ap_pal_05_command_rows_take_the_kits_icon_where_it_draws_the_same_thing() {
        assert_eq!(command_icon(Command::QuickOpen, Command::QuickOpen.info().glyph), Some(Icon::Search));
        assert_eq!(command_icon(Command::NewAsset, Command::NewAsset.info().glyph), Some(Icon::Plus));
        // Save all and Check for updates share "↓"; Copy and Preview in its own window share "⧉".
        assert_eq!(command_icon(Command::SaveAll, Command::SaveAll.info().glyph), Some(Icon::Save));
        assert_eq!(command_icon(Command::CheckForUpdates, Command::CheckForUpdates.info().glyph), Some(Icon::Download));
        assert_eq!(command_icon(Command::CopyName, Command::CopyName.info().glyph), Some(Icon::Copy));
        assert_eq!(command_icon(Command::PreviewWindow, Command::PreviewWindow.info().glyph), Some(Icon::PopOut));
        assert_eq!(command_icon(Command::Rename, Command::Rename.info().glyph), Some(Icon::Pencil));
        assert_eq!(command_icon(Command::Compare, Command::Compare.info().glyph), Some(Icon::Compare));
        // A glyph the kit has no icon for stays a glyph.
        assert_eq!(command_icon(Command::TextBigger, Command::TextBigger.info().glyph), None);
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
        assert_eq!((PROPERTY_ICON, GDT_ICON, BUTTON_ICON), (Icon::Property, Icon::Gdt, Icon::Action));
    }

    #[test]
    fn ap_pal_14_a_gdt_picker_badges_no_mode_and_the_palette_badges_commands_and_properties() {
        assert!(modes_for(true).is_empty());
        let prefixes: Vec<String> = modes_for(false).iter().map(|m| m.prefix.to_string()).collect();
        assert_eq!(prefixes, vec![">", "@"]);
    }

    #[test]
    fn ap_pal_07_assets_of_one_name_lead_with_their_gdt_and_name_the_others() {
        let a: &[u8] = b"{\r\n\t\"nade\" ( \"grenadeweapon.gdf\" )\r\n\t{\r\n\t}\r\n\t\"gun\" ( \"bulletweapon.gdf\" )\r\n\t{\r\n\t}\r\n}\r\n";
        let d = Document::new(crate::persist::test_store::store_with(a));
        let both = d.store.all_named("nade").to_vec();
        assert_eq!(both.len(), 2, "a.gdt and b.gdt both hold a nade");
        assert_eq!(other_gdts(&d, both[0]), vec!["b".to_owned()]);
        assert_eq!(other_gdts(&d, both[1]), vec!["a".to_owned()]);
        assert!(other_gdts(&d, id(&d.store, "gun")).is_empty());
        assert_eq!(asset_detail("bulletweapon", "a", &[]), "bulletweapon · a");
        assert_eq!(asset_detail("grenadeweapon", "a", &["b".into()]), "a · grenadeweapon · also in b");
        assert_eq!(asset_detail("x", "a", &["b".into(), "c".into(), "d".into()]), "a · x · also in b, c and 1 more");
    }

    #[test]
    fn ap_pal_07_the_highlight_goes_to_the_same_name_in_the_gdt_being_worked_in() {
        let rows = vec![("nade".to_owned(), 0), ("nade".to_owned(), 1), ("nader".to_owned(), 2)];
        assert!(shares_a_name(&rows));
        assert!(!shares_a_name(&rows[1..]));
        // The open asset's GDT first, then the Explorer's.
        assert_eq!(prefer_in_gdt(&rows, &[Some(1), Some(0)]), Some(1));
        assert_eq!(prefer_in_gdt(&rows, &[None, Some(0)]), Some(0));
        // A GDT with no asset of that name, or a name nothing shares, leaves the first row.
        assert_eq!(prefer_in_gdt(&rows, &[Some(2)]), None);
        assert_eq!(prefer_in_gdt(&rows[1..], &[Some(2)]), None);
        assert_eq!(prefer_in_gdt::<usize>(&[], &[Some(0)]), None);
        assert!(SAME_NAME_HINT.contains("gdt:"));
    }

    #[test]
    fn ap_pal_08_ctrl_enter_keeps_an_asset_query_as_the_explorers_filter() {
        assert!(keeps_as_filter(false, "nade gdt:b"));
        assert!(!keeps_as_filter(false, "  "), "nothing typed");
        assert!(!keeps_as_filter(false, ">save"), "a command");
        assert!(!keeps_as_filter(false, "@damage"), "a property");
        assert!(!keeps_as_filter(true, "zm"), "a GDT picker");
    }

    #[test]
    fn ap_pal_14_gdts_rank_exact_then_prefix_then_contains_then_shorter() {
        let list = gdts(&["zm_weapons", "weapons", "t7_weapons_extra", "weapons_zm", "other"]);
        let names: Vec<&str> = rank_gdts(&list, "weapons").iter().map(|&g| list[g].1.as_str()).collect();
        assert_eq!(names, vec!["weapons", "weapons_zm", "zm_weapons", "t7_weapons_extra"]);
        assert!(rank_gdts(&list, "nothing").is_empty());
    }

    fn names(s: &AssetStore, ids: &[RecordId]) -> Vec<String> {
        ids.iter().map(|&i| s.record(i).name().to_owned()).collect()
    }

    fn views(s: &AssetStore) -> Vec<RecordView<'_>> {
        s.records().map(|(id, _)| RecordView { store: s, id, problems: false }).collect()
    }

    #[test]
    fn ap_pal_06_each_list_says_what_it_holds_and_how_to_use_it() {
        assert_eq!(assets_hint(true, false, false), NEW_TAB_HINT);
        // Typing wins over the list it started from.
        assert_eq!(assets_hint(false, true, true), ASSET_HINT);
        assert_eq!(assets_hint(false, false, true), "Recently opened · type to search · > commands · @ property");
        assert_eq!(assets_hint(false, false, false), "Open tabs · type to search · > commands · @ property");
        assert_eq!(COMMAND_HINT, "↑↓ navigate · ⏎ run · Esc dismiss");
        assert_eq!(properties_hint(true), "↑↓ navigate · ⏎ jump to property · Esc dismiss");
        assert_eq!(properties_hint(false), "Open an asset first to jump to one of its properties");
        assert_eq!(
            gdt_hint("Duplicate gun", "duplicate", false),
            "Duplicate gun… · ↑↓ navigate · ⏎ duplicate · Esc dismiss"
        );
        assert_eq!(gdt_hint("Move gun", "move", true), "Move gun… · no GDT matches · Esc dismiss");
        assert_eq!(ASSET_HINT, "↑↓ navigate · ⏎ open · Ctrl+⏎ filter the Explorer · > commands · @ property · Esc dismiss");
    }

    #[test]
    fn ap_pal_02_the_box_says_what_it_is_for() {
        assert_eq!(commands::PALETTE_SENTENCE, "Go to asset, or type > for commands, @ for a property");
        assert_eq!(GDT_PLACEHOLDER, "Type a GDT name");
    }

    #[test]
    fn ap_pal_07_and_cmd_09_ctrl_e_recents_leave_out_the_active_asset_once_each_at_most_12() {
        let names: Vec<String> = (0..14).map(|i| format!("gun{i:02}")).collect();
        let blocks: Vec<String> = names.iter().map(|n| root(n, "bulletweapon", &[])).collect();
        let s = store(&blocks, &[]);
        let ids: Vec<RecordId> = names.iter().map(|n| id(&s, n)).collect();
        // gun00 is the active asset; gun01 is recent twice.
        let mut resolved = vec![ids[0], ids[1], ids[1]];
        resolved.extend(ids[2..].iter().copied());
        let rows = seed_rows(resolved, Some(ids[0]));
        assert_eq!(rows.len(), LIMIT);
        assert_eq!(rows[0], ids[1]);
        assert!(!rows.contains(&ids[0]));
        // Open tabs keep their order, the active one included.
        assert_eq!(seed_rows(vec![ids[3], ids[0], ids[3]], None), vec![ids[3], ids[0]]);
    }

    #[test]
    fn ap_pal_08_the_query_ranks_the_best_and_keeps_every_match_of_the_type_asked_for() {
        let s = store(
            &[
                root("gun", "bulletweapon", &[]),
                root("gunner", "bulletweapon", &[]),
                root("big_gun", "bulletweapon", &[]),
                root("gun_fx", "fx", &[]),
                root("rifle", "bulletweapon", &[]),
            ],
            &[],
        );
        let all = views(&s);
        let (top, kept) = match_views(&all, &query::parse("gun"), LIMIT);
        assert_eq!(names(&s, &top)[0], "gun", "an exact name ranks first");
        assert_eq!(names(&s, &kept).len(), 4, "every asset containing the word is a match");
        assert!(!names(&s, &kept).contains(&"rifle".to_owned()));
        let (typed, _) = match_views(&all, &query::parse("gun type:bulletweapon"), LIMIT);
        assert_eq!(names(&s, &typed).len(), 3, "type: leaves the fx asset out");
        let (few, _) = match_views(&all, &query::parse("gun"), 2);
        assert_eq!(few.len(), 2, "the best two only");
    }

    #[test]
    fn ap_pal_09_a_name_query_narrows_only_while_it_extends_and_the_store_holds() {
        assert!(narrowable("gun", &query::parse("gun")));
        assert!(narrowable("gun zm", &query::parse("gun zm")));
        assert!(!narrowable("\"gun", &query::parse("\"gun")), "a quoted phrase searches everything");
        assert!(!narrowable("is:changed", &query::parse("is:changed")));
        assert!(!narrowable("type:fx", &query::parse("type:fx")));
        let last = Narrow { text: "gu".to_owned(), matches: Vec::new(), count: 9 };
        assert!(narrows(&last, "gun", 9));
        assert!(narrows(&last, "GUN", 9), "case does not matter");
        assert!(!narrows(&last, "gun", 10), "the store changed: search everything");
        assert!(!narrows(&last, "g", 9), "backspacing searches everything again");
    }

    #[test]
    fn ap_pal_13_the_at_list_ranks_by_the_better_of_label_or_key_in_form_order_at_most_40() {
        let props = [
            ("Clip Size", "clipSize"),
            ("Damage", "damage"),
            ("Fire Type", "fireType"),
            ("Burst Damage", "burstDamage"),
        ];
        // "Damage" starts with it; "Burst Damage" has it at a word start (its key only inside a word).
        assert_eq!(rank_properties(&props, "damage"), vec![1, 3]);
        // The key alone matches when the label doesn't.
        assert_eq!(rank_properties(&props, "clipsize"), vec![0]);
        assert_eq!(rank_properties(&props, "zz"), Vec::<usize>::new());
        assert_eq!(rank_properties(&props, ""), vec![0, 1, 2, 3], "nothing typed keeps form order");
        let many: Vec<(String, String)> = (0..50).map(|i| (format!("Prop {i}"), format!("k{i}"))).collect();
        let refs: Vec<(&str, &str)> = many.iter().map(|(l, k)| (l.as_str(), k.as_str())).collect();
        assert_eq!(rank_properties(&refs, "prop").len(), PROPERTY_LIMIT);
    }

    #[test]
    fn ap_pal_14_an_empty_picker_lists_last_used_then_the_ones_in_play_then_az() {
        let list = gdts(&["alpha", "beta", "gamma", "delta"]);
        // gamma was used last and is also the active asset's: once, first. Then the rest A to Z.
        assert_eq!(gdt_order(&list, "", &[Some(2), Some(2), None]), vec![2, 0, 1, 3]);
        // A GDT that doesn't exist is skipped.
        assert_eq!(gdt_order(&list, "", &[Some(9)]), vec![0, 1, 3, 2], "alpha, beta, delta, gamma");
        // Typed text ranks, and the lists in play don't lead.
        assert_eq!(gdt_order(&list, "ta", &[Some(2)]), vec![1, 3]);
        let long: Vec<String> = (0..20).map(|i| format!("g{i:02}")).collect();
        let many: Vec<(usize, String)> = long.iter().enumerate().map(|(i, n)| (i, n.clone())).collect();
        assert_eq!(gdt_order(&many, "", &[]).len(), LIMIT);
        assert_eq!(gdt_detail(1, false), "1 asset");
        assert_eq!(gdt_detail(1234, true), "last used · 1,234 assets");
        assert_eq!(gdt_detail(0, false), "0 assets");
    }
}
