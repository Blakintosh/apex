//! The preview in its own window (C# `PreviewWindow`, AP-PREV-55): 980×660, at least 360×260, put back where it was
//! when (x + 60, y + 12) still lands on a screen. Closing it docks the preview again (except when Apex closes), and the
//! main window's shortcuts work from it.

use titanium::actions::gpui::AnyWindowHandle;
use titanium::prelude::*;

use super::Hub;
use crate::commands;

struct Popout {
    hub: Entity<Hub>,
    focus: titanium::actions::FocusHandle,
    _subs: Vec<Subscription>,
}

/// Opens the window showing the hub's dock; `None` when it couldn't open.
pub fn open(hub: Entity<Hub>, title: String, cx: &mut App) -> Option<AnyWindowHandle> {
    let saved = crate::persist::settings::snapshot(cx).preview_window.clone();
    let placement = saved.map(|p| WindowPlacement { width: p.width, height: p.height, x: f64::from(p.x), y: f64::from(p.y), maximized: p.maximized });
    let options = titanium::holes::hole_tool_window_options(placement, (980., 660.), (360., 260.), (60., 12.), cx);
    let (handle, _) = titanium::holes::open_hole_window(options, cx, move |window, cx| {
        window.set_window_title(&title);
        cx.new(|cx| Popout::new(hub, window, cx))
    })
    .ok()?;
    Some(handle)
}

impl Popout {
    fn new(hub: Entity<Hub>, window: &mut Window, cx: &mut Context<Self>) -> Popout {
        let subs = vec![cx.observe_window_bounds(window, |_, window, cx| {
            let now = crate::persist::settings::saved_placement(placement(window));
            if let Some(s) = crate::persist::settings::get(cx) {
                s.update(cx, |s, _| s.update(|u| u.preview_window = Some(now)));
            }
        })];
        let closing = hub.downgrade();
        window.on_window_should_close(cx, move |_, cx| {
            closing.update(cx, |h, cx| h.popout_closed(cx)).ok();
            true
        });
        // Keys reach the window's shortcuts from the start, before anything in it is clicked.
        let focus = cx.focus_handle();
        focus.focus(window, cx);
        Popout { hub, focus, _subs: subs }
    }
}

impl Render for Popout {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let title = self.hub.read(cx).window_title(cx);
        let bench = self.hub.read(cx).bench.clone();
        let dock = self.hub.read(cx).dock.clone();
        let _ = window;
        // The main window's shortcuts, run against the main window's workbench.
        commands::route(key_scope("Workbench", &self.focus), move |c, window, cx| {
            if !super::run(c, window, cx) {
                bench.update(cx, |b, cx| b.run(c, window, cx)).ok();
            }
        })
        .child(
            vstack()
                .fill()
                .child(TitleBar::new().left(text(Text::Body, title).fg(Fg::Muted)))
                .child(vstack().grow().pad(Space::S2).child(dock)),
        )
    }
}
