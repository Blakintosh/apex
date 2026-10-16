//! The main window: title bar and menus, the Explorer, the editor card and the status bar. The install is found, its
//! GDTs indexed and its deffiles interpreted on a background task; the window is up and drawn before any of it lands.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Instant;

use ap_gdf::AssetSchema;
use ap_gdt::encoding::GdtEncoding;
use ap_model::record::RecordId;
use ap_model::store::{AssetStore, GdtLoad};
use titanium::prelude::*;

use crate::commands::{self, Command};
use crate::document::Document;
use crate::explorer::Explorer;
use crate::tabs::Tabs;

/// Where finding and loading the install stands.
pub enum Install {
    Loading,
    NotFound,
    Ready { gdts: usize, assets: usize, types: usize, millis: u128 },
}

/// What the background load hands the UI thread.
struct Loaded {
    gdts: Vec<GdtLoad>,
    schemas: Vec<Arc<AssetSchema>>,
    millis: u128,
}

/// A row of the editor: a category heading, or a property with its value as the asset holds it.
#[derive(Clone)]
enum Line {
    Category(SharedString),
    Property { label: SharedString, value: SharedString, set: bool },
}

/// The asset open in the editor card.
struct Open {
    name: SharedString,
    kind: SharedString,
    gdt: SharedString,
    lines: Vec<Line>,
}

pub struct Workbench {
    install: Install,
    document: Option<Entity<Document>>,
    enc: GdtEncoding,
    explorer: Entity<Explorer>,
    tree_scroll: UniformListScrollHandle,
    props_scroll: UniformListScrollHandle,
    menu_bar: Entity<MenuBarState>,
    tabs: Tabs,
    /// What each open tab shows, built when it's first opened.
    opened: HashMap<RecordId, Open>,
    focus: titanium::actions::FocusHandle,
    _load: Option<Task<()>>,
}

