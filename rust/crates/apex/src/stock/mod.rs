//! The stock library in the app (AP-LIB, AP-SND stock sounds, the Components window): Black Ops III's shipped assets
//! beside the user's own. `ap-stock` does the reading (the helper, `stock.db`); this is how the app shows it:
//!
//! * [`Stock`] is the one entity every part shares: the library handle, the install, the sound output, and a
//!   [`Changed`] event whenever the library's state, progress or index moves. It is also a GPUI global, so the tool
//!   windows (Stock sounds, Components) reach it without a workbench.
//! * [`search`] and [`explorer`]: stock rows in the Explorer's name searches, the source filter and the cards.
//! * [`open`] and [`panel`]: a stock asset opened read-only (the describe, the dependencies, the header and banner).
//! * [`clone`] and [`use_map`]: Create local copy and Use in map.
//! * [`sounds`] and [`sound_copy`]: the Stock sounds window and its copy dialog.
//! * [`components`] and [`helper_panel`]: the Components window and the stock helper's path.
//!
//! The helper's calls block, so each runs on a background thread under a [`CancelToken`] ([`spawn_call`]); the job
//! owns the token, and dropping a job cancels what it asked.

pub mod clone;
pub mod components;
pub mod explorer;
pub mod helper_panel;
pub mod open;
pub mod panel;
pub mod run;
pub mod search;
pub mod sound_copy;
pub mod sounds;
pub mod use_map;

use std::path::PathBuf;

use ap_audio::SoundOutput;
use ap_stock::{CancelToken, CloneTarget, StockLibrary, StockState};
use futures::StreamExt as _;
use titanium::actions::gpui::Global;
use titanium::prelude::*;

use crate::guard::GuardedSpawn as _;

/// The library's state, progress, index or status moved.
pub struct Changed;

/// A line for the window's status bar, from a dialog or window of the stock library.
pub struct Note(pub String);

/// The app's stock library, install and sound output.
pub struct Stock {
    pub library: StockLibrary,
    /// The Black Ops III folder the library belongs to.
    pub bo3: Option<PathBuf>,
    /// The one sound output (notetracks and stock sounds play through it).
    pub output: SoundOutput,
    /// The one-time-index card was dismissed.
    pub index_offer_dismissed: bool,
    _pump: Task<()>,
}

impl EventEmitter<Changed> for Stock {}

impl EventEmitter<Note> for Stock {}

struct StockGlobal(Entity<Stock>);

impl Global for StockGlobal {}

impl Stock {
    /// Makes the app's stock entity over `library` and registers it as the global. `output` is the app's sound output
    /// (made here when the app has none yet).
    pub fn install(library: StockLibrary, bo3: Option<PathBuf>, output: Option<SoundOutput>, cx: &mut App) -> Entity<Stock> {
        let (tx, mut rx) = futures::channel::mpsc::unbounded::<()>();
        library.subscribe(move |_| {
            tx.unbounded_send(()).ok();
        });
        let entity = cx.new(|cx| {
            let pump = cx.spawn(async move |this, cx| {
                while rx.next().await.is_some() {
                    // One change after a burst of them.
                    while rx.try_recv().is_ok() {}
                    if this
                        .update(cx, |_, cx| {
                            cx.emit(Changed);
                            cx.notify();
                        })
                        .is_err()
                    {
                        break;
                    }
                }
            });
            Stock {
                library,
                bo3,
                output: output.unwrap_or_else(SoundOutput::system),
                index_offer_dismissed: false,
                _pump: pump,
            }
        });
        cx.set_global(StockGlobal(entity.clone()));
        entity
    }

    /// The app's stock entity, once the install has loaded.
    pub fn get(cx: &App) -> Option<Entity<Stock>> {
        cx.try_global::<StockGlobal>().map(|g| g.0.clone())
    }

    /// True when the stock helper is installed (or a test backend stands in), so stock UI is shown.
    pub fn present(cx: &App) -> bool {
        Self::get(cx).is_some_and(|s| s.read(cx).can_ask())
    }

    pub fn state(&self) -> StockState {
        self.library.state()
    }

    /// An index exists to search.
    pub fn searchable(&self) -> bool {
        self.library.can_search()
    }

    /// The helper can be asked (installed, or a backend stands in).
    pub fn can_ask(&self) -> bool {
        self.library.can_ask()
    }

    /// Dragon carries stock assets for this install (the helper's `use_directly` verdict).
    pub fn use_ok(&self) -> bool {
        self.library.status().use_directly.ok
    }

    /// Why Use in map isn't offered, once the helper has answered; empty when it is or has not answered.
    pub fn use_note(&self) -> String {
        let status = self.library.status();
        if status.known && !status.use_directly.ok { status.use_directly.note() } else { String::new() }
    }

    /// Builds the index now (Build index now, or opening a stock view).
    pub fn build_index(&mut self, cx: &mut Context<Self>) {
        self.index_offer_dismissed = false;
        self.library.start_refresh(true);
        cx.emit(Changed);
        cx.notify();
    }

    /// Stops the index that is being built.
    pub fn cancel_index(&mut self) {
        self.library.cancel_index();
    }

