//! The suggestion popup (suggest.rs says what it lists): a card hanging under the search box, or beside the search
//! dialog's fields, with one row per entry.
//!
//! The kit has no popup that hangs from a text box without taking its focus (its `Combobox` and `SuggestField` own
//! their input), so this draws the card from GPUI directly, with the kit's palette and tokens. It should move into the
//! kit as a component; until then this is the only file in Apex that styles with GPUI itself.
#![allow(
    clippy::disallowed_methods,
    reason = "stopgap (remaining.md #32): the popup is a kit component in all but where it lives; see the module docs"
)]

use std::rc::Rc;

use ap_model::query::group_thousands;
use titanium::actions::gpui::{
    AnyElement, App, InteractiveElement as _, IntoElement as _, MouseButton, ParentElement as _, Role,
    StatefulInteractiveElement as _, Styled as _, TestSupportExt as _, Window, deferred, div, px,
};
use titanium::prelude::*;

use super::suggest::{Entry, Suggestions};

/// What a click on an entry does: completes it.
pub type PickFn = Rc<dyn Fn(usize, &mut Window, &mut App)>;

/// The search box with its popup hung from it. The popup is placed against the box, so the two share a parent.
pub fn hang(search: impl IntoElement, popup: Option<AnyElement>) -> AnyElement {
    div().relative().child(search).children(popup).into_any_element()
}

/// Where a popup sits against the box it belongs to.
#[derive(Clone, Copy)]
pub enum Anchor {
    /// Under the box's bottom edge, as wide as the box.
    Below,
    /// At the top of the results beside the palette's side panel (its 330 px column less the 12 px of padding, then the
    /// 8 px margin and the 1 px rule), so the pills and fields stay clickable. Not deferred: the dialog's own layer
    /// swallows a deferred child.
    Beside,
}

/// The suggestion list as a popup over what is under it, for the element it hangs from.
pub fn popup(
    suggestions: &Suggestions,
    selected: usize,
    anchor: Anchor,
    pick: PickFn,
    cx: &App,
) -> AnyElement {
    let p = Theme::get(cx).palette;
    let rows = suggestions.entries.iter().enumerate().map(|(i, e)| row(i, e, i == selected, &p, pick.clone()));
    let more = (suggestions.more > 0).then(|| {
        hstack().pad_x(Space::S2).child(
            text(Text::Caption, format!("{} more. Keep typing to narrow them.", group_thousands(suggestions.more))).fg(Fg::Subtle),
        )
    });
    let list = panel(Surface::Overlay)
        .id("search-suggestions")
        .border(Border::Strong)
        .radius(Radius::Md)
        .pad_y(Space::S1)
        .child(hstack().pad_x(Space::S2).child(text(Text::Caption, suggestions.heading).fg(Fg::Subtle)))
        .children(rows)
        .children(more)
        .child(
            hstack().pad_x(Space::S2).pad_y(Space::S1).gap(Space::S3).child(text(Text::Micro, "↑↓ choose").fg(Fg::Subtle)).child(
                text(Text::Micro, "Tab complete").fg(Fg::Subtle),
            ).child(text(Text::Micro, "Esc close").fg(Fg::Subtle)),
        );
    let mut place = div().absolute().left_0().occlude().shadow_md().rounded(px(6.));
    place = match anchor {
        Anchor::Below => place.right_0().top_full().mt(px(2.)),
        Anchor::Beside => place.left(px(339.)).w(px(420.)).top_0(),
    };
    match anchor {
        Anchor::Below => deferred(place.child(list)).into_any_element(),
        Anchor::Beside => deferred(place.child(list)).with_priority(1_000_000).into_any_element(),
    }
}

fn row(
    index: usize,
    entry: &Entry,
    selected: bool,
    p: &titanium::theme::Palette,
    pick: PickFn,
) -> AnyElement {
    let label = text(Text::MonoSmall, entry.label.clone());
    let label = if entry.prefix { label.intent(Intent::Accent) } else { label };
    let hover = p.hover.hsla();
    let mut row = div()
        .id(("search-suggestion", index))
        .role(Role::ListItem)
        .aria_label(format!("{} {}", entry.label, entry.detail))
        .aria_selected(selected)
        .test_support()
        .flex()
        .items_center()
        .gap(px(8.))
        .h(px(26.))
        .px(px(8.))
        .cursor_pointer()
        .hover(move |s| s.bg(hover))
        // The press must not take the caret out of the box.
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .on_click(move |_, window, cx| {
            cx.stop_propagation();
            pick(index, window, cx);
        })
        .child(div().flex_none().child(label))
        .child(hstack().grow().child(text(Text::Caption, entry.detail.clone()).fg(Fg::Subtle).truncate()))
        .children(entry.count.map(|n| text(Text::Caption, group_thousands(n)).fg(Fg::Subtle)))
        .children(selected.then(|| Kbd::new("Tab")));
    if selected {
        row = row.bg(p.accent.with_alpha(0.15).hsla()).border_l_2().border_color(p.accent.hsla());
    }
    row.into_any_element()
}

