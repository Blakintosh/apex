//! The main window: title bar and menus, the left column (Preview, the asset list, the Filters), the editor card and
//! the status bar. The install is found, its
//! GDTs indexed and its deffiles interpreted on a background task; the window is up and drawn before any of it lands.

use std::collections::HashMap;

use ap_gdt::encoding::GdtEncoding;
use ap_model::record::RecordId;
use titanium::prelude::*;

use crate::commands::{self, Command};
use crate::document::Document;
use crate::editor::{AssetEditor, EditorEvent};
use crate::explorer::Explorer;
use crate::tabs::Tabs;

mod loading;
pub(crate) use loading::plural;
mod opening;
mod persisted;

/// Starts loading the install before the window exists (`main`); see [`loading::start_early`].
pub(crate) fn start_early_load(settings: &ap_files::settings::UiSettings) -> loading::EarlyLoad {
    loading::EarlyLoad(loading::start_early(settings.bo3_root.clone(), settings.stocklib_path.clone(), !settings.preview_off))
}

/// Where finding and loading the install stands.
pub enum Install {
    Loading,
    NotFound,
    Ready,
}

/// The editor tab strip's id, which Show all tabs opens the list of.
const TAB_STRIP: &str = "editor-tabs";

pub struct Workbench {
    /// The document the startup load is filling (loading.rs); `document` is set when the load ends.
    filling: Option<loading::Filling>,
    /// Opens from the Explorer: settled after a burst of steps, or queued during the load (opening.rs).
    pub(crate) opening: opening::Opening,
    pub(crate) install: Install,
    pub(crate) document: Option<Entity<Document>>,
    pub(crate) enc: GdtEncoding,
    pub(crate) explorer: Entity<Explorer>,
    /// The Explorer's pane, drawn as a cached view (explorer/pane.rs).
    pub(crate) explorer_pane: Entity<crate::explorer::pane::ExplorerPane>,
    pub(crate) tree_scroll: UniformListScrollHandle,
    menu_bar: Entity<MenuBarState>,
    pub(crate) tabs: Tabs,
    // ── Asset editor ──
    /// Each open tab's editor, made when it's first opened.
    pub(crate) editors: HashMap<RecordId, Entity<AssetEditor>>,
    /// An xanim's properties panel is on (Ctrl+Shift+B).
    pub(crate) inspector: bool,
    /// The status bar's news or progress; it is empty when there is none (chrome/status.rs).
    pub(crate) status_line: crate::chrome::status::StatusLine,
    pub(crate) _note_clear: Option<Task<()>>,
    /// Where the keyboard was before the first of a chain of overlays opened; it goes back there (AP-SHELL-35).
    pub(crate) focus_return: Option<titanium::actions::FocusHandle>,
    _editor_events: HashMap<RecordId, Subscription>,
    _explorer_opens: Subscription,
    _explorer_acts: Subscription,
    focus: titanium::actions::FocusHandle,
    _load: Option<Task<()>>,
    /// The asset commands' work in flight (dialogs/).
    pub(crate) ops: crate::dialogs::Ops,
    // ── Stock (stock/): the stock library's entity, the reads of open stock tabs ──
    pub(crate) stock_ui: crate::stock::open::StockUi,
    // ── Links (links.rs): asset:// links waiting for the GDTs ──
    pub(crate) links: crate::links::Links,
    // ── Persistence (persist/): saving, the session journal, the watcher, settings ──
    pub(crate) persist: Entity<crate::persist::Persist>,
    _persist: Vec<Subscription>,
    // ── Compare and Stock sounds (overlays.rs): drawn over the editor area ──
    pub(crate) overlays: crate::overlays::Overlays,
    // ── Chrome (chrome/): the window title, the Explorer pane, updates, What's new, Locate… ──
    pub(crate) chrome: crate::chrome::Chrome,
    // ── end Chrome ──
}

