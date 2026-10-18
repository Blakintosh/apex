//! The title bar's update chip and its flyout (AP-UPD-11..13), the Help menu's Updates lines (AP-UPD-09, AP-UPD-10), and
//! What's new and About (AP-SHELL-08, AP-SHELL-37). Every word of the update states comes from the `updates` reducer,
//! which holds the C# copy.

use titanium::prelude::*;
use updates::{Block, BlockKind, UpdateEvent, UpdateState};

use crate::updates::{APP_VERSION, Notes, Updates, UpdatesEvent};

/// A click handler that sends `event` to Apex's updater.
fn send<E: ?Sized>(updates: &Entity<Updates>, event: fn() -> UpdateEvent) -> impl Fn(&E, &mut Window, &mut App) + 'static {
    let updates = updates.clone();
    move |_, _, cx| updates.update(cx, |u, cx| u.event(event(), cx))
}

#[allow(clippy::cast_possible_truncation, reason = "a download's fraction, 0 to 1")]
fn fraction(value: f64) -> f32 {
    value as f32
}

/// The flyout is 320 px wide (AP-UPD-12).
const FLYOUT_WIDTH: f32 = 320.;

/// Apex's update chip, while there is an update for the user (downloading, ready, installing on close, installed,
/// failed).
pub fn chip(updates: &Entity<Updates>, cx: &App) -> Option<UpdateChip> {
    let u = updates.read(cx);
    let app = &u.app;
    if !app.is_shown() {
        return None;
    }
    let glyph = if app.is_failed() {
        (Icon::Warning, Some(Intent::Caution))
    } else {
        (Icon::Download, app.is_pending().then_some(Intent::Accent))
    };
    let (open_handle, content_handle) = (updates.clone(), updates.clone());
    Some(
        UpdateChip::new("update-chip", app.chip_text())
            .glyph(glyph.0, glyph.1)
            .tooltip(app.title())
            .flyout_width(FLYOUT_WIDTH)
            .open(u.open)
            .on_open_change(move |open, _, cx| open_handle.update(cx, |u, cx| u.set_open(open, cx)))
            .content(move |_, cx| flyout(&content_handle, cx).into_any_element()),
    )
}

fn flyout(updates: &Entity<Updates>, cx: &mut App) -> impl IntoElement {
    let app = updates.read(cx).app.clone();
    let state = app.state();
    let header = hstack()
        .gap(Space::S2)
        .children(app.is_failed().then(|| Glyph::new(Icon::Warning, Some(Intent::Caution), "Failed")))
        .child(
            vstack()
                .gap(Space::S0_5)
                .child(text(Text::Subhead, app.title()))
                .children((!app.detail().is_empty()).then(|| text(Text::Caption, app.detail()).fg(Fg::Muted))),
        );
    let progress = (state == UpdateState::Downloading).then(|| ProgressLine::new(app.progress().map(fraction)));
    let notes = app.has_release_link().then(|| {
        let page = app.release().map(|r| r.page_url.clone()).unwrap_or_default();
        vstack()
            .gap(Space::S0_5)
            .children((!app.notes().is_empty()).then(|| text(Text::Caption, app.notes().to_string()).fg(Fg::Muted)))
            .child(
                hstack().child(
                    Button::new("update-notes", "Release notes")
                        .kind(ButtonKind::Ghost)
                        .size(ControlSize::Compact)
                        .on_click(move |_, _, cx| cx.open_url(&page)),
                ),
            )
    });
    let blocked =
        app.is_install_blocked().then(|| text(Text::Caption, app.blocked_reason().unwrap_or("").to_string()).fg(Fg::Muted));
    let actions = app.has_actions().then(|| {
        let installer = app.has_installer_link().then(|| {
            let url = app.installer_url().unwrap_or("").to_string();
            Button::new("update-installer", app.installer_link_text())
                .kind(ButtonKind::Ghost)
                .size(ControlSize::Compact)
                .on_click(move |_, _, cx| open_release_link(cx, &url))
        });
        let why = app.blocked_reason().map(str::to_string);
        let gate = |b: Button| match (&why, app.install_enabled()) {
            (_, true) => b,
            (Some(reason), false) => b.disabled(reason.clone()),
            (None, false) => b.busy(true),
        };
        let restart = {
            let updates = updates.clone();
            move |_: &_, _: &mut Window, cx: &mut App| updates.update(cx, |_, cx| cx.emit(UpdatesEvent::Restart))
        };
        hstack()
            .gap(Space::S2)
            .align(Align::Center)
            .children(installer)
            .child(spacer())
            .children(app.can_retry().then(|| Button::new("update-retry", "Retry").on_click(send(updates, || UpdateEvent::Retry))))
            .children((state == UpdateState::Ready).then(|| {
                gate(Button::new("update-on-close", "Install on close")).on_click(send(updates, || UpdateEvent::InstallOnClose(true)))
            }))
            .children((state == UpdateState::InstallOnClose).then(|| {
                Button::new("update-not-on-close", "Don't install on close").on_click(send(updates, || UpdateEvent::InstallOnClose(false)))
            }))
            .children(matches!(state, UpdateState::Ready | UpdateState::InstallOnClose).then(|| {
                gate(Button::new("update-install", "Install now").kind(ButtonKind::Primary))
                    .on_click(send(updates, || UpdateEvent::InstallNow))
            }))
            .children((state == UpdateState::Installed).then(|| {
                Button::new("update-restart", "Restart now").kind(ButtonKind::Primary).on_click(restart)
            }))
    });
    vstack().gap(Space::S3).child(header).children(progress).children(notes).children(blocked).children(actions)
}

