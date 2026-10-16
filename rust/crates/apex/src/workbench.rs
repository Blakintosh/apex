//! The main window: title bar and menus, the Explorer, the editor card and the status bar. The install is found, its
//! GDTs indexed and its deffiles interpreted on a background task; the window is up and drawn before any of it lands.

use std::sync::Arc;
use std::time::Instant;

use ap_gdf::AssetSchema;
use ap_gdt::encoding::GdtEncoding;
use ap_model::record::RecordId;
use ap_model::store::{AssetStore, GdtLoad};
use titanium::prelude::*;

use crate::document::Document;
use crate::explorer::Explorer;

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
    open: Option<Open>,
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
            open: None,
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

    fn open_asset(&mut self, id: RecordId, cx: &mut Context<Self>) {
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
        self.open = Some(Open { name: rec.name().to_string().into(), kind: rec.type_name().to_string().into(), gdt: gdt.into(), lines });
        cx.notify();
    }

    fn menus(&self) -> MenuBar {
        let themes = [("Graphite", ThemeId::Graphite), ("Slate", ThemeId::Slate), ("Midnight", ThemeId::Midnight), ("Light", ThemeId::Light)]
            .into_iter()
            .map(|(label, id)| MenuEntry::item(label, move |_, cx| Theme::set(id, cx)))
            .collect();
        MenuBar::new("menu-bar")
            .state(&self.menu_bar)
            .menu("File", vec![MenuEntry::item("Exit", |_, cx| cx.quit())])
            .menu("Edit", vec![MenuEntry::item("Undo", |_, _| {}).disabled(Some("Nothing to undo"))])
            .menu("View", vec![MenuEntry::submenu("Theme", themes)])
            .menu("Asset", vec![MenuEntry::item("Compare with…", |_, _| {}).disabled(Some("Open an asset first"))])
            .menu("Tools", vec![MenuEntry::item("Stock library", |_, _| {}).disabled(Some("Not ported yet"))])
            .menu("Help", vec![MenuEntry::item("About Apex", |window, cx| {
                titanium::overlay::message(window, cx, "Apex", "The Black Ops III asset editor, in Rust.");
            })])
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
                        bench.update(cx, |b, cx| b.open_asset(open, cx));
                    }
                }),
            )
    }

    fn render_editor(&self) -> AnyElement {
        let Some(open) = &self.open else {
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

impl Render for Workbench {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        panel(Surface::Base)
            .fill()
            .child(TitleBar::new().left(self.menus()))
            .child(
                hstack()
                    .grow()
                    .gap(Space::S2)
                    .pad_x(Space::S2)
                    .child(self.render_explorer(cx))
                    .child(self.render_editor()),
            )
            .child(StatusBar::new().message(self.status()))
    }
}
