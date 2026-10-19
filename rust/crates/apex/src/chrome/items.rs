//! The status bar's version control: "0.5.0", which opens a popover with the update state.

use titanium::prelude::*;
use updates::UpdateState;

use crate::updates::{APP_VERSION, Updates};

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
