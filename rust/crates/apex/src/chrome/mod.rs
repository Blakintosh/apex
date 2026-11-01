//! The app's chrome around the editor (AP-BOOT, AP-SHELL, AP-UPD, AP-THEME, AP-WIN): the window title, the Explorer
//! pane (Show Explorer, its splitter and saved width, F6), the theme following Windows live, the update chip and What's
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

use titanium::actions::Focusable as _;
use titanium::actions::gpui::AnyWindowHandle;
use titanium::prelude::*;
use updates::AppUpdateIo;

use crate::commands::Command;
use crate::persist::AlertAction;
use crate::persist::settings;
use crate::updates::{APP_VERSION, Notes, Updates, UpdatesEvent};
use crate::workbench::{Install, Workbench};

use panes::Pane;

/// The chrome's state, held by the workbench.
pub struct Chrome {
    pub(crate) updates: Entity<Updates>,
    pub(crate) explorer_visible: bool,
    /// The Explorer's saved width; what is drawn is fitted to the window (AP-SHELL-24).
    pub(crate) explorer_width: f64,
    /// Locate…'s last refusal, in the card's words (AP-SHELL-22), and whether one is being checked.
    pub(crate) locate_error: Option<SharedString>,
    pub(crate) locating: bool,
    /// The no-install card has given Locate… the keyboard once (AP-SHELL-21); not again on every draw.
    pub(crate) locate_focused: std::cell::Cell<bool>,
    /// The start page is showing sample data instead of an install (AP-BOOT-07).
    pub(crate) sample: bool,
    /// What's new is open now (a popup under the mark).
    pub(crate) whats_new_open: bool,
    /// About is open now (a popup under the mark).
    pub(crate) about_open: bool,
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

/// The Explorer is showing: switched on, and not tucked away by the Preview layout.
pub(crate) fn explorer_shown(cx: &App) -> bool {
    settings::snapshot(cx).explorer_visible && !crate::preview::maximized(cx)
}

/// The widths for a window `window` wide now (AP-SHELL-24, -25): the saved ones, fitted. Never saved.
pub(crate) fn fit_now(window: f32, right_shown: bool, anim: bool, cx: &App) -> layout::Fit {
    let saved = settings::snapshot(cx);
    layout::fit(&layout::Inputs {
        window,
        explorer_shown: explorer_shown(cx),
        explorer_saved: saved.explorer_width,
        right_shown,
        right_saved: saved.right_column_width,
        // An xanim's preview is in its editor: the Preview layout doesn't reshape it.
        preview_layout: crate::preview::maximized(cx) && !anim,
    })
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
            explorer_visible: saved.explorer_visible,
            explorer_width: saved.explorer_width,
            locate_error: None,
            locating: false,
            locate_focused: std::cell::Cell::new(false),
            sample: false,
            whats_new_open: false,
            about_open: false,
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

/// What the dev-build note means, on hover.
const DEV_BUILD_TIP: &str = "This is a development build. It keeps its settings, session and backups apart from the installed Apex.";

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
            Command::ToggleExplorer => self.set_explorer_visible(!self.chrome.explorer_visible, window, cx),
            Command::NextPane => self.cycle_pane(true, window, cx),
            Command::PreviousPane => self.cycle_pane(false, window, cx),
            Command::CheckForUpdates => {
                let updates = self.chrome.updates.clone();
                updates.update(cx, |u, cx| u.check_now(true, cx));
            }
            Command::WhatsNew => self.show_whats_new(window, cx),
            Command::About => {
                self.chrome.whats_new_open = false;
                self.chrome.about_open = true;
            }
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

    fn set_explorer_visible(&mut self, shown: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.chrome.explorer_visible = shown;
        if let Some(s) = settings::get(cx) {
            s.update(cx, |s, _| s.update(|u| u.explorer_visible = shown));
        }
        if !shown && self.explorer_has_focus(window, cx) {
            self.refocus(window, cx);
        }
        if shown {
            self.focus_explorer(window, cx);
        }
    }

    /// The keyboard is in the Explorer: its tree or its search box.
    fn explorer_has_focus(&self, window: &Window, cx: &App) -> bool {
        tree_has_focus("explorer", window, cx) || self.explorer.read(cx).input.read(cx).focus_handle(cx).contains_focused(window, cx)
    }

    /// Moves the keyboard to the Explorer (its search box; ↓ goes on into the tree).
    fn focus_explorer(&self, window: &mut Window, cx: &mut Context<Self>) {
        let input = self.explorer.read(cx).input.clone();
        input.update(cx, |i, cx| i.focus(window, cx));
    }

    /// What the right column holds beside the open asset (AP-SHELL-26); the no-asset Inspector beside the start page.
    pub(crate) fn right_contents(&self, cx: &App) -> layout::Right {
        match self.active_editor() {
            Some(editor) => editor.read(cx).right_contents(cx),
            None if self.inspector && self.document.is_some() => layout::Right::InspectorOnly,
            None => layout::Right::Hidden,
        }
    }

    /// The widths now: the saved ones fitted to this window (AP-SHELL-24).
    pub(crate) fn fit(&self, window: &Window, cx: &App) -> layout::Fit {
        let anim = self.active_editor().is_some_and(|e| e.read(cx).is_anim_tab());
        fit_now(f32::from(window.bounds().size.width), self.right_contents(cx) != layout::Right::Hidden, anim, cx)
    }

    /// The sidebar: the Explorer with its splitter (a 6 px gutter, a line only under the pointer), or its 44 px strip
    /// while it is off or tucked away by the Preview layout (AP-SHELL-23, -27); then the gutter before the card.
    pub(crate) fn chrome_explorer(&self, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        use titanium::workspace::gap;
        let gutter = || gap(layout::GUTTER);
        if !explorer_shown(cx) {
            let show = cx.entity();
            // Ctrl+B from the strip: the Explorer back, or the Edit layout back (AP-CMD-36).
            let tip = format!("{} ({})", Command::ToggleExplorer.info().name, Command::ToggleExplorer.gesture_text());
            return hstack()
                .child(
                    CollapsedPane::new("explorer-strip", Command::ToggleExplorer.info().name, tip)
                        .on_expand(move |window, cx| show.update(cx, |b, cx| b.run(Command::ToggleExplorer, window, cx))),
                )
                .child(gutter())
                .into_any_element();
        }
        let fit = self.fit(window, cx);
        let window_width = f32::from(window.bounds().size.width);
        let (min, max) = layout::explorer_limits(window_width, fit.right);
        let (drag, reset) = (cx.entity(), cx.entity());
        // The Explorer sits on the window, 8 px in from its edge and 2 px short of the gutter.
        // The Explorer is a cached view of its own (explorer/pane.rs): a frame that changes only the editor reuses it.
        let foot = self.chrome_foot(
            self.status_line.text().map_or_else(|| self.status(), |n| n.to_string()),
            Some(self.chrome_status_items(cx)),
        );
        // The column grows into what the gaps leave: at the pane's full width it would hang 10 px past the pane, its
        // scrollbar under the splitter's grab strip, taking the splitter's presses.
        let pane =
            hstack().fill().child(gap(8.)).child(vstack().grow().fill().child(cached_grow(&self.explorer_pane)).child(foot)).child(gap(2.));
        hstack()
            .child(SizedPane::new(fit.sidebar).child(pane).handle(
                Splitter::new("explorer-split", Edge::Leading, fit.sidebar, min, max)
                    .label("Resize the Explorer")
                    .on_resize(move |w, _, cx| drag.update(cx, |b, cx| b.set_explorer_width(f64::from(w), cx)))
                    .on_reset(move |_, cx| reset.update(cx, |b, cx| b.set_explorer_width(ap_files::settings::EXPLORER_DEFAULT_WIDTH, cx))),
                Edge::Leading,
            ))
            .child(gutter())
            .into_any_element()
    }

    fn set_explorer_width(&mut self, width: f64, cx: &mut Context<Self>) {
        // Saved by its own splitter, while the Explorer shows (AP-SET-10).
        if !layout::may_save(layout::Splitter::Explorer, !crate::preview::maximized(cx), explorer_shown(cx), true) {
            return;
        }
        self.chrome.explorer_width = width;
        if let Some(s) = settings::get(cx) {
            s.update(cx, |s, _| s.update(|u| u.explorer_width = width));
        }
        cx.notify();
    }

    /// F6 / Shift+F6: the keyboard moves to the next pane that is showing: Explorer, the editor, Preview, Inspector
    /// (or an xanim's properties) (AP-WIN-17, AP-CMD-38).
    fn cycle_pane(&mut self, forward: bool, window: &mut Window, cx: &mut Context<Self>) {
        let editor = self.active_editor();
        let right = if editor.is_some() { self.right_contents(cx) } else { layout::Right::Hidden };
        let mut showing = panes::showing(explorer_shown(cx), editor.is_some(), right);
        // A preview with nothing to render has nothing to hold the keyboard.
        if !crate::preview::has_preview(cx) {
            showing.retain(|p| *p != Pane::Preview);
        }
        let current = if self.explorer_has_focus(window, cx) {
            Some(Pane::Explorer)
        } else {
            editor.as_ref().and_then(|e| e.read(cx).focused_pane(window, cx))
        };
        let Some(to) = panes::next_pane(current, forward, &showing) else { return };
        self.chrome.pane = Some(to);
        match to {
            Pane::Explorer => self.focus_explorer(window, cx),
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

    /// The title bar's right end: Undo and Redo, greyed when the active tab has no history to step (AP-SHELL-05,
    /// AP-UNDO-17); hidden without an install.
    pub(crate) fn chrome_title_right(&self, cx: &mut Context<Self>) -> AnyElement {
        if !matches!(self.install, Install::Ready { .. }) {
            return hstack().into_any_element();
        }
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
        hstack().gap(Space::S1).align(Align::Center).child(undo).child(redo).into_any_element()
    }

    /// The status bar's items (AP-SHELL-09): the amber problems count, hidden at zero, and the version with its
    /// update popover. With an asset open the count is that asset's and opens the editor's Problems view; otherwise it
    /// is every loaded GDT's and shows the assets that have them in the Explorer.
    pub(crate) fn chrome_status_items(&self, cx: &mut Context<Self>) -> AnyElement {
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
        hstack()
            .gap(Space::S2)
            .align(Align::Center)
            .children(problems)
            .child(spacer())
            .child(items::version_item(&self.chrome.updates))
            .into_any_element()
    }

    /// The card's top row, 44 px: the open tabs, the command box, the update control while there is an update, and
    /// the session chip with Save. Its empty part drags the window (AP-SHELL-13).
    pub(crate) fn chrome_top_row(&self, tabs: Option<AnyElement>, cx: &mut Context<Self>) -> AnyElement {
        // The command box: opens Quick Open; its tooltip is the longer sentence (AP-SHELL-17). Hidden without an install.
        // The row is a window-drag area; TopRow keeps its trailing controls out of it, so a press on the box is a click,
        // never a drag (AP-SHELL-17).
        let command_box = matches!(self.install, Install::Ready { .. }).then(|| {
            Button::new("command-box", crate::commands::PALETTE_BOX_TEXT)
                .kind(ButtonKind::Ghost)
                .icon(Icon::Search)
                .width(Width::FieldMedium)
                .hint(Command::QuickOpen.gesture_text())
                .tooltip(crate::commands::PALETTE_SENTENCE)
                .on_click(cx.listener(|this, _, window, cx| this.run(Command::QuickOpen, window, cx)))
        });
        let mut row = titanium::workspace::TopRow::new(layout::TOP_ROW).tabs(tabs);
        if let Some(command_box) = command_box {
            row = row.trailing(command_box);
        }
        if let Some(chip) = updates_view::chip(&self.chrome.updates, cx) {
            row = row.trailing(chip);
        }
        row.trailing(crate::persist::Persist::render_title(&self.persist, cx)).into_any_element()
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
        let ready = matches!(self.install, Install::Ready { .. });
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

    fn show_whats_new(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        if self.chrome.whats_new_open {
            return;
        }
        self.chrome.about_open = false;
        self.chrome.whats_new_open = true;
        let updates = self.chrome.updates.clone();
        updates.update(cx, |u, cx| u.load_notes(cx));
    }

    /// The notes arrived: the popup shows them, and the version is marked seen (only now that notes were shown, so a
    /// failed read tries again next start).
    fn whats_new_arrived(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        if !self.chrome.whats_new_open {
            return;
        }
        if matches!(self.chrome.updates.read(cx).notes, Notes::Shown { .. })
            && let Some(s) = settings::get(cx)
        {
            s.update(cx, |s, _| s.save_now(|u| u.last_seen_version = Some(APP_VERSION.to_owned())));
        }
        cx.notify();
    }

    /// Closes What's new or About (a click outside, Esc, a second Esc); true when one was open (AP-DOCK-10).
    pub(crate) fn close_popups(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let open = self.chrome.whats_new_open || self.chrome.about_open;
        if open {
            self.chrome.whats_new_open = false;
            self.chrome.about_open = false;
            self.refocus(window, cx);
            cx.notify();
        }
        open
    }

    /// What's new or About, under the mark, closing on a click anywhere else (AP-SHELL-08, AP-SHELL-37).
    pub(crate) fn chrome_popup(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let (card, label) = if self.chrome.whats_new_open {
            (updates_view::whats_new_card(&self.chrome.updates, cx), format!("What's new in {APP_VERSION}"))
        } else if self.chrome.about_open {
            (updates_view::about_card(), format!("Apex {APP_VERSION}"))
        } else {
            return None;
        };
        let me = cx.entity();
        Some(
            titanium::shell::Popup::new("mark-popup", updates_view::POPUP_AT, updates_view::POPUP_WIDTH, card)
                .label(label)
                .on_dismiss(move |window, cx| {
                    me.update(cx, |b, cx| {
                        b.close_popups(window, cx);
                    });
                })
                .into_any_element(),
        )
    }

    /// "Look around with sample data" (AP-BOOT-07).
    pub(crate) fn look_around(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        self.use_sample_data(cx);
    }

    /// Opens the generated sample assets in place of an install: no root, so nothing can be saved to disk.
    pub(crate) fn use_sample_data(&mut self, cx: &mut Context<Self>) {
        let store = sample::store(self.enc);
        self.install = Install::Ready { gdts: store.gdts().count(), assets: store.records().count(), took: None };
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

    /// The sidebar's foot: the problems link, "Mock data" in a sample-data run, and the status line, 12 px, faint, two
    /// lines then an ellipsis (AP-SHELL-09).
    pub(crate) fn chrome_foot(&self, message: String, problems: Option<AnyElement>) -> titanium::shell::SidebarFoot {
        let foot = titanium::shell::SidebarFoot::new(message);
        let foot = match problems {
            Some(link) => foot.item(link),
            None => foot,
        };
        if self.chrome.sample {
            foot.note("Mock data", MOCK_DATA_TIP)
        } else if let Some(note) = ap_files::settings::DataEnv::from_system().dev_build_note() {
            // A build that is not the release one keeps its files apart from the real app's, and says so.
            foot.note(note, DEV_BUILD_TIP)
        } else {
            foot
        }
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
    fn ap_shell_09_mock_data_says_what_it_is() {
        assert_eq!(MOCK_DATA_TIP, "Generated sample assets, not a Black Ops III install");
    }

    #[test]
    fn ap_boot_15_the_three_posts_follow_the_first_frame_in_order() {
        use FirstPost::*;
        // A new version, a real run, a decimal comma: all three, whether or not the install has loaded.
        assert_eq!(first_frame_posts(false, "0.5.0", Some("0.4.4"), false, true), [UpdateCheck, WhatsNew, DecimalComma]);
        // The version's notes were seen; no decimal comma.
        assert_eq!(first_frame_posts(false, "0.5.0", Some("0.5.0"), false, false), [UpdateCheck]);
        // 0.4.4's `IsInstallMissing` and a development build skip What's new; a test run never shows it.
        assert_eq!(first_frame_posts(false, "0.5.0", None, true, false), [UpdateCheck]);
        assert_eq!(first_frame_posts(false, "0.0.0-dev", None, false, true), [UpdateCheck, DecimalComma]);
        assert_eq!(first_frame_posts(true, "0.5.0", None, false, false), [UpdateCheck]);
    }
}