impl Workbench {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let explorer = cx.new(|cx| Explorer::new(window, cx));
        let enc = GdtEncoding::for_code_page(u16::try_from(winx::code_page::ansi_code_page()).unwrap_or(1252));
        let mut bench = Workbench {
            install: Install::Loading,
            document: None,
            enc,
            explorer,
            tree_scroll: UniformListScrollHandle::new(),
            props_scroll: UniformListScrollHandle::new(),
            menu_bar: MenuBarState::new(cx),
            tabs: Tabs::default(),
            opened: HashMap::new(),
            focus: cx.focus_handle(),
            _load: None,
        };
        bench.load(cx);
        bench
    }

    /// Finds the install, indexes every GDT it lists and interprets its deffiles, off the UI thread.
    fn load(&mut self, cx: &mut Context<Self>) {
        let enc = self.enc;
        let task = cx.background_spawn(async move {
            let started = Instant::now();
            let inputs = ap_files::DetectInputs::from_system();
            let probe: Arc<dyn ap_files::Probe> = Arc::new(ap_files::FsProbe);
            let env = ap_files::GameEnvironment::detect(&inputs, None, &probe);
            let root = env.bo3_root()?.to_path_buf();
            let sources = ap_files::enumerate_gdts(&env);
            let guard = ap_files::WriteGuard::from_system();
            let (gdts, _unreadable) = ap_files::sources::load_for_store(&sources, enc, &guard, &|_| {});
            let deffiles = ap_files::sources::DeffileDir(root.join("deffiles"));
            let loaded = ap_gdf::load_all(&deffiles, None, &mut |_| {});
            let schemas = loaded.schemas.iter().map(|(_, s)| s.clone()).collect();
            Some(Loaded { gdts, schemas, millis: started.elapsed().as_millis() })
        });
        self._load = Some(cx.spawn(async move |this, cx| {
            let result = task.await;
            this.update(cx, |this, cx| this.apply_load(result, cx)).ok();
        }));
    }

    fn apply_load(&mut self, loaded: Option<Loaded>, cx: &mut Context<Self>) {
        let Some(loaded) = loaded else {
            self.install = Install::NotFound;
            cx.notify();
            return;
        };
        let mut store = AssetStore::new(Arc::new(ap_files::sources::DiskBodies::default()), self.enc);
        store.add_gdts(loaded.gdts);
        store.resolve_types();
        let types = loaded.schemas.len();
        for schema in loaded.schemas {
            store.set_schema(schema);
        }
        let gdts = store.gdts().count();
        let assets = store.records().count();
        self.install = Install::Ready { gdts, assets, types, millis: loaded.millis };
        let document = cx.new(|_| Document::new(store));
        self.explorer.update(cx, |e, cx| e.set_document(document.clone(), cx));
        self.document = Some(document);
        cx.notify();
    }

    fn open_asset(&mut self, id: RecordId, preview: bool, cx: &mut Context<Self>) {
        self.tabs.open(id, preview);
        if !self.opened.contains_key(&id) {
            self.build_open(id, cx);
        }
        self.forget_closed();
        cx.notify();
    }

    /// Drops what closed tabs showed.
    fn forget_closed(&mut self) {
        let open: Vec<RecordId> = self.tabs.open.iter().map(|t| t.id).collect();
        self.opened.retain(|id, _| open.contains(id));
    }

    fn build_open(&mut self, id: RecordId, cx: &mut Context<Self>) {
        let Some(document) = self.document.clone() else { return };
        let store = &document.read(cx).store;
        let rec = store.record(id);
        let gdt = store.gdts().find(|(g, _)| *g == rec.gdt()).map(|(_, g)| g.name().to_string()).unwrap_or_default();
        let values = store.values(id);
        let mut lines = Vec::new();
        match store.schema(rec.type_name()) {
            Some(schema) => {
                let mut category = None;
                for def in schema.properties.iter().filter(|d| d.default_visible || values.get(&d.key).is_some()) {
                    if category.as_deref() != Some(def.category.as_str()) {
                        category = Some(def.category.clone());
                        lines.push(Line::Category(def.category.clone().into()));
                    }
                    let own = values.get(&def.key);
                    let value = own.cloned().unwrap_or_else(|| def.default.clone());
                    lines.push(Line::Property { label: def.label.clone().into(), value: value.into(), set: own.is_some() });
                }
            }
            None => lines.extend(values.iter().map(|(k, v)| Line::Property {
                label: k.to_string().into(),
                value: v.to_string().into(),
                set: true,
            })),
        }
        self.opened.insert(id, Open { name: rec.name().to_string().into(), kind: rec.type_name().to_string().into(), gdt: gdt.into(), lines });
    }

    /// Runs a command from a key, a menu or the palette.
    pub fn run(&mut self, command: Command, window: &mut Window, cx: &mut Context<Self>) {
        match command {
            Command::CloseTab => {
                if let Some(i) = self.tabs.active {
                    self.tabs.close(i);
                }
            }
            Command::CloseOtherTabs => {
                if let Some(i) = self.tabs.active {
                    self.tabs.close_others(i);
                }
            }
            Command::NextTab => self.tabs.cycle(true),
            Command::PreviousTab => self.tabs.cycle(false),
            Command::Back | Command::Forward => {
                let live: std::collections::HashSet<RecordId> = match &self.document {
                    Some(d) => d.read(cx).store.records().map(|(id, _)| id).collect(),
                    None => Default::default(),
                };
                let exists = |id: RecordId| live.contains(&id);
                let landed = if command == Command::Back { self.tabs.back(exists) } else { self.tabs.forward(exists) };
                if let Some(id) = landed
                    && !self.opened.contains_key(&id)
                {
                    self.build_open(id, cx);
                }
            }
            Command::ThemeGraphite => Theme::set(ThemeId::Graphite, cx),
            Command::ThemeSlate => Theme::set(ThemeId::Slate, cx),
            Command::ThemeMidnight => Theme::set(ThemeId::Midnight, cx),
            Command::ThemeLight => Theme::set(ThemeId::Light, cx),
            Command::ThemeSystem => {
                Theme::set(if titanium::theme::system_is_dark(cx) { ThemeId::Graphite } else { ThemeId::Light }, cx);
            }
            Command::SearchAssets => {
                let input = self.explorer.read(cx).input.clone();
                input.update(cx, |i, cx| i.focus(window, cx));
            }
            Command::About => titanium::overlay::message(window, cx, "Apex", "The Black Ops III asset editor, in Rust."),
            Command::Exit => cx.quit(),
            Command::OpenFileMenu => self.open_menu(0, window, cx),
            Command::OpenEditMenu => self.open_menu(1, window, cx),
            Command::OpenViewMenu => self.open_menu(2, window, cx),
            Command::OpenAssetMenu => self.open_menu(3, window, cx),
            Command::OpenToolsMenu => self.open_menu(4, window, cx),
            Command::OpenHelpMenu => self.open_menu(5, window, cx),
            _ => {}
        }
        self.forget_closed();
        cx.notify();
    }

    fn open_menu(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.menu_bar.update(cx, |m, cx| m.open(index, window, cx));
    }


    fn menus(&self, cx: &mut Context<Self>) -> MenuBar {
        let bench = cx.entity();
        let item = |c: Command| {
            let bench = bench.clone();
            commands::item(c, move |c, window, cx| bench.update(cx, |b, cx| b.run(c, window, cx)))
        };
        let themes = vec![
            item(Command::ThemeSystem),
            item(Command::ThemeGraphite),
            item(Command::ThemeSlate),
            item(Command::ThemeMidnight),
            item(Command::ThemeLight),
        ];
        MenuBar::new("menu-bar")
            .state(&self.menu_bar)
            .menu("File", vec![
                item(Command::NewAsset),
                item(Command::NewGdt),
                MenuEntry::Separator,
                item(Command::SaveAll),
                item(Command::RestorePrevious),
                item(Command::DiscardAll),
                MenuEntry::Separator,
                item(Command::Exit),
            ])
            .menu("Edit", vec![
                item(Command::Undo),
                item(Command::Redo),
                MenuEntry::Separator,
                item(Command::CutAssets),
                item(Command::CopyAssets),
                item(Command::PasteAssets),
                item(Command::Delete),
                MenuEntry::Separator,
                item(Command::QuickOpen),
                item(Command::ShowCommands),
                item(Command::OpenRecent),
                item(Command::GoToProperty),
                item(Command::FilterProperties),
                item(Command::SearchAssets),
                MenuEntry::Separator,
                item(Command::Back),
                item(Command::Forward),
            ])
            .menu("View", vec![
                item(Command::ToggleExplorer),
                item(Command::ToggleInspector),
                item(Command::MaximizePreview),
                item(Command::PreviewWindow),
                MenuEntry::Separator,
                item(Command::ShowAllProperties),
                item(Command::ShowSetProperties),
                item(Command::ShowChangedProperties),
                item(Command::ShowProblemProperties),
                item(Command::ShowOverrides),
                MenuEntry::Separator,
                item(Command::GroupByGdt),
                item(Command::GroupByType),
                item(Command::CollapseAll),
                MenuEntry::Separator,
                item(Command::NextTab),
                item(Command::PreviousTab),
                item(Command::CloseTab),
                item(Command::CloseOtherTabs),
                item(Command::ShowAllTabs),
                MenuEntry::Separator,
                MenuEntry::submenu("Theme", themes),
            ])
            .menu("Asset", vec![
                item(Command::Compare),
                item(Command::OpenAsTable),
                MenuEntry::Separator,
                item(Command::Rename),
                item(Command::Duplicate),
                item(Command::DuplicateTo),
                item(Command::MoveTo),
                item(Command::Derive),
                item(Command::Underive),
                item(Command::ChangeWeaponClass),
                MenuEntry::Separator,
                item(Command::AddProperty),
                item(Command::UndoAllChanges),
                MenuEntry::Separator,
                item(Command::GoToParent),
                item(Command::GoToReference),
                item(Command::Pin),
                item(Command::Reveal),
                item(Command::CopyName),
            ])
            .menu("Tools", vec![
                item(Command::Components),
                item(Command::StockSounds),
                item(Command::SyncWithRadiant),
                MenuEntry::Separator,
                item(Command::CheckForUpdates),
            ])
            .menu("Help", vec![item(Command::WhatsNew), item(Command::About)])
    }

    fn status(&self) -> String {
        match &self.install {
            Install::Loading => "Loading GDTs…".into(),
            Install::NotFound => "No Black Ops III install found".into(),
            Install::Ready { gdts, assets, types, millis } => {
                format!("Loaded {gdts} GDTs · {assets} assets · {types} asset types in {millis} ms")
            }
        }
    }

    fn render_explorer(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let explorer = self.explorer.clone();
        let chips_target = self.explorer.clone();
        let bench = cx.entity();
        let e = self.explorer.read(cx);
        let search = ChipSearchField::new("explorer-search", "Search assets", &e.input, e.chips())
            .placeholder(format!("Search {}", e.count_line))
            .on_event(move |event, _, cx| chips_target.update(cx, |e, cx| e.chip_event(event, cx)));
        let note = e.note.clone();
        Card::new()
            .width(Width::Sidebar)
            .child(vstack().pad(Space::S2).child(search))
            .child(
                vstack()
                    .pad_x(Space::S3)
                    .child(text(Text::Caption, e.count_line.clone()).fg(Fg::Subtle))
                    .children((!note.is_empty()).then(|| text(Text::Caption, note).fg(Fg::Subtle))),
            )
            .child(
                TreeTable::new("explorer", "Explorer", &self.explorer, &self.tree_scroll, Columns {
                    first: "GDT files".into(),
                    rest: vec![],
                })
                .on_event(move |event, _, cx| {
                    if let Some(open) = explorer.update(cx, |e, cx| e.handle(event, cx)) {
                        bench.update(cx, |b, cx| b.open_asset(open.0, open.1, cx));
                    }
                }),
            )
    }

    fn render_editor(&self) -> AnyElement {
        let Some(open) = self.tabs.active_id().and_then(|id| self.opened.get(&id)) else {
            let (title, message) = match &self.install {
                Install::Loading => ("Loading the install", "Indexing every GDT the BO3 tools list."),
                Install::NotFound => ("Find your Black Ops III install", "Apex looked in TA_TOOLS_PATH and your Steam libraries."),
                Install::Ready { .. } => ("Open an asset", "Pick one in the Explorer."),
            };
            return Card::new().grow().child(EmptyState::new("start", title).message(message)).into_any_element();
        };
        let lines = open.lines.clone();
        let rows = VirtualList::new("properties", lines.len(), &self.props_scroll, move |range, _, _| {
            range
                .filter_map(|i| lines.get(i).cloned())
                .map(|line| match line {
                    Line::Category(name) => hstack().pad_x(Space::S4).pad_y(Space::S1).child(text(Text::BodyStrong, name)).into_any_element(),
                    Line::Property { label, value, set } => hstack()
                        .gap(Space::S3)
                        .pad_x(Space::S6)
                        .child(vstack().width(Width::FieldMedium).child(text(Text::Body, label)))
                        .child(text(Text::Mono, value).fg(if set { Fg::Default } else { Fg::Subtle }))
                        .into_any_element(),
                })
                .collect()
        });
        Card::new()
            .grow()
            .child(
                vstack()
                    .gap(Space::S1)
                    .pad(Space::S5)
                    .child(text(Text::Caption, format!("{}  /  {}", open.gdt, open.kind)).fg(Fg::Muted))
                    .child(text(Text::Title, open.name.clone())),
            )
            .child(rows)
            .into_any_element()
    }
}