/// Only an https address opens from an update's links (AP-UPD-13).
pub fn is_https(url: &str) -> bool {
    url.get(..8).is_some_and(|scheme| scheme.eq_ignore_ascii_case("https://"))
}

/// Opens an update's link in the browser, when it is https.
fn open_release_link(cx: &mut App, url: &str) {
    if is_https(url) {
        cx.open_url(url);
    }
}

/// The Updates submenu of Help (AP-UPD-09, AP-UPD-10). Its lines are drawn live, so they follow the updater while
/// the menu stays open: the status line (a glyph, the full reason as its tooltip, and the flyout while there is an
/// update) and Check now (Retry after a failure), which gives way to the status line while there is an update.
pub fn menu(updates: &Entity<Updates>, cx: &App) -> MenuEntry {
    let mut entries = vec![status_line(updates.clone())];
    if updates.read(cx).app.shows_check_now() {
        entries.push(check_line(updates.clone()));
    }
    MenuEntry::submenu("Updates", entries)
}

/// The status line: a click opens the flyout while there is an update, and otherwise closes the menu.
fn status_line(updates: Entity<Updates>) -> MenuEntry {
    MenuEntry::element(false, move |_, cx| {
        let app = &updates.read(cx).app;
        // A warning carries the whole reason as its tooltip (a failed check); an arrow marks an update under way.
        let glyph = if app.menu_shows_warning() {
            Some(Glyph::new(Icon::Warning, Some(Intent::Caution), app.menu_status_tip().unwrap_or("")))
        } else if app.menu_shows_arrow() {
            Some(Glyph::new(Icon::Download, None, ""))
        } else if app.state() == UpdateState::UpToDate {
            Some(Glyph::new(Icon::Check, Some(Intent::Positive), ""))
        } else {
            None
        };
        let label = if app.is_shown() {
            let updates = updates.clone();
            Button::new("update-status", app.menu_status())
                .kind(ButtonKind::Ghost)
                .size(ControlSize::Compact)
                .on_click(move |_, _, cx| updates.update(cx, |u, cx| u.set_open(true, cx)))
                .into_any_element()
        } else {
            text(Text::Body, app.menu_status()).into_any_element()
        };
        hstack().gap(Space::S2).align(Align::Center).children(glyph).child(label).into_any_element()
    })
}

/// Check now, or Retry after a failed check. A click keeps the menu open, and the line says Checking… meanwhile.
fn check_line(updates: Entity<Updates>) -> MenuEntry {
    let confirm = updates.clone();
    MenuEntry::element(true, move |_, cx| {
        let app = &updates.read(cx).app;
        let button = Button::new("update-check-now", app.check_now_text()).kind(ButtonKind::Ghost).size(ControlSize::Compact);
        let button = if app.check_now_enabled() {
            let updates = updates.clone();
            button.on_click(move |_, _, cx| updates.update(cx, |u, cx| u.check_now(false, cx)))
        } else {
            button.disabled("Checking…")
        };
        hstack().child(button).into_any_element()
    })
    // Enter on the line checks too, and leaves the menu open (AP-UPD-10).
    .on_confirm(move |_, cx| {
        if confirm.read(cx).app.check_now_enabled() {
            confirm.update(cx, |u, cx| u.check_now(false, cx));
        }
    })
}

// ── What's new and About ─────────────────────────────────────────────────────────────────────────────────────────

/// The notes' inline marks removed for plain text: `**bold**`, `__bold__`, backticks and `[text](url)`.
pub fn plain(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(c) = rest.chars().next() {
        if c == '['
            && let Some(close) = rest.find("](")
            && let Some(end) = rest[close..].find(')')
        {
            out.push_str(&rest[1..close]);
            rest = &rest[close + end + 1..];
            continue;
        }
        if rest.starts_with("**") || rest.starts_with("__") {
            rest = &rest[2..];
            continue;
        }
        if c == '`' {
            rest = &rest[1..];
            continue;
        }
        out.push(c);
        rest = &rest[c.len_utf8()..];
    }
    out
}

