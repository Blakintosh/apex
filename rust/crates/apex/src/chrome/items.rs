//! Small chrome controls drawn here because Titanium's `IconButton` takes only its closed icon set (no Redo) and has
//! no amber text button: the title bar's Undo and Redo, and the status bar's problems count and version.
#![allow(
    clippy::disallowed_methods,
    reason = "stopgap (remaining.md #32): Titanium's IconButton has no Redo and no amber text button; these move into the kit"
)]

use std::rc::Rc;

use titanium::actions::gpui::assets::IconName;
use titanium::actions::gpui::component::tooltip::Tooltip;
use titanium::actions::gpui::component::{Icon as KitIcon, Sizable as _};
use titanium::actions::gpui::{
    AccessibleAction, InteractiveElement as _, ParentElement as _, Role, StatefulInteractiveElement as _, Styled as _,
    TestSupportExt as _, div, px,
};
use titanium::prelude::*;
use updates::UpdateState;

use crate::updates::{APP_VERSION, Updates};

type Handler = Rc<dyn Fn(&mut Window, &mut App)>;

/// A press target: named for assistive technology, a hover fill and a pointer while it can act, dimmed and inert
/// while it can't. A tooltip only while it can act. `size` is its width (none: as wide as its content) and height.
fn pressable(
    id: &'static str,
    label: &'static str,
    tip: Option<SharedString>,
    handler: Option<Handler>,
    size: (Option<f32>, f32),
    content: impl IntoElement,
    cx: &App,
) -> AnyElement {
    let p = &Theme::get(cx).palette;
    let hover = p.hover.hsla();
    let mut el = div()
        .id(id)
        .role(Role::Button)
        .aria_label(label)
        .test_support()
        // The title bar and the top row are window-drag areas: without this the pointer is over the drag area too and
        // Windows takes the press as a drag, so the click never arrives.
        .occlude()
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .gap(px(4.))
        .h(px(size.1))
        .rounded(px(4.))
        .text_color(p.fg(Fg::Muted).hsla());
    el = match size.0 {
        Some(w) => el.w(px(w)),
        None => el.px(px(6.)),
    };
    let el = el.child(content);
    match handler {
        Some(handler) => {
            let (click, invoke) = (handler.clone(), handler);
            let el = el
                .cursor_pointer()
                .hover(move |s| s.bg(hover))
                .on_click(move |_, window, cx| click(window, cx))
                .on_a11y_action(AccessibleAction::Click, move |_, window, cx| invoke(window, cx));
            match tip {
                Some(tip) => el.tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx)).into_any_element(),
                None => el.into_any_element(),
            }
        }
        None => el.opacity(0.45).into_any_element(),
    }
}

/// A 28 px ghost icon button at the kit's normal icon size (16 px). `handler` is `None` while there is nothing to do.
pub fn icon_button(
    id: &'static str,
    icon: IconName,
    label: &'static str,
    tip: &'static str,
    handler: Option<impl Fn(&mut Window, &mut App) + 'static>,
    cx: &App,
) -> AnyElement {
    let handler = handler.map(|h| Rc::new(h) as Handler);
    pressable(id, label, Some(tip.into()), handler, (Some(28.), 28.), KitIcon::new(icon).small(), cx)
}

/// The status bar's amber "⚠ n".
pub fn problems_item(count: usize, tip: &'static str, handler: impl Fn(&mut Window, &mut App) + 'static, cx: &App) -> AnyElement {
    let content = hstack()
        .gap(Space::S1)
        .align(Align::Center)
        .child(Glyph::new(Icon::Warning, Some(Intent::Caution), ""))
        .child(text(Text::Caption, ap_model::query::group_thousands(count)).intent(Intent::Caution));
    pressable("status-problems", "Problems", Some(tip.into()), Some(Rc::new(handler)), (None, 22.), content, cx)
}

/// The status bar's version: "0.5.0", which opens a popover with the update state, when it last checked, and a
/// Check for updates button.
pub fn version_item(updates: &Entity<Updates>) -> FlyoutButton {
    let updates = updates.clone();
    FlyoutButton::new("status-version", APP_VERSION).width(250.).tooltip("Apex version and updates").content(move |_, cx| {
        let u = updates.read(cx);
        let app = &u.app;
        let checking = app.state() == UpdateState::Checking;
        let check = Button::new("status-check-updates", if checking { "Checking…" } else { "Check for updates" })
            .size(ControlSize::Compact)
            .kind(ButtonKind::Secondary);
        let check = if checking {
            check.disabled("Checking…")
        } else {
            let updates = updates.clone();
            check.on_click(move |_, _, cx| updates.update(cx, |u, cx| u.check_now(false, cx)))
        };
        let last = crate::updates::last_checked_text(u.last_checked, chrono::Local::now());
        vstack()
            .gap(Space::S2)
            .child(
                hstack()
                    .gap(Space::S2)
                    .align(Align::Center)
                    .child(text(Text::Subhead, format!("Apex {APP_VERSION}")))
                    .child(text(Text::Caption, state_word(app)).fg(Fg::Muted)),
            )
            .child(text(Text::Caption, last).fg(Fg::Muted))
            .child(hstack().child(check))
            .into_any_element()
    })
}

/// The update state in a word or two, beside the version.
fn state_word(app: &updates::AppUpdater) -> String {
    match app.state() {
        UpdateState::UpToDate => "up to date".into(),
        UpdateState::Checking => "checking".into(),
        UpdateState::Idle => String::new(),
        UpdateState::CheckFailed => "couldn't check".into(),
        _ => app.menu_status(),
    }
}