impl Workbench {
    fn render_tabs(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let document = self.document.as_ref()?.read(cx);
        if self.tabs.open.is_empty() {
            return None;
        }
        let tabs = self
            .tabs
            .open
            .iter()
            .map(|t| {
                let rec = document.store.record(t.id);
                let mut tab = Tab::new(rec.name().to_string()).preview(t.preview).changed(document.store.change_count(t.id) > 0);
                if let Some(kind) = crate::explorer::kind_of(rec.type_name()) {
                    tab = tab.kind(kind);
                }
                tab
            })
            .collect();
        let bench = cx.entity();
        let order: Vec<usize> =
            self.tabs.mru().iter().filter_map(|id| self.tabs.open.iter().position(|t| t.id == *id)).collect();
        Some(
            TabStrip::new("editor-tabs", "Open assets", tabs, self.tabs.active.unwrap_or(0)).overflow_order(order).on_event(
                move |event, _, cx| {
                    bench.update(cx, |b, cx| {
                        match event {
                            TabEvent::Select(i) => b.tabs.select(i),
                            TabEvent::Close(i) => b.tabs.close(i),
                            TabEvent::Menu(_) => {}
                        }
                        b.forget_closed();
                        cx.notify();
                    });
                },
            )
            .into_any_element(),
        )
    }
}

impl Render for Workbench {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let bench = cx.entity();
        let scope = commands::route(key_scope("Workbench", &self.focus), move |c, window, cx| {
            bench.update(cx, |b, cx| b.run(c, window, cx));
        });
        let tabs = self.render_tabs(cx);
        scope.child(
            panel(Surface::Base)
                .fill()
                .child(TitleBar::new().left(self.menus(cx)))
                .child(
                    hstack()
                        .grow()
                        .gap(Space::S2)
                        .pad_x(Space::S2)
                        .child(self.render_explorer(cx))
                        .child(vstack().grow().children(tabs).child(self.render_editor())),
                )
                .child(StatusBar::new().message(self.status())),
        )
    }
}
