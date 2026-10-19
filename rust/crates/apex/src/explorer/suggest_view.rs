//! The suggestion popup (suggest.rs says what it lists), drawn by Titanium's `SuggestPopup`: a card hanging under the
//! search box, or beside the search dialog's fields, with one row per entry. The box keeps the keyboard.

use std::rc::Rc;

use titanium::prelude::*;

use super::suggest::Suggestions;

/// What a click on an entry does: completes it.
pub type PickFn = Rc<dyn Fn(usize, &mut Window, &mut App)>;

/// The search box with its popup hung from it. The popup is placed against the box, so the two share a parent.
pub fn hang(search: impl IntoElement, popup: Option<AnyElement>) -> AnyElement {
    titanium::prelude::hang(search, popup)
}

/// Where a popup sits against the box it belongs to.
#[derive(Clone, Copy)]
pub enum Anchor {
    /// Under the box's bottom edge, as wide as the box.
    Below,
    /// At the top of the results beside the palette's side panel (its 330 px column less the 12 px of padding, then the
    /// 8 px margin and the 1 px rule), so the pills and fields stay clickable.
    Beside,
}

/// The suggestion list as a popup over what is under it, for the element it hangs from.
pub fn popup(suggestions: &Suggestions, selected: usize, anchor: Anchor, pick: PickFn, _: &App) -> AnyElement {
    let entries = suggestions.entries.iter().map(|e| SuggestEntry {
        label: e.label.clone().into(),
        detail: e.detail.clone().into(),
        count: e.count,
        prefix: e.prefix,
    });
    let anchor = match anchor {
        Anchor::Below => SuggestAnchor::Below,
        Anchor::Beside => SuggestAnchor::Beside { left: 339., width: 420. },
    };
    SuggestPopup::new("search-suggestions", suggestions.heading)
        .entries(entries)
        .selected(selected)
        .more(suggestions.more)
        .anchor(anchor)
        .on_pick(move |i, window, cx| pick(i, window, cx))
        .into_any_element()
}
