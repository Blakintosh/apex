//! The app's chrome around the editor (AP-BOOT, AP-SHELL, AP-UPD, AP-THEME, AP-WIN): the window title, the left
//! column (the Preview over the asset list over the Filters, its splitter and saved width, F6), the status bar, the theme following Windows live, the update chip and What's
//! new, About, the regional-format banner, Locate…, and a command that fails being reported instead of ending Apex.
//!
//! One [`Chrome`] struct held by the workbench; its behaviour is `impl Workbench` here so the workbench file stays
//! small. The start page is `start.rs`; the updater is `updates.rs`.

pub mod crash;
mod items;
pub mod layout;
pub mod panes;
pub mod regional;
pub mod sample;
pub mod status;
pub mod text_size;
pub mod theme;
mod updates_view;

use std::sync::Arc;

use titanium::actions::gpui::AnyWindowHandle;
use titanium::notes::RowSplitter;
use titanium::prelude::*;
use updates::AppUpdateIo;

use crate::commands::Command;
use crate::persist::AlertAction;
use crate::persist::settings;
use crate::updates::{APP_VERSION, Updates, UpdatesEvent};
use crate::workbench::{Install, Workbench};

use panes::Pane;

/// The chrome's state, held by the workbench.
pub struct Chrome {
    pub(crate) updates: Entity<Updates>,
    /// The left column's saved width; what is drawn is fitted to the window (AP-SHELL-24).
    pub(crate) explorer_width: f64,
    /// Locate…'s last refusal, in the card's words (AP-SHELL-22), and whether one is being checked.
    pub(crate) locate_error: Option<SharedString>,
    pub(crate) locating: bool,
    /// The no-install card has given Locate… the keyboard once (AP-SHELL-21); not again on every draw.
    pub(crate) locate_focused: std::cell::Cell<bool>,
    /// The start page is showing sample data instead of an install (AP-BOOT-07).
    pub(crate) sample: bool,
    /// The window title last set.
    title: String,
    /// The pane F6 last moved to.
    pane: Option<Pane>,
    /// Locate… found an install: the Explorer's search takes the keyboard once it has loaded (AP-SHELL-22).
    focus_search: bool,
    locate_task: Option<Task<()>>,
    /// The panic's message when the last frame failed to draw: told once, not again for every frame that fails the
    /// same way (AP-BOOT-13).
    pub(crate) render_failed: Option<String>,
    window: AnyWindowHandle,
    _subs: Vec<Subscription>,
}

impl Chrome {
    /// The main window (the pop-out preview is owned by it, AP-SHELL-31).
    pub(crate) fn window(&self) -> AnyWindowHandle {
        self.window
    }
}

/// The asset list and the Filters are showing: not tucked away by the Preview layout.
pub(crate) fn list_shown(cx: &App) -> bool {
    !crate::preview::maximized(cx)
}

/// The widths for a window `window` wide now (AP-SHELL-24, -25): the saved ones, fitted. Never saved.
pub(crate) fn fit_now(window: f32, right_shown: bool, cx: &App) -> layout::Fit {
    let saved = settings::snapshot(cx);
    layout::fit(&layout::Inputs {
        window,
        left_saved: saved.explorer_width,
        right_shown,
        right_saved: saved.right_column_width,
        preview_layout: crate::preview::maximized(cx),
    })
}

/// Whether an xanim's properties fit beside its notetracks in a window `window` wide (`layout::anim_alongside`): the
/// editor's room is what the saved left column leaves it, never more by narrowing that column.
pub(crate) fn anim_alongside(window: f32, cx: &App) -> bool {
    let room = fit_now(window, false, cx).editor;
    layout::anim_alongside(room, settings::snapshot(cx).right_column_width)
}

/// The logs folder: `APEX_LOG_DIR`, else beside the machine-local files (AP-BOOT-23).
pub fn log_dir() -> std::path::PathBuf {
    let over = std::env::var_os(ap_files::crash::LOG_DIR_VARIABLE).filter(|v| !v.is_empty()).map(std::path::PathBuf::from);
    ap_files::crash::log_dir(&ap_files::settings::DataEnv::from_system(), over, &std::env::temp_dir())
}

/// Whether this is a development or test run: it has its own data folder, so it never reaches the real update feed
/// by itself (AP-UPD-02).
fn test_run() -> bool {
    [ap_files::settings::DATA_DIR_VARIABLE, ap_files::settings::SETTINGS_DIR_VARIABLE]
        .iter()
        .any(|v| std::env::var_os(v).is_some_and(|d| !d.is_empty()))
}

/// The updater's IO, made once: `main` finishes a previous update with it before anything else (AP-BOOT-06).
static IO: std::sync::OnceLock<Arc<AppUpdateIo>> = std::sync::OnceLock::new();

