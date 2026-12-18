//! Apex: the Black Ops III asset editor.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod brand;
mod cells;
#[cfg(test)]
mod boot_tests;
mod chrome;
mod clock;
mod compare;
mod commands;
mod dialogs;
mod document;
mod editor;
mod exit;
mod explorer;
mod guard;
mod links;
mod nav;
mod overlays;
mod palette;
mod palette_scan;
mod persist;
mod preview;
mod start;
mod stock;
mod tabs;
#[cfg(test)]
mod test_assets;
mod updates;
mod workbench;

use titanium::prelude::*;

fn main() {
    // The app's clock starts here, so "Loaded … in X s" times launch to openable (issue #1: cold start against APE).
    clock::now();
    // ── Chrome (chrome/): first thing, before any other thread exists. `--mock` counts as APEX_FORCE_MOCK=1 for
    // everything that reads the environment (AP-BOOT-07); every panic from here on is written to a crash log
    // (AP-BOOT-08), so that comes before anything that can fail; then the update that started this one is finished
    // (AP-BOOT-06) ──
    if ap_files::settings::args_ask_for_mock(std::env::args().skip(1)) {
        ap_files::settings::request_mock();
    }
    chrome::crash::install(chrome::log_dir(), crate::updates::APP_VERSION);
    chrome::boot_updates();
    // ── end Chrome ──
    // Before anything loads a DLL: never resolve native DLLs from the current folder or the BO3 install.
    winx::dll_dirs::harden_dll_search().ok();
    // ── Links (links.rs): a start with asset:// links hands them to the Apex that is running and exits (AP-LIB-15) ──
    let links = links::links_in(std::env::args().skip(1));
    if links::forward(&links) {
        return;
    }
    // ── Load (workbench/loading.rs): the install starts loading now, on its own thread, while GPUI starts and the
    // window is made; the workbench takes the load over when it exists. Sample data loads nothing. ──
    let early = (!chrome::sample::requested()).then(|| workbench::start_early_load(&persist::settings::open_early()));
    titanium::app::application().run(move |cx: &mut App| {
        clock::mark("main: app running");
        ap_render::renderer::set_timeline(clock::mark);
        if let Some(early) = early {
            cx.set_global(early);
        }
        // ui.json first: the theme and where the window was come from it (AP-SET-08, AP-WIN-12).
        persist::settings::load(cx);
        // Text size (issue #1): the zoom is set before any window opens, so the first frame is at the saved size.
        chrome::text_size::apply_saved(cx);
        let saved = persist::settings::snapshot(cx);
        let theme = chrome::theme::choose(&saved.theme, titanium::theme::system_is_dark(cx), chrome::theme::high_contrast());
        titanium::init(theme, cx);
        chrome::theme::share(cx);
        // Text smoothing (Settings): grayscale unless it was turned off for ClearType.
        dialogs::settings::apply_text_smoothing(saved.grayscale_text, cx);
        chrome::theme::sync_contrast(cx);
        commands::bind(cx);
        // Dialogs are 430 wide and a confirm opens with Cancel focused, as 0.4.4's cards do (AP-SHELL-33).
        dialogs::apply_dialog_defaults();
        // Table and compare: Esc closes them (overlays.rs).
        overlays::bind(cx);
        // The panther mark in the colouring for the theme's surface, swapped on every theme change (brand.rs).
        brand::install(cx);
        // ── Preview: the render thread every 3D preview draws through, and a main window that shows it through
        // holes in the UI (preview/) ──
        // `APEX_PREVIEW_RENDERER=warp` draws with WARP, as a machine without a D3D11 adapter does (AP-PREV-45).
        let host = viewport::ViewportHost::start(viewport::HostOptions { thread_name: "apex-preview".into(), force_warp: preview::force_warp(), max_fps: preview::MAX_FPS, device_idle: Some(preview::device_idle()), ..Default::default() });
        host.set_global(cx);
        // 1600 × 1000 centred on a first run, and never below 1100 × 640 (AP-SHELL-01, AP-SET-11).
        let options = titanium::holes::hole_window_options_sized(
            persist::settings::placement(&saved),
            chrome::layout::MIN_WINDOW,
            Some(chrome::layout::FIRST_RUN),
            cx,
        );
        // GPUI opens a window asynchronously: what needs the workbench runs once it is open.
        let opening = titanium::holes::open_hole_window(options, cx, |window, cx| cx.new(|cx| workbench::Workbench::new(window, cx)));
        cx.spawn(async move |cx| {
            let opened = opening.await;
            cx.update(move |cx| main_window_opened(opened, links, cx));
        })
        .detach();
    });
}

/// The main window is open (or failed to open): links, the exit sequence, quitting with it, and the Chase probe.
fn main_window_opened(
    opened: anyhow::Result<(titanium::actions::gpui::AnyWindowHandle, Entity<workbench::Workbench>)>,
    links: Vec<String>,
    cx: &mut App,
) {
    clock::mark("main: window open");
    let (window, bench) = match opened {
        Ok(pair) => pair,
        Err(error) => {
            chrome::crash::report_startup_error(&chrome::log_dir(), crate::updates::APP_VERSION, &format!("{error:#}"));
            cx.quit();
            return;
        }
    };
    let main_window = window.window_id();
    // ── Links (links.rs): this start's own links, and the pipe later starts send theirs down ──
    for link in &links {
        bench.update(cx, |b, cx| b.guard(cx, |b, cx| b.receive_link(link.clone(), cx)));
    }
    listen_for_links(bench.clone(), cx);
    // Quitting runs the exit sequence (exit.rs, AP-BOOT-21).
    exit::install(bench, cx);
    // Closing the main window ends the app (the preview's own window goes with it).
    cx.on_window_closed(move |cx, _| {
        if cx.windows().is_empty() || !cx.windows().iter().any(|w| w.window_id() == main_window) {
            cx.quit();
        }
    })
    .detach();
    // ── end Preview ──
    #[cfg(feature = "chase")]
    {
        let host = chase::probe::Host {
            set: Box::new(move |key, value, _window, cx| match key {
                "theme" => {
                    let id = ThemeId::from_name(value).ok_or_else(|| format!("no theme {value}"))?;
                    Theme::set(id, cx);
                    Ok(format!("theme {value}"))
                }
                _ => Err(format!("unknown setting {key}; try theme")),
            }),
        };
        chase::probe::start(window, "app", host, cx).ok();
    }
    #[cfg(not(feature = "chase"))]
    let _ = window;
}

// ── Links (links.rs) ──

/// Keeps the app's end of the link pipe: the first Apex of a user and session owns it, later ones just don't listen.
/// What arrives goes to the workbench on the UI thread.
fn listen_for_links(bench: Entity<workbench::Workbench>, cx: &mut App) {
    use futures::StreamExt as _;
    let (tx, mut rx) = futures::channel::mpsc::unbounded::<String>();
    let Ok(listener) = ap_files::links::listen(&links::pipe_name(), move |link| {
        tx.unbounded_send(link).ok();
    }) else {
        return;
    };
    cx.set_global(links::LinkHold(listener));
    let bench = bench.downgrade();
    cx.spawn(async move |cx| {
        while let Some(link) = rx.next().await {
            if bench.update(cx, |b, cx| b.guard(cx, |b, cx| b.receive_link(link, cx))).is_err() {
                break;
            }
        }
    })
    .detach(); // detach: ends with the window
}