impl Workbench {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let explorer = cx.new(|cx| Explorer::new(window, cx));
        let explorer_opens = cx.subscribe_in(&explorer, window, |this: &mut Self, _, open: &crate::explorer::Open, window, cx| {
            this.open_asset(open.id, open.preview, window, cx);
        });
        let explorer_acts = cx.subscribe_in(&explorer, window, |this: &mut Self, _, act: &crate::explorer::Act, window, cx| {
            let aim = crate::dialogs::Aim { ids: act.ids.clone(), gdt: act.gdt };
            // ── Stock (stock/): Use in map and Create local copy from a stock row's menu; a shipped asset refuses edits ──
            if !this.run_stock_aimed(act.command, &act.ids, window, cx) {
                this.run_asset_command(act.command, Some(aim), window, cx);
            }
        });
        let enc = loading::system_encoding();
        let (persist, persist_links) = Self::make_persist(window, cx);
        let chrome = crate::chrome::Chrome::new(window, cx);
        let me = cx.entity();
        let explorer_pane = cx.new(|cx| crate::explorer::pane::ExplorerPane::new(&me, &explorer, cx));
        let mut bench = Workbench {
            explorer_pane,
            chrome,
            persist,
            _persist: persist_links,
            _explorer_opens: explorer_opens,
            _explorer_acts: explorer_acts,
            install: Install::Loading,
            document: None,
            enc,
            explorer,
            tree_scroll: UniformListScrollHandle::new(),
            menu_bar: MenuBarState::new(cx),
            tabs: Tabs::default(),
            editors: HashMap::new(),
            inspector: crate::persist::settings::snapshot(cx).inspector_visible,
            status_line: Default::default(),
            _note_clear: None,
            focus_return: None,
            _editor_events: HashMap::new(),
            focus: cx.focus_handle(),
            _load: None,
            filling: None,
            opening: Default::default(),
            ops: Default::default(),
            stock_ui: Default::default(),
            links: Default::default(),
            overlays: Default::default(),
        };
        bench.links.window = Some(window.window_handle());
        // ── Grouping: the Explorer starts as last time (AP-SET-08) and keeps the choice ──
        let grouping = crate::persist::settings::saved_grouping(cx);
        bench.explorer.update(cx, |e, cx| e.set_grouping(grouping, cx));
        // ── The Explorer's View options (issue #1): as saved, and following every change ──
        let view = crate::persist::settings::saved_view(cx);
        bench.explorer.update(cx, |e, cx| e.set_view(view, cx));
        if let Some(settings) = crate::persist::settings::get(cx) {
            let explorer = bench.explorer.clone();
            let mut previous = crate::persist::settings::snapshot(cx);
            cx.observe(&settings, move |bench, _, cx| {
                let now = crate::persist::settings::snapshot(cx);
                if (previous.disabled_extensions != now.disabled_extensions || previous.recoil_provider != now.recoil_provider)
                    && let Some(document) = &bench.document
                {
                    document.update(cx, |doc, cx| {
                        if previous.disabled_extensions != now.disabled_extensions {
                            doc.extensions = doc.installed_extensions.enabled(&now.disabled_extensions);
                        }
                        cx.notify();
                    });
                }
                previous = now;
                let view = crate::persist::settings::saved_view(cx);
                explorer.update(cx, |e, cx| e.set_view(view, cx));
            })
            .detach(); // detach: lives as long as the window
        }
        cx.observe(&bench.explorer, |_, explorer, cx| crate::persist::settings::keep_grouping(explorer.read(cx).grouping(), cx))
            .detach(); // detach: lives as long as the window
        // ── Chrome: --mock or APEX_FORCE_MOCK=1 starts on sample data (AP-BOOT-07) ──
        if crate::chrome::sample::requested() {
            bench.use_sample_data(cx);
        } else {
            bench.load(cx);
        }
        bench.chrome_started(window, cx);
        // The window losing focus ends a Ctrl+Tab walk too (the C# Deactivated).
        cx.observe_window_activation(window, |this, window, cx| {
            if !window.is_window_active() {
                this.end_tab_walk(cx);
            }
        })
        .detach();
        // ── Preview: the dock follows the active tab (preview/) ──
        crate::preview::Hub::install(&cx.entity(), window, cx);
        bench
    }

    pub(crate) fn open_asset(&mut self, id: RecordId, preview: bool, window: &mut Window, cx: &mut Context<Self>) {
        // The deffiles and the rest of the GDTs are still coming in: the open waits for them, and says so.
        if let Some(filling) = &self.filling {
            let name = filling.document().read(cx).store.record(id).name().to_owned();
            self.opening.queued = Some((id, preview));
            self.set_note(format!("Opening {name} once the GDTs are in").into(), cx);
            return;
        }
        if let Some(document) = self.document.clone() {
            document.update(cx, |d, _| {
                // A shipped asset is never a recent (AP-LIB-12).
                if !d.store.is_stock(id) {
                    let name = d.store.record(id).name().to_owned();
                    d.nav.add_recent(&name);
                }
            });
        }
        self.tabs.open(id, preview);
        self.ensure_editor(id, window, cx);
        self.on_opened_stock(id, cx);
        self.forget_closed();
        cx.notify();
    }

    /// Drops the editors of closed tabs.
    /// Gives the keyboard back after a palette, dialog or overlay closed: to the element that had it before the chain of
    /// overlays began if it is still there, else to the window's keys (AP-SHELL-35).
    pub(crate) fn refocus(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let target = self.focus_return.take();
        let scope = self.focus.clone();
        let Some(target) = target.filter(|t| *t != scope) else {
            scope.focus(window, cx);
            return;
        };
        target.focus(window, cx);
        // A target that has gone from the window can't hold the keyboard: the keys of the window must not be left dead.
        window.defer(cx, move |window, cx| {
            window.defer(cx, move |window, cx| {
                // A dialog opened meanwhile (a palette command opening the next palette) holds the keyboard itself.
                if !scope.contains_focused(window, cx) && !titanium::overlay::is_dialog_open(window, cx) {
                    scope.focus(window, cx);
                }
            });
        });
    }

    /// A command is about to run: when no overlay is open, whatever has the keyboard is where it goes back to once the
    /// overlays close. Overlays opened from overlays leave it be, so a chain restores to where it began.
    fn remember_focus(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if titanium::overlay::is_dialog_open(window, cx) || self.overlays.sounds.is_some() || self.overlays.compare.is_some() {
            return;
        }
        self.focus_return = window.focused(cx);
    }

    /// Compare or Stock sounds covers the editor area (a shortcut from the pop-out preview brings the main
    /// window forward to show it, AP-SHELL-31).
    pub(crate) fn overlay_open(&self) -> bool {
        self.overlays.sounds.is_some() || self.overlays.compare.is_some()
    }

    pub(crate) fn forget_closed(&mut self) {
        let open: Vec<RecordId> = self.tabs.open.iter().map(|t| t.id).collect();
        self.editors.retain(|id, _| open.contains(id));
        self._editor_events.retain(|id, _| open.contains(id));
        self.stock_ui.keep_only(&open);
    }

    // ── Asset editor: one per open tab, its events, the status line ──────────────────────────────────────────────

    fn ensure_editor(&mut self, id: RecordId, window: &mut Window, cx: &mut Context<Self>) {
        if self.editors.contains_key(&id) {
            return;
        }
        let Some(document) = self.document.clone() else { return };
        let inspector = self.inspector;
        let editor = cx.new(|cx| AssetEditor::new(document, id, inspector, window, cx));
        let events = cx.subscribe_in(&editor, window, |this: &mut Self, source, event: &EditorEvent, window, cx| match event {
            EditorEvent::Edited => {
                this.tabs.pin_active();
                cx.notify();
            }
            // An undo or redo put assets back or took them away: tabs and the Explorer follow.
            EditorEvent::Restructured => this.follow_store(cx),
            EditorEvent::Status(text) => this.set_note(text.clone(), cx),
            EditorEvent::Open(id) => {
                // Following a reference says where it came from (AP-EDT-35).
                let from = source.read(cx).asset_name();
                if let Some(doc) = &this.document && let Some(hub) = crate::preview::hub(cx) {
                    let store = &doc.read(cx).store;
                    if store.record(*id).type_name().eq_ignore_ascii_case("xanim") {
                        let origin = store.record(source.read(cx).id);
                        let opener = ap_model::store::is_weapon_type(origin.type_name()).then(|| origin.name().to_owned());
                        hub.update(cx, |h, cx| h.set_anim_opener(*id, opener, cx));
                    }
                }
                this.open_asset(*id, true, window, cx);
                if let Some(opened) = this.editors.get(id)
                    && opened.read(cx).asset_name() != from
                {
                    opened.update(cx, |e, cx| e.set_opened_from(Some(from), cx));
                }
            }
            EditorEvent::Run(command) => this.run(*command, window, cx),
            EditorEvent::OpenStock(target) => this.open_use(target, window, cx),
        });
        self.editors.insert(id, editor);
        self._editor_events.insert(id, events);
    }

    pub(crate) fn active_editor(&self) -> Option<Entity<AssetEditor>> {
        self.tabs.active_id().and_then(|id| self.editors.get(&id)).cloned()
    }

    /// A line for the status bar that clears itself after 6 s (AP-SHELL-10).
    pub(crate) fn set_note(&mut self, text: SharedString, cx: &mut Context<Self>) {
        let timer = self.status_line.news(text);
        self.apply_status_timer(timer, cx);
    }

    /// A line for work still running ("Saving…"): it stays until the next line replaces it (AP-SHELL-10).
    pub(crate) fn set_progress(&mut self, text: SharedString, cx: &mut Context<Self>) {
        let timer = self.status_line.progress(text);
        self.apply_status_timer(timer, cx);
    }

    /// An error banner went up: a progress line it makes untrue goes (AP-SHELL-10).
    pub(crate) fn clear_progress(&mut self, cx: &mut Context<Self>) {
        let timer = self.status_line.clear_progress();
        self.apply_status_timer(timer, cx);
    }

    fn apply_status_timer(&mut self, timer: crate::chrome::status::Timer, cx: &mut Context<Self>) {
        use crate::chrome::status::{NEWS_SECONDS, Timer};
        match timer {
            Timer::Keep => {}
            Timer::Stop => self._note_clear = None,
            Timer::Start => {
                self._note_clear = Some(cx.spawn(async move |this, cx| {
                    cx.background_executor().timer(std::time::Duration::from_secs(NEWS_SECONDS)).await;
                    this.update(cx, |this, cx| {
                        this.status_line.expire();
                        cx.notify();
                    })
                    .ok();
                }));
            }
        }
        cx.notify();
    }

    /// The editor's commands go to the active tab's editor; Ctrl+Shift+B shows or hides the properties panel of every
    /// xanim tab.
    fn run_in_editor(&mut self, command: Command, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if command == Command::ToggleInspector {
            // From the Preview layout the panel comes back with the editing layout (AP-SHELL-25, AP-CMD-36).
            if crate::preview::maximized(cx) {
                crate::preview::leave_maximized(cx);
                self.inspector = true;
            } else {
                self.inspector = !self.inspector;
            }
            let shown = self.inspector;
            for editor in self.editors.values() {
                editor.update(cx, |e, cx| e.set_panel(shown, cx));
            }
            return true;
        }
        let editor_command = matches!(
            command,
            Command::Undo
                | Command::Redo
                | Command::FilterProperties
                | Command::ShowAllProperties
                | Command::ShowSetProperties
                | Command::ShowChangedProperties
                | Command::ShowProblemProperties
                | Command::ShowOverrides
                | Command::AddProperty
                | Command::UndoAllChanges
                | Command::GoToParent
                | Command::GoToReference
                | Command::CopyName
        );
        if !editor_command {
            return false;
        }
        if let Some(editor) = self.active_editor() {
            editor.update(cx, |e, cx| e.run(command, window, cx));
        }
        true
    }
    // ── end Asset editor ──

    /// Ctrl released, or the window lost focus: a Ctrl+Tab walk ends where it landed (pins a preview tab, records Back).
    pub(crate) fn end_tab_walk(&mut self, cx: &mut Context<Self>) {
        self.tabs.end_cycle();
        cx.notify();
    }

    /// Runs a command from a key, a menu or the palette. A failure inside it is reported and Apex keeps running
    /// (AP-BOOT-09, AP-BOOT-13).
    pub fn run(&mut self, command: Command, window: &mut Window, cx: &mut Context<Self>) {
        crate::chrome::crash::note_command(command.info().name);
        self.remember_focus(window, cx);
        if let Err(failure) = crate::chrome::crash::guarded(|| self.run_command(command, window, cx)) {
            self.command_failed(command, &failure, cx);
        }
    }

    /// Runs a command from its key if it applies now; false when it doesn't, so the key goes on to whatever has the
    /// keyboard. Ctrl+Tab and Ctrl+Shift+Tab are swallowed either way: Ctrl+Tab never moves focus instead (AP-CMD-04).
    pub(crate) fn run_key(&mut self, command: Command, window: &mut Window, cx: &mut Context<Self>) -> bool {
        use crate::dialogs::{KeyAction, always_runs, key_action};
        // A dialog holds the keyboard: Ctrl+W must not close the tab being deleted (AP-SHELL-34).
        if !crate::overlays::shortcuts_live(titanium::overlay::is_dialog_open(window, cx)) {
            return false;
        }
        let available = always_runs(command) || crate::dialogs::available(self, command, cx);
        match key_action(command, available) {
            KeyAction::Run => {
                self.run(command, window, cx);
                true
            }
            KeyAction::Swallow => true,
            KeyAction::PassThrough => false,
        }
    }

    /// After the palette opened `id`: the keyboard goes to its editor's first field (AP-PAL-11). Deferred twice, so the
    /// editor made in the same frame has drawn its fields.
    pub(crate) fn focus_editor(&mut self, id: RecordId, window: &mut Window, cx: &mut Context<Self>) {
        let Some(editor) = self.editors.get(&id).cloned() else { return };
        window.defer(cx, move |window, cx| {
            window.defer(cx, move |window, cx| editor.update(cx, |e, cx| e.focus_first_field(window, cx)));
        });
    }

    /// The asset Back or Forward would go to, by name (AP-EDT-07).
    pub(crate) fn history_target_name(&self, command: Command, cx: &App) -> Option<String> {
        let target = match command {
            Command::Back => self.tabs.back_target(),
            Command::Forward => self.tabs.forward_target(),
            _ => None,
        }?;
        let doc = self.document.as_ref()?.read(cx);
        Some(doc.store.record(target).name().to_owned())
    }

    fn run_command(&mut self, command: Command, window: &mut Window, cx: &mut Context<Self>) {
        if self.persist.update(cx, |p, cx| p.run(command, window, cx)) {
            return;
        }
        // ── Table and compare take Undo and Redo while open (overlays.rs) ──
        if self.run_in_overlay(command, window, cx) {
            cx.notify();
            return;
        }
        // ── Preview: pop out, maximize, frame, the anim transport (preview/) ──
        if crate::preview::run(command, window, cx) {
            cx.notify();
            return;
        }
        // ── Stock (stock/): Use in map, Create local copy, Components, Stock sounds ──
        if self.run_stock_command(command, window, cx) {
            cx.notify();
            return;
        }
        // ── Explorer (explorer/view.rs): the search menu, Show changed assets, Show assets with problems, Clear all filters ──
        if self.run_explorer_command(command, window, cx) {
            cx.notify();
            return;
        }
        if self.run_asset_command(command, None, window, cx) {
            cx.notify();
            return;
        }
        // ── Chrome (chrome/): Show Explorer, F6, updates, What's new, About ──
        if self.run_chrome(command, window, cx) {
            return;
        }
        // ── end Chrome ──
        if self.run_in_editor(command, window, cx) {
            cx.notify();
            return;
        }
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
            Command::ShowAllTabs => titanium::tabs::show_all(TAB_STRIP, window, cx),
            Command::NextTab => self.tabs.cycle(true),
            Command::PreviousTab => self.tabs.cycle(false),
            Command::Back | Command::Forward => {
                let live: std::collections::HashSet<RecordId> = match &self.document {
                    Some(d) => d.read(cx).store.records().map(|(id, _)| id).collect(),
                    None => Default::default(),
                };
                let exists = |id: RecordId| live.contains(&id);
                let landed = if command == Command::Back { self.tabs.back(exists) } else { self.tabs.forward(exists) };
                if let Some(id) = landed {
                    self.ensure_editor(id, window, cx);
                }
            }
            // ── Text size (issue #1): the whole UI zoomed (chrome/text_size.rs) ──
            Command::TextBigger => crate::chrome::text_size::set(crate::chrome::text_size::step(crate::chrome::text_size::current(cx), true), cx),
            Command::TextSmaller => crate::chrome::text_size::set(crate::chrome::text_size::step(crate::chrome::text_size::current(cx), false), cx),
            Command::TextDefault => crate::chrome::text_size::set(100, cx),
            Command::ThemeGraphite => Theme::set(ThemeId::Graphite, cx),
            Command::ThemeSlate => Theme::set(ThemeId::Slate, cx),
            Command::ThemeMidnight => Theme::set(ThemeId::Midnight, cx),
            Command::ThemeTreyarch => Theme::set(ThemeId::Treyarch, cx),
            Command::ThemeTreyarchLight => Theme::set(ThemeId::TreyarchLight, cx),
            Command::ThemeLight => Theme::set(ThemeId::Light, cx),
            Command::ThemeSystem => {
                Theme::set(if titanium::theme::system_is_dark(cx) { ThemeId::Graphite } else { ThemeId::Light }, cx);
            }
            Command::About => titanium::overlay::message(window, cx, "Apex", "The Black Ops III asset editor, in Rust."),
            Command::Settings => self.open_settings(window, cx),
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

    /// Closes the title bar's open menu (a newer update was found: its lines are stale, AP-UPD-10).
    pub(crate) fn close_menu(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.menu_bar.update(cx, |m, cx| m.close(window, cx));
    }


    /// A menu row for `command`: greyed with the reason when it can't run now, checked when a toggle is on (AP-CMD-05,
    /// AP-CMD-06).
    fn menu_item(&self, command: Command, bench: &Entity<Self>, cx: &App) -> MenuEntry {
        let bench = bench.clone();
        let run = move |c: Command, window: &mut Window, cx: &mut App| bench.update(cx, |b, cx| b.run(c, window, cx));
        // Back and Forward say where they go, as the C# tooltips do (AP-EDT-07); the preview's two toggles say what
        // they will do while on: "Restore preview", "Dock preview" (AP-SHELL-07).
        let on_name = crate::preview::checked(command, cx).filter(|on| *on).and_then(|_| command.info().on_name);
        let mut entry = match (self.history_target_name(command, cx), on_name) {
            (Some(name), _) => commands::item_named(command, format!("{} to {name}", command.info().name), run),
            (None, Some(name)) => commands::item_named(command, name, run),
            (None, None) => commands::item(command, run),
        };
        if let Some(reason) = crate::dialogs::reason(self, command, cx) {
            entry = entry.disabled(Some(reason));
        }
        if let Some(on) = crate::dialogs::checked(self, command, cx).or_else(|| crate::preview::checked(command, cx)) {
            entry = entry.checked(on);
        }
        entry
    }

    fn menus(&self, cx: &mut Context<Self>) -> MenuBar {
        let bench = cx.entity();
        let item = |c: Command| self.menu_item(c, &bench, cx);
        // The themes are a radio group: the saved choice shows a dot (AP-WIN-03).
        let themes = [Command::ThemeSystem, Command::ThemeGraphite, Command::ThemeSlate, Command::ThemeMidnight, Command::ThemeTreyarch, Command::ThemeTreyarchLight, Command::ThemeLight]
            .map(|c| item(c).radio(crate::chrome::theme_checked(c, cx).unwrap_or(false)))
            .to_vec();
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
                item(Command::ToggleInspector),
                item(Command::ShowPreview),
                item(Command::MaximizePreview),
                item(Command::PreviewWindow),
                // The preview's rendering options (new in the port): the output, the sky's blur, the lighting...
                MenuEntry::submenu("Preview rendering", crate::preview::rendering::menu(cx)),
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
                MenuEntry::submenu("Text size", {
                    let mut sizes = text_sizes(cx);
                    sizes.extend([item(Command::TextBigger), item(Command::TextSmaller), item(Command::TextDefault)]);
                    sizes
                }),
            ])
            .menu("Asset", self.asset_menu(&bench, cx))
            .menu("Tools", self.tools_menu(&bench, cx))
            .menu("Help", vec![self.chrome_updates_menu(cx), item(Command::WhatsNew), item(Command::About)])
    }

    fn asset_menu(&self, bench: &Entity<Self>, cx: &App) -> Vec<MenuEntry> {
        let item = |c: Command| self.menu_item(c, bench, cx);
        let mut items = vec![
            item(Command::Compare),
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
        ];
        if crate::stock::Stock::present(cx) {
            items.push(item(Command::UseInMap));
            items.push(item(Command::CreateLocalCopy));
        }
        items.extend([
            item(Command::GoToReference),
            item(Command::Pin),
            item(Command::Reveal),
            item(Command::CopyName),
        ]);
        items
    }

    fn tools_menu(&self, bench: &Entity<Self>, cx: &App) -> Vec<MenuEntry> {
        let item = |c: Command| self.menu_item(c, bench, cx);
        let mut items = Vec::new();
        if crate::stock::Stock::present(cx) {
            items.push(item(Command::Components));
            items.push(item(Command::StockSounds));
        }
        items.extend([
            item(Command::SyncWithRadiant).checked(self.persist.read(cx).radiant_enabled(cx)),
            item(Command::Settings),
            MenuEntry::Separator,
            item(Command::CheckForUpdates),
        ]);
        items
    }

    /// What the status bar says while there is no news: that the GDTs are loading, or that there is no install.
    /// Once the install is in it says nothing; the count at its right end says how much there is.
    pub(crate) fn status(&self) -> String {
        match &self.install {
            Install::Loading => "Loading GDTs…".into(),
            Install::NotFound => "No Black Ops III install found".into(),
            Install::Ready => String::new(),
        }
    }

    // The asset list and the Filters are drawn in explorer/view.rs (`render_explorer`).

    /// The active tab's editor (editor/), or what to do first.
    fn render_editor(&self, _window: &Window, cx: &mut Context<Self>) -> AnyElement {
        // ── Compare and Stock sounds cover the editor area (overlays.rs) ──
        if let Some(overlay) = self.overlays.element() {
            return overlay;
        }
        if let Some(editor) = self.active_editor() {
            return vstack().grow().child(editor).into_any_element();
        }
        // ── Chrome: the start page, or the no-install card (start.rs), in the editor's room ──
        crate::start::view(self, cx)
    }
}