fn updater_io() -> Arc<AppUpdateIo> {
    IO.get_or_init(|| Arc::new(AppUpdateIo::new(crate::updates::config(&log_dir())))).clone()
}

/// First thing in `main`, before any other thread exists: takes `GSCODE_UPDATE_PARENT` out of the environment (so the
/// tools Apex starts don't inherit it), waits for the version that relaunched this one to exit, and removes the
/// `.old` files it left (AP-BOOT-06).
pub fn boot_updates() {
    let parent = updates::platform::take_parent();
    updater_io().finish_previous_update(parent.as_deref());
}

impl Chrome {
    pub fn new(window: &mut Window, cx: &mut Context<Workbench>) -> Self {
        let saved = settings::snapshot(cx);
        let updates = cx.new(|_| Updates::new(updater_io()));
        let observed = cx.observe(&updates, |_, _, cx| cx.notify());
        let events = cx.subscribe_in(&updates, window, |this: &mut Workbench, _, event: &UpdatesEvent, window, cx| match event {
            UpdatesEvent::Status(text) => this.set_note(text.clone(), cx),
            // Install now: the window closes through the same path as any close, and Apex relaunches at exit.
            UpdatesEvent::Restart => window.remove_window(),
            UpdatesEvent::Notes => this.whats_new_arrived(window, cx),
            UpdatesEvent::Found => this.close_menu(window, cx),
        });
        // Match Windows follows the system live (AP-THEME-01).
        let appearance = cx.observe_window_appearance(window, |this: &mut Workbench, window, cx| this.follow_system_theme(window, cx));
        let subs = vec![observed, events, appearance];
        // Install on close, or the new version after Install now (AP-UPD-16, AP-UPD-17): the last step of `exit.rs`.
        Chrome {
            updates,
            explorer_width: saved.explorer_width,
            locate_error: None,
            locating: false,
            locate_focused: std::cell::Cell::new(false),
            sample: false,
            title: String::new(),
            pane: None,
            focus_search: false,
            locate_task: None,
            render_failed: None,
            window: window.window_handle(),
            _subs: subs,
        }
    }
}

/// What runs after the first frame (AP-BOOT-15).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FirstPost {
    UpdateCheck,
    WhatsNew,
    DecimalComma,
}

/// The posts due after the first frame, in 0.4.4's order. What's new follows `ShowWhatsNewIfUpdated`: not for a
/// development build (`0.0.0…`), not when this version's has been seen, not when the install is known to be missing, and
/// it doesn't wait for the install to load. A test run shows none.
pub fn first_frame_posts(test_run: bool, version: &str, seen: Option<&str>, install_missing: bool, decimal_comma: bool) -> Vec<FirstPost> {
    let mut posts = vec![FirstPost::UpdateCheck];
    if !test_run && !install_missing && updates::whats_new_due(version, seen) {
        posts.push(FirstPost::WhatsNew);
    }
    if decimal_comma {
        posts.push(FirstPost::DecimalComma);
    }
    posts
}

/// What About says under a development build's note.
const DEV_BUILD_TIP: &str = "This is a development build. It keeps its settings, session and backups apart from the installed Apex.";

/// The title bar's search box: its faint words, which are also its accessible name (AP-PAL-02).
pub const TITLE_SEARCH_LABEL: &str = "Search assets or commands…";

/// What "Mock data" means, on hover (AP-SHELL-09).
pub const MOCK_DATA_TIP: &str = "Generated sample assets, not a Black Ops III install";

/// "Apex", "<asset> — Apex", or "● <asset> — Apex" while that asset has unsaved changes (AP-SHELL-02).
pub fn window_title(asset: Option<&str>, changed: bool) -> String {
    match asset {
        None => "Apex".to_owned(),
        Some(name) if changed => format!("● {name} — Apex"),
        Some(name) => format!("{name} — Apex"),
    }
}

/// Whether `command`'s theme is the saved choice (a radio group): an unknown choice counts as Match Windows.
pub fn theme_checked(command: Command, cx: &App) -> Option<bool> {
    let name = settings::theme_name(command)?;
    let saved = settings::snapshot(cx);
    let choice = if theme::is_named(&saved.theme) { saved.theme.as_str() } else { "System" };
    Some(choice == name)
}

/// A tab's right-click, Menu-key and Shift+F10 items. They act on that tab, not the active one (AP-WIN-07).
pub fn tab_menu(index: usize, bench: &Entity<Workbench>) -> Vec<MenuEntry> {
    let on = |command: Command| {
        let bench = bench.clone();
        crate::commands::item(command, move |c, window, cx| bench.update(cx, |b, cx| b.run_on_tab(index, c, window, cx)))
    };
    vec![on(Command::CloseTab), on(Command::CloseOtherTabs), MenuEntry::Separator, on(Command::Reveal)]
}