fn block(b: &Block) -> AnyElement {
    match b.kind {
        BlockKind::Heading => text(Text::BodyStrong, plain(&b.text)).into_any_element(),
        BlockKind::Paragraph => text(Text::Body, plain(&b.text)).fg(Fg::Muted).into_any_element(),
        BlockKind::Bullet => hstack()
            .gap(Space::S2)
            .child(text(Text::Body, "•").fg(Fg::Subtle))
            .child(vstack().grow().child(text(Text::Body, plain(&b.text))))
            .into_any_element(),
    }
}

/// The popup's width and where its corner sits: under the mark at the window's top-left (AP-SHELL-37).
pub const POPUP_WIDTH: f32 = 420.;
pub const POPUP_AT: (f32, f32) = (8., 36.);

/// The notes' scroll area is this high at most (`ListHeight::Tall`, 380).
#[cfg(test)]
pub const NOTES_HEIGHT: f32 = 380.;

/// The link to every release shows once real notes did, and only for an https address (0.4.4's `HasWhatsNewUrl`).
pub fn shows_link(state: &Notes) -> bool {
    matches!(state, Notes::Shown { https: true, .. })
}

/// The loading line, the reason, or the notes themselves.
fn notes_body(state: &Notes) -> AnyElement {
    match state {
        Notes::Idle | Notes::Loading => text(Text::Caption, "Loading the release notes…").fg(Fg::Muted).into_any_element(),
        Notes::Failed(sentence) => text(Text::Caption, sentence.clone()).fg(Fg::Muted).into_any_element(),
        Notes::Shown { blocks, .. } => vstack()
            .scroll("whats-new-notes")
            .max_height(ListHeight::Tall)
            .gap(Space::S2)
            .children(blocks.iter().map(block))
            .into_any_element(),
    }
}

/// What's new for this version as the card under the mark: "What's new in <version>", the notes (or "Loading the
/// release notes…" or the reason), and a link to every release (https only).
pub fn whats_new_card(updates: &Entity<Updates>, cx: &App) -> AnyElement {
    let state = updates.read(cx).notes.clone();
    let page = updates.read(cx).releases_page();
    let link = shows_link(&state).then(|| {
        hstack().child(
            Button::new("whats-new-all", "All release notes on GitHub")
                .kind(ButtonKind::Link)
                .size(ControlSize::Compact)
                .on_click(move |_, _, cx| open_release_link(cx, &page)),
        )
    });
    vstack()
        .gap(Space::S2)
        .child(text(Text::Subhead, format!("What's new in {APP_VERSION}")))
        .child(notes_body(&state))
        .children(link)
        .into_any_element()
}

/// About Apex under the mark: "Apex <version>" and what it replaces.
pub fn about_card() -> AnyElement {
    vstack()
        .gap(Space::S1)
        .child(text(Text::Subhead, format!("Apex {APP_VERSION}")))
        .child(text(Text::Caption, ABOUT_LINE).fg(Fg::Muted))
        .into_any_element()
}

/// About's second line.
pub const ABOUT_LINE: &str = "Replaces the Asset Property Editor in the Black Ops III mod tools.";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ap_shell_37_inline_marks_are_dropped_from_the_notes() {
        assert_eq!(plain("**Faster** `Ctrl+P` and [a link](https://x.y/z) end"), "Faster Ctrl+P and a link end");
        assert_eq!(plain("a [b] c"), "a [b] c");
        assert_eq!(plain("__bold__"), "bold");
    }

    #[test]
    fn ap_upd_13_only_https_links_open() {
        assert!(is_https("https://github.com/Blakintosh/apex/releases/tag/v1.3.0"));
        assert!(is_https("HTTPS://github.com/x"));
        for not in ["http://github.com/x", "file:///C:/x.exe", "javascript:alert(1)", "https:/x", "", "ftp://x"] {
            assert!(!is_https(not), "{not}");
        }
    }

    #[test]
    fn ap_upd_12_the_flyout_is_320_wide() {
        assert_eq!(FLYOUT_WIDTH, 320.);
    }

    #[test]
    fn ap_shell_37_the_release_link_shows_for_https_notes_only() {
        let shown = |https| Notes::Shown { blocks: Vec::new(), url: "x".into(), https };
        assert!(shows_link(&shown(true)));
        assert!(!shows_link(&shown(false)));
        assert!(!shows_link(&Notes::Loading));
        assert!(!shows_link(&Notes::Failed("no".into())));
    }

    #[test]
    fn ap_shell_37_and_08_the_popups_are_420_wide_and_say_what_0_4_4_says() {
        assert_eq!(POPUP_WIDTH, 420.);
        assert_eq!(NOTES_HEIGHT, 380.);
        assert_eq!(ABOUT_LINE, "Replaces the Asset Property Editor in the Black Ops III mod tools.");
    }
}
