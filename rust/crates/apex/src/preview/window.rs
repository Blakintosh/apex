//! The preview in its own window (C# `PreviewWindow`, AP-PREV-55): the right column's `titanium::dock` floats the
//! preview pane into a hole window of 980×660, at least 360×260, put back where it was when (x + 60, y + 12) still
//! lands on a screen. It is owned by the main window, the main window's shortcuts work from it, its place is saved
//! as it moves, and closing it docks the preview again (except when Apex closes; `dock_pane`).

use std::cell::Cell;
use std::rc::Rc;

use ap_files::settings::WindowPlacement as SavedPlacement;
use titanium::actions::gpui::AnyWindowHandle;
use titanium::dock::DockOptions;
use titanium::prelude::*;

use super::Hub;
use crate::commands;

/// The column dock's options: holes for the viewport, and the pop-out's size, ownership and keys.
pub(super) fn dock_options(hub: WeakEntity<Hub>, saved: Option<&SavedPlacement>) -> DockOptions {
    #[allow(clippy::cast_possible_truncation, reason = "window sizes are well inside f32")]
    let size = saved.map_or((980., 660.), |p| (p.width as f32, p.height as f32));
    let (opened_hub, wrap_hub) = (hub.clone(), hub);
    DockOptions {
        holes: true,
        float_size: size,
        float_min: (360., 260.),
        float_opened: Some(Rc::new(move |handle, cx| opened(&opened_hub, handle, cx))),
        float_wrap: Some(Rc::new(move |body, window, cx| wrap(&wrap_hub, body, window, cx))),
    }
}

/// The pop-out opened: owned by the main window, as `Show(this)` has it (above it, minimizing and closing with it,
/// AP-SHELL-31), and titled after the preview.
fn opened(hub: &WeakEntity<Hub>, handle: AnyWindowHandle, cx: &mut App) {
    let Some(hub) = hub.upgrade() else { return };
    if let Some(main) = hub.read(cx).main_window(cx) {
        let owner = main.update(cx, |_, window, _| viewport::window_hwnd(window)).unwrap_or(0);
        let owned = handle.update(cx, |_, window, _| viewport::window_hwnd(window)).unwrap_or(0);
        if owner != 0 && owned != 0 {
            winx::app_window::set_owner(owned, owner);
        }
    }
    hub.update(cx, |h, cx| h.popout_opened(handle, cx));
}

/// The pop-out's content inside the main window's key scope: the main window's shortcuts run against its workbench,
/// letting go of Ctrl ends a Ctrl+Tab walk begun here, and the window's place is saved when it moves.
fn wrap(hub: &WeakEntity<Hub>, body: AnyElement, window: &mut Window, cx: &mut App) -> AnyElement {
    let Some(hub) = hub.upgrade() else { return body };
    // Keys reach the window's shortcuts from the start, before anything in it is clicked.
    let focus = window.use_keyed_state("apex-preview-popout-focus", cx, |window, cx| {
        let focus = cx.focus_handle();
        focus.focus(window, cx);
        focus
    });
    let focus = focus.read(cx).clone();
    save_place(window, cx);
    let bench = hub.read(cx).bench.clone();
    let main = hub.read(cx).main_window(cx);
    let (walker, key_walker) = (bench.clone(), bench.clone());
    commands::route(key_scope("Workbench", &focus), move |c, window, cx| {
        if !super::run(c, window, cx)
            && let Some(bench) = bench.upgrade()
        {
            run_in_main(&bench, main, c, window, cx);
        }
    })
    .on_modifiers_changed(move |event, _, cx| {
        if !event.modifiers.control
            && let Some(b) = walker.upgrade()
        {
            b.update(cx, |b, cx| b.end_tab_walk(cx));
        }
    })
    .on_key_down(move |event, _, cx| {
        if !event.keystroke.modifiers.control
            && let Some(b) = key_walker.upgrade()
        {
            b.update(cx, |b, cx| b.end_tab_walk(cx));
        }
    })
    .child(body)
    .into_any_element()
}

/// The pop-out's place as last saved: x, y, width and height in whole pixels.
type SavedPlace = Cell<Option<(i32, i32, i64, i64)>>;

/// Saves the pop-out's place when it changed since it was last saved (the window draws after every move).
fn save_place(window: &mut Window, cx: &mut App) {
    let last: Entity<SavedPlace> = window.use_keyed_state("apex-preview-popout-place", cx, |_, _| Cell::new(None));
    let now = crate::persist::settings::saved_placement(placement(window));
    #[allow(clippy::cast_possible_truncation, reason = "a window's size in whole pixels")]
    let key = (now.x, now.y, now.width.round() as i64, now.height.round() as i64);
    if last.read(cx).get() == Some(key) {
        return;
    }
    last.read(cx).set(Some(key));
    if let Some(s) = crate::persist::settings::get(cx) {
        s.update(cx, |s, _| s.update(|u| u.preview_window = Some(now)));
    }
}

/// The main window's shortcuts, run from the pop-out: the command runs against the main window, and when it opened an
/// overlay (a dialog, the palette, the table or compare) the main window comes forward to show it (AP-SHELL-31).
fn run_in_main(bench: &Entity<crate::workbench::Workbench>, main: Option<AnyWindowHandle>, command: crate::commands::Command, popout: &mut Window, cx: &mut App) {
    let Some(main) = main else {
        bench.update(cx, |b, cx| b.run(command, popout, cx));
        return;
    };
    let bench = bench.clone();
    main.update(cx, move |_, window, cx| {
        bench.update(cx, |b, cx| b.run(command, window, cx));
        if titanium::overlay::is_dialog_open(window, cx) || bench.read(cx).overlay_open() {
            window.activate_window();
        }
    })
    .ok();
}