/// What a banner's button does outside the persistence code.
pub fn run_alert(action: AlertAction, cx: &mut App) {
    match action {
        AlertAction::OpenRegionSettings => {
            winx::locale::open_region_settings();
        }
        AlertAction::ShowLog => {
            let log = crash::last_log().unwrap_or_else(log_dir);
            cx.reveal_path(&log);
        }
        AlertAction::RetrySave | AlertAction::Review => {}
    }
}

impl Workbench {
    // ── Commands ─────────────────────────────────────────────────────────────────────────────────────────────────

    /// Runs the commands the chrome owns; true when it did.
    pub(crate) fn run_chrome(&mut self, command: Command, window: &mut Window, cx: &mut Context<Self>) -> bool {
        match command {
            Command::NextPane => self.cycle_pane(true, window, cx),
            Command::PreviousPane => self.cycle_pane(false, window, cx),
            Command::CheckForUpdates => {
                let updates = self.chrome.updates.clone();
                updates.update(cx, |u, cx| u.check_now(true, cx));
            }
            Command::WhatsNew => self.show_whats_new(window, cx),
            Command::About => self.show_about(window, cx),
            // Saved as System by the persistence code; applied here from the window's own appearance.
            Command::ThemeSystem => self.follow_system_theme(window, cx),
            // Alt+F4 and File > Exit close the way the caption's ✕ does: the journal flushed, the confirms asked (AP-WIN-16).
            Command::Exit => {
                if self.persist.update(cx, |p, cx| p.may_close(window, cx)) {
                    window.remove_window();
                }
            }
            _ => return false,
        }
        cx.notify();
        true
    }

    /// A command from a tab's own menu, aimed at that tab.
    fn run_on_tab(&mut self, index: usize, command: Command, window: &mut Window, cx: &mut Context<Self>) {
        match command {
            Command::CloseTab => self.tabs.close(index),
            Command::CloseOtherTabs => self.tabs.close_others(index),
            _ => {
                self.tabs.select(index);
                self.run(command, window, cx);
            }
        }
        self.forget_closed();
        cx.notify();
    }

    /// After a recovered failure: the status line says so, and a banner names the command, with the log a click
    /// away (AP-BOOT-13).
    pub(crate) fn command_failed(&mut self, _command: Command, failure: &crash::Failure, cx: &mut Context<Self>) {
        self.report_recovered(failure, cx);
    }

    /// A recovered failure anywhere on the UI thread: the status line says so and a banner names what stopped (the
    /// command that ran in the last two seconds, else the part of the window the stack came from), with the log a
    /// click away (AP-BOOT-13).
    pub(crate) fn report_recovered(&mut self, failure: &crash::Failure, cx: &mut Context<Self>) {
        self.set_note("That didn't work".into(), cx);
        self.persist.update(cx, |p, cx| p.recovered(failure, cx));
    }

    /// Runs UI-thread work (a posted continuation, a deferred callback, a link, a load arriving): a panic Apex can
    /// recover from is reported and Apex keeps running (AP-BOOT-09).
    pub(crate) fn guard(&mut self, cx: &mut Context<Self>, work: impl FnOnce(&mut Self, &mut Context<Self>)) {
        if let Err(failure) = crash::guarded(|| work(self, cx)) {
            self.report_recovered(&failure, cx);
        }
    }

    /// A frame that failed to draw: a plain line in its place, and one banner (not one for every frame that fails the
    /// same way, which would draw again for ever).
    pub(crate) fn render_failed(&mut self, failure: crash::Failure, cx: &mut Context<Self>) -> AnyElement {
        if self.chrome.render_failed.as_deref() != Some(failure.message.as_str()) {
            self.chrome.render_failed = Some(failure.message.clone());
            let bench = cx.entity();
            cx.defer(move |cx| bench.update(cx, |b, cx| b.report_recovered(&failure, cx)));
        }
        vstack()
            .pad(Space::S4)
            .child(text(Text::Body, "Something went wrong drawing this window. Apex is still running: try the action again, or restart if it keeps happening."))
            .into_any_element()
    }

    // ── Panes (AP-SHELL-23, AP-SHELL-24, AP-WIN-17) ──────────────────────────────────────────────────────────────

    /// The keyboard is in the asset list.
    fn list_has_focus(&self, window: &Window, cx: &App) -> bool {
        tree_has_focus("explorer", window, cx)
    }

    /// The keyboard is in one of the Filters' boxes.
    fn filters_have_focus(&self, window: &Window, cx: &App) -> bool {
        self.explorer.read(cx).filters_focused(window, cx)
    }

