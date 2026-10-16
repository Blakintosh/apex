//! Apex: the Black Ops III asset editor. See docs/rust/parity.md for what it must do.

mod cells;
mod clock;
mod compare;
mod commands;
mod dialogs;
mod document;
mod editor;
mod explorer;
mod guard;
mod nav;
mod overlays;
mod palette;
mod persist;
mod table;
mod tabs;
#[cfg(test)]
mod test_assets;
mod workbench;

use titanium::prelude::*;

fn main() {
    // Before anything loads a DLL: never resolve native DLLs from the current folder or the BO3 install.
    winx::dll_dirs::harden_dll_search().ok();
    titanium::app::application().run(|cx: &mut App| {
        // ui.json first: the theme and where the window was come from it (AP-SET-08, AP-WIN-12).
        persist::settings::load(cx);
        let saved = persist::settings::snapshot(cx);
        let theme = persist::settings::theme_for(&saved.theme, titanium::theme::system_is_dark(cx));
        titanium::init(theme, cx);
        commands::bind(cx);
        // Table and compare: Esc closes them (overlays.rs).
        overlays::bind(cx);
        titanium::app::set_app_mark(
            include_bytes!("../../../../Apex.Editor/Assets/apex-logo.png"),
            include_bytes!("../../../../Apex.Editor/Assets/apex-logo.png"),
            cx,
        );
        let opened = titanium::app::open_window(window_options(false, persist::settings::placement(&saved), cx), cx, |window, cx| {
            cx.new(|cx| workbench::Workbench::new(window, cx))
        });
        // Closing the last window ends the app.
        cx.on_window_closed(|cx, _| {
            if cx.windows().is_empty() {
                cx.quit();
            }
        })
        .detach();
        #[cfg(feature = "chase")]
        if let Ok((window, _bench)) = opened {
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
        let _ = opened;
    });
}
