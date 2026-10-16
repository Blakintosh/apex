//! The main window: title bar and menus, the Explorer, the editor card and the status bar. The install is found and
//! its GDTs indexed on a background task; the window is up and drawn before any of it lands.

use std::sync::Arc;
use std::time::Instant;

use ap_files::load::LoadedGdt;
use ap_gdt::encoding::GdtEncoding;
use titanium::prelude::*;

use crate::explorer::{Explorer, GdtGroup};

/// Where finding and loading the install stands.
pub enum Install {
    Loading,
    NotFound,
    Ready { root: SharedString, gdts: usize, assets: usize, millis: u128 },
}

/// The asset open in the editor card: its header and its properties as the GDT holds them.
struct Open {
    name: SharedString,
    kind: SharedString,
    gdt: SharedString,
    props: Vec<(SharedString, SharedString)>,
}

pub struct Workbench {
    install: Install,
    loaded: Arc<Vec<LoadedGdt>>,
    enc: GdtEncoding,
    explorer: Entity<Explorer>,
    tree_scroll: UniformListScrollHandle,
    props_scroll: UniformListScrollHandle,
    menu_bar: Entity<MenuBarState>,
    open: Option<Open>,
    _load: Option<Task<()>>,
}

impl Workbench {
    pub fn new(_window: &mut Window, cx: &mut Context<Self>) -> Self {
        let explorer = cx.new(|_| Explorer::default());
        let enc = GdtEncoding::for_code_page(u16::try_from(winx::code_page::ansi_code_page()).unwrap_or(1252));
        let mut bench = Workbench {
            install: Install::Loading,
            loaded: Arc::new(Vec::new()),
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

    /// Finds the install and indexes every GDT it lists, off the UI thread.
    fn load(&mut self, cx: &mut Context<Self>) {
        let enc = self.enc;
        let task = cx.background_spawn(async move {
            let started = Instant::now();
            let inputs = ap_files::DetectInputs::from_system();
            let probe: Arc<dyn ap_files::Probe> = Arc::new(ap_files::FsProbe);
            let env = ap_files::GameEnvironment::detect(&inputs, None, &probe);
            let root = env.bo3_root()?.to_string_lossy().into_owned();
            let sources = ap_files::enumerate_gdts(&env);
            let (loaded, _unreadable) = ap_files::load::load_all(&sources, enc, &|_| {});
            Some((root, loaded, started.elapsed().as_millis()))
        });
        self._load = Some(cx.spawn(async move |this, cx| {
            let result = task.await;
            this.update(cx, |this, cx| this.apply_load(result, cx)).ok();
        }));
    }

    fn apply_load(&mut self, result: Option<(String, Vec<LoadedGdt>, u128)>, cx: &mut Context<Self>) {
        let Some((root, loaded, millis)) = result else {
            self.install = Install::NotFound;
            cx.notify();
            return;
        };
        let groups: Vec<GdtGroup> = loaded
            .iter()
            .map(|gdt| {
                let short = gdt.name.rsplit('/').next().unwrap_or(&gdt.name).trim_end_matches(".gdt").to_string();
                GdtGroup {
                    short: short.into(),
                    name: gdt.name.clone().into(),
                    assets: gdt
                        .assets
                        .iter()
                        .map(|a| (SharedString::from(a.name.clone()), SharedString::from(a.kind.type_or_parent().to_string())))
                        .collect(),
                }
            })
            .collect();
        let assets = groups.iter().map(|g| g.assets.len()).sum();
        self.install = Install::Ready { root: root.into(), gdts: groups.len(), assets, millis };
        self.loaded = Arc::new(loaded);
        self.explorer.update(cx, |e, _| e.set_groups(groups));
        cx.notify();
    }

    fn open_asset(&mut self, (g, a): (usize, usize), cx: &mut Context<Self>) {
        let Some(gdt) = self.loaded.get(g) else { return };
        let Some(asset) = gdt.assets.get(a) else { return };
        let props = ap_gdt::parse::parse_body(gdt.bytes.get(asset.body.clone()).unwrap_or_default(), self.enc);
        self.open = Some(Open {
            name: asset.name.clone().into(),
            kind: asset.kind.type_or_parent().to_string().into(),
            gdt: gdt.name.clone().into(),
            props: props.iter().map(|(k, v)| (SharedString::from(k.to_string()), SharedString::from(v.to_string()))).collect(),
        });
        cx.notify();
    }

    fn menus(&self, cx: &mut Context<Self>) -> MenuBar {
        let _ = cx;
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
            Install::Ready { gdts, assets, millis, .. } => format!("Loaded {gdts} GDTs · {assets} assets in {millis} ms"),
        }
    }

    fn render_explorer(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let explorer = self.explorer.clone();
        let bench = cx.entity();
        Card::new().width(Width::Sidebar).child(
            TreeTable::new("explorer", "Explorer", &self.explorer, &self.tree_scroll, Columns {
                first: "GDT files".into(),
                rest: vec![("Type".into(), 120.)],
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
        let props = open.props.clone();
        let rows = VirtualList::new("properties", props.len(), &self.props_scroll, move |range, _, _| {
            range
                .filter_map(|i| props.get(i).cloned())
                .map(|(k, v)| {
                    hstack()
                        .gap(Space::S3)
                        .pad_x(Space::S4)
                        .child(vstack().width(Width::FieldMedium).child(text(Text::Body, k)))
                        .child(text(Text::Mono, v))
                        .into_any_element()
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
        let menus = self.menus(cx);
        panel(Surface::Base)
            .fill()
            .child(TitleBar::new().left(menus))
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