    /// Moves the keyboard to the asset list.
    fn focus_list(&self, window: &mut Window, cx: &mut Context<Self>) {
        focus_tree("explorer", window, cx);
    }

    /// Moves the keyboard to the Filters' Name box (↓ goes on into the list).
    pub(crate) fn focus_explorer(&self, window: &mut Window, cx: &mut Context<Self>) {
        let input = self.explorer.read(cx).input.clone();
        input.update(cx, |i, cx| i.focus(window, cx));
    }

    /// What the card holds on the editor's right (AP-SHELL-26): an xanim's properties panel, or nothing.
    pub(crate) fn right_contents(&self, window: &Window, cx: &App) -> layout::Right {
        let width = f32::from(window.bounds().size.width);
        self.active_editor().map_or(layout::Right::Hidden, |editor| editor.read(cx).right_contents(width, cx))
    }

    /// The widths now: the saved ones fitted to this window (AP-SHELL-24).
    pub(crate) fn fit(&self, window: &Window, cx: &App) -> layout::Fit {
        fit_now(f32::from(window.bounds().size.width), self.right_contents(window, cx) != layout::Right::Hidden, cx)
    }

    /// The left column, as APE lays its own out (AP-SHELL-23, -27): the Preview at the top at its saved height, a
    /// splitter, then the asset list over the Filters. Every row is there from the first frame at the size it keeps:
    /// the Preview's height is the saved one (else 16:9 of the column) and the Filters' is fixed, so nothing that
    /// loads later moves another pane. An xanim's tab keeps the same row: its editor's notetracks drive the preview here.
    /// While the preview is off the row folds to its header strip and the list takes the room. In the Preview layout
    /// the column is all preview.
    pub(crate) fn chrome_left(&self, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        use crate::preview::Docked;
        let fit = self.fit(window, cx);
        let size = window.bounds().size;
        let (window_width, window_height) = (f32::from(size.width), f32::from(size.height));
        crate::preview::note_layout(fit.sidebar, (window_width, window_height), cx);
        let cell = crate::preview::column_cell(cx);
        // The column as last drawn; on the first frame, what the title bar and the status bar leave of the window.
        let column = cell.as_ref().map(|c| c.get().1).filter(|h| *h > 0.0).unwrap_or(window_height - layout::TITLE_BAR - layout::STATUS_BAR);
        let maximized = crate::preview::maximized(cx);
        let list = list_shown(cx);
        let height = layout::preview_row(column, layout::FILTERS_HEIGHT, crate::preview::preview_height(cx));
        let docked = crate::preview::docked(cx);
        let off = crate::preview::is_off(cx);
        let slot = layout::preview_slot(maximized, off, height);
        // The Preview's row: a framed card of its own on the chassis, as the asset list's and the editor's are; holed,
        // since the 3D render shows through a hole in the window.
        let row = |pane: AnyElement| {
            let card = Card::new().holed();
            match slot {
                layout::PreviewRow::Fill => card.grow().child(pane),
                layout::PreviewRow::Height(h) => card.height(h).child(pane),
            }
        };
        let preview = match docked {
            Docked::Pane(pane) => Some(row(pane)),
            Docked::Floating => None,
        };
        // Dragged, the line under the preview sizes it; the list takes what is left (it keeps its minimum). A folded
        // row has nothing to size: no splitter under it. The splitter's strip is the chassis between the two cards, whose
        // rims are the lines either side of it, so it carries no line of its own at rest (accent under the pointer).
        let divider = (preview.is_some() && list && !off).then(|| {
            RowSplitter::new("preview-split", height)
                .sizes_above()
                .label("Resize the preview and the asset list")
                .on_resize(|h, _, cx| crate::preview::drag_height(h, cx))
        });
        // The list and the Filters are a cached view of their own (explorer/pane.rs): a frame that changes only the
        // editor or the preview reuses it.
        let pane = vstack().grow().fill();
        // The chassis between the Preview's card and the list's: the splitter's strip where there is one, else (a
        // folded row) a gap. Not both, which would part the cards by more than the work area's own gutter.
        let pane = if divider.is_none() { pane.gap(Space::S1) } else { pane };
        let pane = pane
            .children(preview)
            .children(divider)
            .children(list.then(|| cached_grow(&self.explorer_pane)))
            .children(cell.as_ref().map(titanium::workspace::measure));
        if maximized {
            // The Preview layout: the column takes what the capped editor leaves, behind a plain line.
            return hstack().child(SizedPane::new(fit.sidebar).child(pane)).into_any_element();
        }
        let (min, max) = layout::left_limits(window_width, fit.right);
        let (drag, reset) = (cx.entity(), cx.entity());
        hstack()
            .child(SizedPane::new(fit.sidebar).child(pane).handle(
                // No hairline of its own: the card's left border is the line here (two would make it 2 px).
                Splitter::new("explorer-split", Edge::Leading, fit.sidebar, min, max)
                    .label("Resize the left column")
                    .on_resize(move |w, _, cx| drag.update(cx, |b, cx| b.set_explorer_width(f64::from(w), cx)))
                    .on_reset(move |_, cx| reset.update(cx, |b, cx| b.set_explorer_width(ap_files::settings::EXPLORER_DEFAULT_WIDTH, cx))),
                Edge::Leading,
            ))
            .into_any_element()
    }