impl Workbench {
    fn render_tabs(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let document = self.document.as_ref()?.read(cx);
        if self.tabs.open.is_empty() {
            return None;
        }
        let bench = cx.entity();
        let tabs = self
            .tabs
            .open
            .iter()
            .enumerate()
            .map(|(i, t)| {
                let rec = document.store.record(t.id);
                let mut tab = Tab::new(rec.name().to_string())
                    .glyph(crate::explorer::glyph_of(rec.type_name()))
                    .problems(document.problem_counts.get(&t.id).copied().unwrap_or(0))
                    .menu(crate::chrome::tab_menu(i, &bench))
                    .preview(t.preview && !rec.is_stock())
                    .stock(rec.is_stock())
                    .changed(document.store.change_count(t.id) > 0);
                if let Some(kind) = crate::explorer::kind_of(rec.type_name()) {
                    tab = tab.kind(kind);
                }
                // The type's vector icon where it has one, else its 2-char micro-code tile, else its glyph.
                if let Some(icon) = crate::explorer::icon_of(rec.type_name()) {
                    tab = tab.icon(icon);
                } else if let Some(code) = crate::explorer::code_of(rec.type_name()) {
                    tab = tab.code(code);
                }
                tab
            })
            .collect();
        let bench = cx.entity();
        Some(
            // The top row's height less its hairline: the tabs are cells of the row, top to bottom.
            TabStrip::new(TAB_STRIP, "Open assets", tabs, self.tabs.active.unwrap_or(0)).height(crate::chrome::layout::TOP_ROW - 1.).on_event(
                move |event, _, cx| {
                    bench.update(cx, |b, cx| {
                        match event {
                            TabEvent::Select(i) => b.tabs.select(i),
                            TabEvent::Close(i) => b.tabs.close(i),
                            // A double-click keeps a preview tab open, as VS Code does.
                            TabEvent::Keep(i) => {
                                b.tabs.select(i);
                                b.tabs.pin_active();
                            }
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
    /// A frame that fails is caught: the window shows a plain line, the banner says what stopped, and the next event
    /// draws again (AP-BOOT-09, AP-BOOT-13).
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        match crate::chrome::crash::guarded(|| self.render_window(window, cx).into_any_element()) {
            Ok(frame) => {
                self.chrome.render_failed = None;
                frame
            }
            Err(failure) => self.render_failed(failure, cx),
        }
    }
}

impl Workbench {
    fn render_window(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // Window keys need focus somewhere in the window: at startup, and after a dialog or menu closes leaving
        // nothing focused, take it back so Ctrl+S, Ctrl+P and the rest keep working (as Blackbird does).
        if window.focused(cx).is_none() && !titanium::overlay::is_dialog_open(window, cx) {
            let focus = self.focus.clone();
            window.defer(cx, move |window, cx| {
                if window.focused(cx).is_none() {
                    focus.focus(window, cx);
                }
            });
        }
        let bench = cx.entity();
        let scope = commands::route(key_scope("Workbench", &self.focus), move |c, window, cx| {
            // A command that doesn't apply now lets its key through to whatever has the keyboard (AP-CMD-04).
            if !bench.update(cx, |b, cx| b.run_key(c, window, cx)) {
                cx.propagate();
            }
        });
        // Esc with the keyboard in the window unwinds one layer, in 0.4.4's order (AP-DOCK-10).
        let layers = cx.entity();
        let scope = scope.on_action(move |_: &crate::overlays::DismissLayer, window, cx| {
            if !layers.update(cx, |b, cx| b.dismiss_top_layer(window, cx)) {
                cx.propagate();
            }
        });
        // Letting go of Ctrl ends a Ctrl+Tab walk (AP-EDT; the C# MainWindow.OnKeyUp / OnKeyDown).
        let walker = cx.entity();
        let key_walker = walker.clone();
        let scope = scope.on_modifiers_changed(move |event, _, cx| {
            if !event.modifiers.control {
                walker.update(cx, |b, cx| b.end_tab_walk(cx));
            }
        });
        // So does any key struck without Ctrl (the C# OnKeyDown).
        let scope = scope.on_key_down(move |event, _, cx| {
            if !event.keystroke.modifiers.control {
                key_walker.update(cx, |b, cx| b.end_tab_walk(cx));
            }
        });
        // The mouse's back and forward buttons walk the history (AP-WIN-18).
        let nav = cx.entity();
        let scope = scope.on_navigate(move |forward, window, cx| {
            // Not over a dialog, the palette or a full-card overlay (AP-SHELL-29, AP-EDT-06).
            if titanium::overlay::is_dialog_open(window, cx) || nav.read(cx).overlays.any_open() {
                return;
            }
            nav.update(cx, |b, cx| b.run(if forward { Command::Forward } else { Command::Back }, window, cx));
        });
        let tabs = self.render_tabs(cx);
        self.sync_window_title(window, cx);
        // The unfiltered tree opens the GDT of the asset that is open (explorer/).
        self.explorer.read(cx).active.set(self.tabs.active_id());
        // ── Chrome: the left column (Preview, the asset list, the Filters) and the card with its 36 px top row over
        // the editor (no permanent footer; transient news floats as a toast over the editor's bottom-right corner) ──
        let sidebar = self.chrome_left(window, cx);
        let top_row = self.chrome_top_row(tabs, cx);
        // Banners and transient status toasts float over the foot of the editor, never over the top row (AP-SHELL-12).
        let card = Card::new().holed().grow().child(top_row).child(
            titanium::shell::BannerHost::new(vstack().grow().child(self.render_editor(window, cx)))
                .banners(crate::persist::Persist::render_alerts(&self.persist, cx))
                .toast(self.chrome_status_toast()),
        );
        scope.child(
            // A hole window: its backdrop paints the base surface around the 3D preview (preview/).
            vstack()
                .fill()
                // The search box is centred on the window; the bar keeps it out of the drag region, so a click on it
                // is never taken for a window drag.
                .child(
                    TitleBar::new()
                        .caption(crate::chrome::layout::TITLE_BAR)
                        .left(self.menus(cx))
                        .center(self.chrome_title_search(cx))
                        .right(self.chrome_title_right(cx)),
                )
                .child(titanium::workspace::WorkArea::new(sidebar, card)),
        )
    }
}

/// View › Text size (issue #1): the sizes as a radio group; the menu adds the keys that step through them.
fn text_sizes(cx: &App) -> Vec<MenuEntry> {
    let now = crate::chrome::text_size::current(cx);
    let mut entries: Vec<MenuEntry> = crate::chrome::text_size::STEPS
        .iter()
        .map(|&p| MenuEntry::item(format!("{p}%"), move |_, cx| crate::chrome::text_size::set(p, cx)).radio(p == now))
        .collect();
    entries.push(MenuEntry::Separator);
    entries
}