    /// Points the library at a stocklib.exe (the Components window's Install, as 0.4.4's panel did) and keeps the
    /// choice in `ui.json` at once (AP-SET-05). `None` forgets it and goes back to looking in the usual places.
    pub fn use_helper(&mut self, path: Option<&str>, cx: &mut Context<Self>) {
        let located = path.and_then(|p| StockLibrary::locate(self.bo3.as_deref(), Some(p), &ap_stock::StockEnv::from_system()));
        let kept = located.as_ref().map(|p| p.to_string_lossy().into_owned());
        if let Some(settings) = crate::persist::settings::get(cx) {
            let kept = kept.clone();
            settings.update(cx, |s, _| s.save_now(move |u| u.stocklib_path = kept));
        }
        self.library.use_helper(kept.as_deref());
        cx.emit(Changed);
        cx.notify();
    }
}

/// The stock index as what answers "does the game ship this?" (a reference to a shipped asset links without a GDT).
pub struct ShipsFrom(pub std::sync::Arc<ap_stock::StockDb>);

impl ap_files::shipped::ShipsIndex for ShipsFrom {
    fn ships(&self, asset_type: &str, name: &str) -> bool {
        self.0.ships(asset_type, name)
    }
}

/// [`ShipsFrom`] over the library's index, when it has a usable one.
pub fn ships_from(library: &StockLibrary) -> Option<std::sync::Arc<dyn ap_files::shipped::ShipsIndex>> {
    library.db().map(|db| std::sync::Arc::new(ShipsFrom(db)) as std::sync::Arc<dyn ap_files::shipped::ShipsIndex>)
}

/// The tool windows that are open, by name: opening one again brings it forward. GPUI opens a window asynchronously,
/// so `opening` holds the names whose window is still being made, and a second click meanwhile opens nothing.
#[derive(Default)]
struct ToolWindows {
    open: Vec<(&'static str, titanium::actions::gpui::AnyWindowHandle)>,
    opening: Vec<&'static str>,
}

impl Global for ToolWindows {}

/// Opens a tool window with `open` unless one by this name is already open, in which case that one comes forward.
pub fn open_once(
    name: &'static str,
    cx: &mut App,
    open: impl FnOnce(&mut App) -> Task<anyhow::Result<titanium::actions::gpui::AnyWindowHandle>>,
) {
    let live: Vec<_> = cx.windows().iter().map(|w| w.window_id()).collect();
    let windows = cx.default_global::<ToolWindows>();
    windows.open.retain(|(_, handle)| live.contains(&handle.window_id()));
    if windows.opening.contains(&name) {
        return;
    }
    if let Some(handle) = windows.open.iter().find(|(n, _)| *n == name).map(|(_, handle)| *handle) {
        handle.update(cx, |_, window, _| window.activate_window()).ok();
        return;
    }
    windows.opening.push(name);
    let opening = open(cx);
    cx.spawn(async move |cx| {
        let opened = opening.await;
        cx.update(|cx| {
            let windows = cx.default_global::<ToolWindows>();
            windows.opening.retain(|n| *n != name);
            if let Ok(handle) = opened {
                windows.open.push((name, handle));
            }
        });
    })
    .detach();
}

/// A background call under a cancel token. Dropping it cancels the call and forgets its answer.
pub struct Job {
    cancel: CancelToken,
    _task: Task<()>,
}

impl Drop for Job {
    fn drop(&mut self) {
        self.cancel.cancel();
    }
}

/// Runs `work` on a background thread with a cancel token, then `done` on `view`'s thread with its answer (not at all
/// when the job was dropped first, or the work panicked).
pub fn spawn_call<V: 'static, T: Send + 'static>(
    cx: &mut Context<V>,
    work: impl FnOnce(&CancelToken) -> T + Send + 'static,
    done: impl FnOnce(&mut V, T, &mut Context<V>) + 'static,
) -> Job {
    let cancel = CancelToken::new();
    let token = cancel.clone();
    let running = cx.guarded_spawn(move || work(&token));
    let task = cx.spawn(async move |this, cx| {
        if let Some(answer) = running.await {
            this.update(cx, |view, cx| done(view, answer, cx)).ok();
        }
    });
    Job { cancel, _task: task }
}

/// [`spawn_call`] for a view with a window (a dialog): `done` gets the window too, so it can refresh it.
pub fn spawn_call_in<V: 'static, T: Send + 'static>(
    window: &mut Window,
    cx: &mut Context<V>,
    work: impl FnOnce(&CancelToken) -> T + Send + 'static,
    done: impl FnOnce(&mut V, T, &mut Window, &mut Context<V>) + 'static,
) -> Job {
    let cancel = CancelToken::new();
    let token = cancel.clone();
    let running = cx.guarded_spawn(move || work(&token));
    let task = cx.spawn_in(window, async move |this, cx| {
        if let Some(answer) = running.await {
            this.update_in(cx, |view, window, cx| done(view, answer, window, cx)).ok();
        }
    });
    Job { cancel, _task: task }
}

/// The maps and mods a copy can go into, the one the user last used first. Reads the disk: call it on a background
/// thread.
pub fn targets(bo3: Option<&std::path::Path>, preferred: Option<&str>) -> Vec<CloneTarget> {
    ap_stock::targets::enumerate(bo3, preferred)
}