    fn set_explorer_width(&mut self, width: f64, cx: &mut Context<Self>) {
        // Saved by its own splitter, in the Edit layout (AP-SET-10).
        if !layout::may_save(layout::Splitter::Left, !crate::preview::maximized(cx)) {
            return;
        }
        self.chrome.explorer_width = width;
        if let Some(s) = settings::get(cx) {
            s.update(cx, |s, _| s.update(|u| u.explorer_width = width));
        }
        cx.notify();
    }

    /// F6 / Shift+F6: the keyboard moves to the next pane that is showing: Preview, the asset list, the Filters, the
    /// editor, and an xanim's properties (AP-WIN-17, AP-CMD-38).
    fn cycle_pane(&mut self, forward: bool, window: &mut Window, cx: &mut Context<Self>) {
        let editor = self.active_editor();
        let right = if editor.is_some() { self.right_contents(window, cx) } else { layout::Right::Hidden };
        // A preview with nothing to render, or one in its own window or an xanim's editor, has nothing here to hold
        // the keyboard.
        let preview = crate::preview::has_preview(cx) && matches!(crate::preview::docked(cx), crate::preview::Docked::Pane(_));
        let showing = panes::showing(preview, list_shown(cx), editor.is_some(), right);
        let current = if crate::preview::preview_has_focus(window, cx) {
            Some(Pane::Preview)
        } else if self.list_has_focus(window, cx) {
            Some(Pane::Assets)
        } else if self.filters_have_focus(window, cx) {
            Some(Pane::Filters)
        } else {
            editor.as_ref().and_then(|e| e.read(cx).focused_pane(window, cx))
        };
        let Some(to) = panes::next_pane(current, forward, &showing) else { return };
        self.chrome.pane = Some(to);
        match to {
            Pane::Preview => {
                crate::preview::focus_preview(window, cx);
            }
            Pane::Assets => self.focus_list(window, cx),
            Pane::Filters => self.focus_explorer(window, cx),
            pane => {
                if let Some(editor) = editor {
                    editor.update(cx, |e, cx| e.focus_pane(pane, window, cx));
                }
            }
        }
    }

    // ── Theme (AP-THEME-01) ──────────────────────────────────────────────────────────────────────────────────────

    /// Windows switched between light and dark: Match Windows follows it at once.
    pub(crate) fn follow_system_theme(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // A Windows contrast theme wins over every theme, named or not (issue #1).
        theme::sync_contrast(cx);
        let saved = settings::snapshot(cx);
        if theme::is_named(&saved.theme) {
            return;
        }
        let id = theme::system_theme(titanium::theme::window_is_dark(window), theme::high_contrast());
        if Theme::get(cx).id != id {
            Theme::set(id, cx);
        }
    }

    // ── The window title (AP-SHELL-02) ───────────────────────────────────────────────────────────────────────────

    /// Rewrites the OS window title when the open asset, or whether it has changes, moved.
    pub(crate) fn sync_window_title(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let title = match (&self.document, self.tabs.active_id()) {
            (Some(document), Some(id)) => {
                let d = document.read(cx);
                window_title(Some(d.store.record(id).name()), d.store.change_count(id) > 0)
            }
            _ => window_title(None, false),
        };
        if title != self.chrome.title {
            window.set_window_title(&title);
            self.chrome.title = title;
        }
    }

    /// The title bar's search box (AP-PAL-02): a quiet trigger for Go to asset (Ctrl+P), the palette that also runs
    /// commands, centred on the window in the drag region's empty middle: a recessed well with the search glyph, faint
    /// words and the command's own key as a keycap (never written out here). The kit draws its tooltip from the words
    /// and the key, and gives way when the window is too narrow for it to sit clear of the menus.
    pub(crate) fn chrome_title_search(&self, cx: &mut Context<Self>) -> AnyElement {
        let command = Command::QuickOpen;
        let search = titanium::titlebar_parts::SearchTrigger::new("title-search", TITLE_SEARCH_LABEL)
            .shortcut(command.gesture_text())
            .width(Width::Aside);
        // Inert when Ctrl+P itself wouldn't run (no install yet): the palette has nothing to search.
        match crate::dialogs::reason(self, command, cx) {
            Some(_) => search.into_any_element(),
            None => {
                let bench = cx.entity();
                search.on_click(move |window, cx| bench.update(cx, |b, cx| b.run(command, window, cx))).into_any_element()
            }
        }
    }

