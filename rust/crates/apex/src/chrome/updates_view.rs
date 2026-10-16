//! The title bar's update chip and its flyout (AP-UPD-11..13), the Help menu's Updates lines (AP-UPD-09, AP-UPD-10), and
//! What's new and About (AP-SHELL-08, AP-SHELL-37). Every word of the update states comes from the `updates` reducer,
//! which holds the C# copy.

use titanium::overlay::open_dialog;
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
                .on_click(move |_, _, cx| cx.open_url(&url))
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

/// The Updates lines of the Help menu: how the last check went (clicking it opens the chip's flyout while there is
/// one), and Check now (Retry after a failure), which gives way to the status line while there is an update.
pub fn menu(updates: &Entity<Updates>, cx: &App) -> MenuEntry {
    let app = &updates.read(cx).app;
    let mut entries = Vec::new();
    let status = {
        let updates = updates.clone();
        let shown = app.is_shown();
        MenuEntry::item(app.menu_status(), move |_, cx| {
            if shown {
                updates.update(cx, |u, cx| u.set_open(true, cx));
            }
        })
        .checked(app.state() == UpdateState::UpToDate)
    };
    entries.push(status);
    if app.shows_check_now() {
        let updates = updates.clone();
        let item = MenuEntry::item(app.check_now_text(), move |_, cx| updates.update(cx, |u, cx| u.check_now(false, cx)));
        entries.push(item.disabled((!app.check_now_enabled()).then_some("Checking…")));
    }
    MenuEntry::submenu("Updates", entries)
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

/// What the dialog's body shows for the notes in `state`.
fn notes_body(state: &Notes) -> AnyElement {
    match state {
        Notes::Idle | Notes::Loading => text(Text::Body, "Loading the release notes…").fg(Fg::Muted).into_any_element(),
        Notes::Failed(sentence) => text(Text::Body, sentence.clone()).fg(Fg::Muted).into_any_element(),
        Notes::Shown { blocks, .. } => vstack()
            .scroll("whats-new-notes")
            .max_height(ListHeight::Medium)
            .gap(Space::S2)
            .children(blocks.iter().map(block))
            .into_any_element(),
    }
}

/// Opens What's new for this version: "What's new in <version>", the notes (or "Loading the release notes…" or the
/// reason), and a link to every release (https only). `on_close` runs when the user closes it.
pub fn open_whats_new(
    updates: &Entity<Updates>,
    window: &mut Window,
    cx: &mut App,
    on_close: impl Fn(&mut Window, &mut App) + 'static,
) {
    let on_close = std::rc::Rc::new(on_close);
    let updates = updates.clone();
    open_dialog(window, cx, move |_, cx| {
        let state = updates.read(cx).notes.clone();
        let page = updates.read(cx).releases_page();
        let link = Button::new("whats-new-all", "All release notes on GitHub")
            .kind(ButtonKind::Ghost)
            .size(ControlSize::Compact)
            .on_click(move |_, _, cx| cx.open_url(&page));
        let closed = on_close.clone();
        DialogSpec::message(format!("What's new in {APP_VERSION}"), notes_body(&state), "Close")
            .status(link)
            .on_close(move |window, cx| closed(window, cx))
    });
}

/// About Apex: "Apex <version>" and what it replaces.
pub fn open_about(window: &mut Window, cx: &mut App) {
    open_dialog(window, cx, |_, _| {
        DialogSpec::message(
            format!("Apex {APP_VERSION}"),
            text(Text::Body, "Replaces the Asset Property Editor in the Black Ops III mod tools."),
            "Close",
        )
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ap_shell_37_inline_marks_are_dropped_from_the_notes() {
        assert_eq!(plain("**Faster** `Ctrl+P` and [a link](https://x.y/z) end"), "Faster Ctrl+P and a link end");
        assert_eq!(plain("a [b] c"), "a [b] c");
        assert_eq!(plain("__bold__"), "bold");
    }
}