    /// The title bar's right end: optional mock-data label, amber problems count (hidden at zero), the version/update
    /// flyout, and Undo / Redo (AP-SHELL-05, AP-UNDO-17). Undo and Redo are there from the first frame, greyed until
    /// there is something to step.
    pub(crate) fn chrome_title_right(&self, cx: &mut Context<Self>) -> AnyElement {
        let bench = cx.entity();
        let editor = self.active_editor();
        let (count, tip) = match &editor {
            Some(e) => (e.read(cx).problem_count(), "Show this asset's properties with problems"),
            None => (
                self.document.as_ref().map_or(0, |d| d.read(cx).problem_total),
                "Validation problems in the loaded GDTs. Show only the assets that have them.",
            ),
        };
        let problems = (count > 0).then(|| {
            Button::new("status-problems", ap_model::query::group_thousands(count))
                .kind(ButtonKind::Ghost)
                .size(ControlSize::Compact)
                .icon(Icon::Warning)
                .intent(Intent::Caution)
                .accessible_name("Problems")
                .tooltip(tip)
                .on_click(move |_, window, cx| {
                    bench.update(cx, |b, cx| match b.active_editor() {
                        Some(e) => e.update(cx, |e, cx| e.show_problems(cx)),
                        None => b.run(Command::ShowProblemAssets, window, cx),
                    });
                })
        });
        let mock = self.chrome.sample.then(|| text(Text::Caption, "Mock data").fg(Fg::Subtle).tooltip(MOCK_DATA_TIP));
        let undo = IconButton::new("title-undo", Icon::Undo, "Undo").tooltip("Undo (Ctrl+Z)");
        let undo = if self.history_live(true, cx) {
            undo.on_click(cx.listener(|b, _, window, cx| b.run(Command::Undo, window, cx)))
        } else {
            undo.disabled("Nothing to undo")
        };
        let redo = IconButton::new("title-redo", Icon::Redo, "Redo").tooltip("Redo (Ctrl+Shift+Z or Ctrl+Y)");
        let redo = if self.history_live(false, cx) {
            redo.on_click(cx.listener(|b, _, window, cx| b.run(Command::Redo, window, cx)))
        } else {
            redo.disabled("Nothing to redo")
        };
        hstack()
            .gap(Space::S1)
            .align(Align::Center)
            .children(mock)
            .children(problems)
            .child(items::version_item(&self.chrome.updates))
            .child(undo)
            .child(redo)
            .into_any_element()
    }

    /// Transient news or install progress for the floating bottom-right toast (`None` at idle, so nothing draws).
    pub(crate) fn chrome_status_toast(&self) -> Option<SharedString> {
        let message = self.status_line.text().map_or_else(|| self.status(), ToString::to_string);
        (!message.is_empty()).then(|| SharedString::from(message))
    }

    /// The card's top row, [`layout::TOP_ROW`] (36 px with its hairline, the title bar's height): the open tabs, the
    /// update control while there is an update, and the session chip while it has something to say (AP-SHELL-18).
    /// Its empty part drags the window (AP-SHELL-13). The row's height is fixed, so a chip coming or going never
    /// changes it; the tabs, which flex, give or take the chip's width. Go to asset (Ctrl+P) is the title bar's
    /// search box.
    pub(crate) fn chrome_top_row(&self, tabs: Option<AnyElement>, cx: &mut Context<Self>) -> AnyElement {
        let mut row = titanium::workspace::TopRow::new(layout::TOP_ROW).tabs(tabs);
        if let Some(chip) = updates_view::chip(&self.chrome.updates, cx) {
            row = row.trailing(chip);
        }
        // Nothing at all with no changes and no save just done: not even an empty slot keeping a gap at the row's end.
        if let Some(session) = crate::persist::Persist::render_title(&self.persist, cx) {
            row = row.trailing(session);
        }
        row.into_any_element()
    }

    /// Help ▸ Updates.
    pub(crate) fn chrome_updates_menu(&self, cx: &App) -> MenuEntry {
        updates_view::menu(&self.chrome.updates, cx)
    }

    // ── Start and boot (AP-BOOT-15) ──────────────────────────────────────────────────────────────────────────────

    /// After the first frame: the daily update check and the decimal-comma warning.
    pub(crate) fn chrome_started(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        crash::mark_started();
        cx.on_next_frame(window, |this, window, cx| this.guard(cx, |b, cx| b.first_frame(window, cx)));
    }

    /// The three posts after the first frame, in 0.4.4's order (AP-BOOT-15): the daily update check, What's new when
    /// this version's hasn't been shown, and the decimal-comma warning.
    fn first_frame(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let seen = settings::snapshot(cx).last_seen_version.clone();
        let decimal = regional::warning(regional::decimal_symbol().as_deref());
        let missing = matches!(self.install, Install::NotFound);
        for post in first_frame_posts(test_run(), APP_VERSION, seen.as_deref(), missing, decimal.is_some()) {
            match post {
                FirstPost::UpdateCheck => {
                    let last = settings::snapshot(cx).last_update_check_utc.as_ref().map(|t| t.as_str().to_owned());
                    let updates = self.chrome.updates.clone();
                    updates.update(cx, |u, cx| u.boot_check(test_run(), last.as_deref(), cx));
                }
                FirstPost::WhatsNew => {
                    if !titanium::overlay::is_dialog_open(window, cx) {
                        self.show_whats_new(window, cx);
                    }
                }
                FirstPost::DecimalComma => {
                    if let Some((text, detail)) = decimal {
                        self.persist.update(cx, |p, cx| {
                            p.banner(text.into(), detail.into(), true, Some(AlertAction::OpenRegionSettings), cx);
                        });
                    }
                }
            }
        }
    }

    /// The install loaded or wasn't found: a Locate… that found an install hands the keyboard to the Explorer's search.
    /// (What's new no longer waits for the load: 0.4.4 posts it with the first frame.)
    pub(crate) fn chrome_loaded(&mut self, cx: &mut Context<Self>) {
        let ready = matches!(self.install, Install::Ready);
        let focus = ready && std::mem::take(&mut self.chrome.focus_search);
        if !focus {
            return;
        }
        let (window, bench) = (self.chrome.window, cx.entity());
        cx.defer(move |cx| {
            window
                .update(cx, |_, window, cx| {
                    bench.update(cx, |b, cx| {
                        b.guard(cx, |b, cx| {
                            let input = b.explorer.read(cx).input.clone();
                            input.update(cx, |i, cx| i.focus(window, cx));
                        });
                    });
                })
                .ok();
        });
    }

    // ── What's new (AP-SHELL-37, AP-UPD-20) ──────────────────────────────────────────────────────────────────────

    /// What's new as a dialog in the middle of the window. Opening it marks this version seen, so it opens by itself
    /// once per update even when the notes can't be read; Help > What's new opens it again.
    fn show_whats_new(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if titanium::overlay::is_dialog_open(window, cx) {
            return;
        }
        if let Some(s) = settings::get(cx) {
            s.update(cx, |s, _| s.save_now(|u| u.last_seen_version = Some(APP_VERSION.to_owned())));
        }
        let updates = self.chrome.updates.clone();
        updates.update(cx, |u, cx| u.load_notes(cx));
        let back = cx.entity();
        titanium::overlay::open_dialog(window, cx, move |_, cx| {
            DialogSpec::message(format!("What's new in {APP_VERSION}"), updates_view::whats_new_body(&updates, cx), "Close")
                .on_close(crate::dialogs::refocus(&back))
        });
    }

    /// The notes arrived: the open dialog draws them.
    fn whats_new_arrived(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        window.refresh();
        cx.notify();
    }

    /// About Apex as a dialog in the middle of the window.
    fn show_about(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if titanium::overlay::is_dialog_open(window, cx) {
            return;
        }
        let back = cx.entity();
        titanium::overlay::open_dialog(window, cx, move |_, cx| {
            // A development build says where it keeps its files, apart from the installed Apex's.
            let dev = ap_files::settings::DataEnv::from_system().dev_build_note();
            let details = vstack()
                .grow()
                .gap(Space::S2)
                .child(text(Text::Body, updates_view::ABOUT_LINE))
                .children(dev.map(|note| {
                    vstack().gap(Space::S1).child(text(Text::Caption, note).fg(Fg::Muted)).child(text(Text::Caption, DEV_BUILD_TIP).fg(Fg::Subtle))
                }));
            let body = hstack()
                .gap(Space::S4)
                .align(Align::Center)
                .child(titanium::app::app_mark(titanium::app::MarkSize::Large, cx))
                .child(details);
            DialogSpec::message(format!("Apex {APP_VERSION}"), body, "Close")
                .on_close(crate::dialogs::refocus(&back))
        });
    }

    /// "Look around with sample data" (AP-BOOT-07).
    pub(crate) fn look_around(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        self.use_sample_data(cx);
    }

    /// Opens the generated sample assets in place of an install: no root, so nothing can be saved to disk.
    pub(crate) fn use_sample_data(&mut self, cx: &mut Context<Self>) {
        let store = sample::store(self.enc);
        self.install = Install::Ready;
        self.chrome.sample = true;
        let document = cx.new(|_| crate::document::Document::new(store));
        let explorer = self.explorer.clone();
        cx.observe(&document, move |_, _, cx| {
            explorer.update(cx, |_, cx| cx.notify());
            cx.notify();
        })
        .detach(); // detach: lives as long as the document, which lives as long as the window
        self.explorer.update(cx, |e, cx| e.set_document(document.clone(), cx));
        self.persist.update(cx, |p, cx| p.attach(document.clone(), cx));
        self.document = Some(document);
        self.links_ready(cx);
        self.chrome_loaded(cx);
        cx.notify();
    }

    // ── Locate… (AP-SHELL-21, AP-SHELL-22) ───────────────────────────────────────────────────────────────────────

    /// Asks for the Black Ops III folder, checks it off the UI thread, and either starts loading it or says what is
    /// wrong with it on the card.
    pub(crate) fn locate(&mut self, cx: &mut Context<Self>) {
        if self.chrome.locating {
            return;
        }
        let pick = pick_folder("Choose the Black Ops III folder".into(), cx);
        self.chrome.locate_task = Some(cx.spawn(async move |this, cx| {
            let Some(folder) = pick.await else { return };
            let text = folder.to_string_lossy().into_owned();
            let Ok(work) = this.update(cx, |this, cx| {
                this.chrome.locating = true;
                this.chrome.locate_error = None;
                cx.notify();
                crate::guard::GuardedSpawn::guarded_spawn(&**cx, move || {
                    let inputs = ap_files::DetectInputs::from_system();
                    let probe: Arc<dyn ap_files::Probe> = Arc::new(ap_files::FsProbe);
                    ap_files::locate(&text, &inputs, &probe)
                        .map(|env| env.bo3_root().map(|p| p.to_string_lossy().into_owned()))
                        .map_err(|e| e.to_string())
                })
            }) else {
                return;
            };
            let result = work.await;
            this.update(cx, |this, cx| this.located(result, cx)).ok();
        }));
    }

    fn located(&mut self, result: Option<Result<Option<String>, String>>, cx: &mut Context<Self>) {
        self.chrome.locating = false;
        match result {
            Some(Ok(Some(root))) => {
                if let Some(s) = settings::get(cx) {
                    s.update(cx, |s, _| s.save_now(|u| u.bo3_root = Some(root)));
                }
                self.chrome.locate_error = None;
                self.chrome.focus_search = true;
                self.install = Install::Loading;
                self.explorer.update(cx, |e, cx| e.set_loading(true, cx));
                self.load(cx);
            }
            Some(Ok(None)) | None => {
                self.chrome.locate_error = Some("Apex couldn't read that folder. Choose the Black Ops III folder the mod tools are installed in.".into());
            }
            Some(Err(message)) => self.chrome.locate_error = Some(message.into()),
        }
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ap_shell_02_the_window_title_names_the_open_asset() {
        assert_eq!(window_title(None, false), "Apex");
        assert_eq!(window_title(None, true), "Apex");
        assert_eq!(window_title(Some("wpn_ar_havoc"), false), "wpn_ar_havoc — Apex");
        assert_eq!(window_title(Some("wpn_ar_havoc"), true), "● wpn_ar_havoc — Apex");
    }

    #[test]
    fn ap_pal_02_the_title_bar_search_names_the_palette_and_its_key() {
        assert_eq!(TITLE_SEARCH_LABEL, "Search assets or commands…");
        // The keycap is the command's own key, so a rebinding can't leave it saying the old one.
        assert_eq!(Command::QuickOpen.gesture_text(), "Ctrl+P");
        assert!(Command::QuickOpen.tip().contains("Ctrl+P"));
    }

    #[test]
    fn ap_shell_09_mock_data_says_what_it_is() {
        assert_eq!(MOCK_DATA_TIP, "Generated sample assets, not a Black Ops III install");
    }

    #[test]
    fn ap_boot_15_the_three_posts_follow_the_first_frame_in_order() {
        use FirstPost::*;
        // A new version, a real run, a decimal comma: all three, whether or not the install has loaded.
        assert_eq!(first_frame_posts(false, "1.0.0", Some("0.4.4"), false, true), [UpdateCheck, WhatsNew, DecimalComma]);
        // The version's notes were seen; no decimal comma.
        assert_eq!(first_frame_posts(false, "1.0.0", Some("1.0.0"), false, false), [UpdateCheck]);
        // 0.4.4's `IsInstallMissing` and a development build skip What's new; a test run never shows it.
        assert_eq!(first_frame_posts(false, "1.0.0", None, true, false), [UpdateCheck]);
        assert_eq!(first_frame_posts(false, "0.0.0-dev", None, false, true), [UpdateCheck, DecimalComma]);
        assert_eq!(first_frame_posts(true, "1.0.0", None, false, false), [UpdateCheck]);
    }
}
