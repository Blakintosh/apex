//! The Preview pane's chrome (C# `PreviewDockView`, AP-PREV-51, -53 to -57): "Preview", the subject picker, the
//! lock, ⤢ and ⧉ over the current preview, or one line saying why there's nothing to show. Docked it is a card in the
//! right column at 16:9 of the column (or the height the user gave it); in the Preview layout or its own window it
//! takes the room.

use titanium::prelude::*;

use super::{Hub, text};
use crate::commands::Command;

pub struct DockView {
    hub: WeakEntity<Hub>,
}

impl DockView {
    pub fn new(hub: WeakEntity<Hub>) -> DockView {
        DockView { hub }
    }
}

/// A toggle command's name for what it will do now (C# `OnOrOffName`).
fn on_or_off(command: Command, on: bool) -> &'static str {
    let info = command.info();
    if on { info.on_name.unwrap_or(info.name) } else { info.name }
}

impl DockView {
    fn header(&self, hub: &Entity<Hub>, cx: &mut Context<Self>) -> impl IntoElement {
        let h = hub.read(cx);
        let has_tab = h.active.is_some();
        let has_install = h.has_install(cx);
        let label: SharedString = match (h.locked_name(), h.subject.and_then(|i| h.subjects.get(i))) {
            (Some(name), _) => name.to_owned().into(),
            (None, Some(s)) => s.label.clone().into(),
            (None, None) if !has_tab => "".into(),
            (None, None) if has_install => text::LABEL_NOTHING.into(),
            (None, None) => text::LABEL_NO_INSTALL.into(),
        };
        let mut row = hstack().pad_x(Space::S3).pad_y(Space::S1).gap(Space::S1).align(Align::Center).child(text(Text::Body, "Preview").fg(Fg::Subtle));
        if has_tab {
            if h.subjects.len() > 1 && h.locked_name().is_none() {
                let entries = h
                    .subjects
                    .iter()
                    .enumerate()
                    .map(|(i, s)| {
                        let hub = self.hub.clone();
                        MenuEntry::item(format!("{}  ·  {}", s.label, s.name), move |window, cx| {
                            hub.update(cx, |h, cx| h.choose(i, window, cx)).ok();
                        })
                        .checked(Some(i) == h.subject)
                    })
                    .collect();
                row = row.child(MenuButton::new("preview-subject", label, entries));
            } else {
                row = row.child(text(Text::Body, label).fg(Fg::Muted).truncate());
            }
        }
        row = row.child(spacer());
        if has_tab {
            let (locked, tip) = match h.locked_name() {
                Some(name) => (true, text::locked_tip(name)),
                None => (false, text::LOCK_TIP.to_owned()),
            };
            let hub_l = self.hub.clone();
            let mut lock = IconButton::new("preview-lock", if locked { Icon::Lock } else { Icon::Unlock }, tip)
                .on_click(move |_, window, cx| {
                    hub_l.update(cx, |h, cx| h.toggle_lock(window, cx)).ok();
                });
            if !locked && h.current.is_none() {
                lock = lock.disabled("Nothing to lock");
            }
            row = row.child(lock);
        }
        if !h.floating {
            let hub_m = self.hub.clone();
            row = row.child(
                IconButton::new("preview-maximize", if h.maximized { Icon::Restore } else { Icon::Maximize }, on_or_off(Command::MaximizePreview, h.maximized))
                    .on_click(move |_, window, cx| {
                        hub_m.update(cx, |h, cx| h.toggle_maximized(window, cx)).ok();
                    }),
            );
        }
        let hub_f = self.hub.clone();
        row.child(IconButton::new("preview-popout", Icon::PopOut, on_or_off(Command::PreviewWindow, h.floating)).on_click(move |_, window, cx| {
            hub_f.update(cx, |h, cx| h.toggle_floating(window, cx)).ok();
        }))
    }
}

impl Render for DockView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(hub) = self.hub.upgrade() else { return vstack().into_any_element() };
        let header = self.header(&hub, cx).into_any_element();
        let h = hub.read(cx);
        let body = match &h.current {
            Some(pane) => vstack().grow().pad(Space::S2).child(pane.clone()).into_any_element(),
            None => {
                let empty = if h.active.is_none() {
                    text::EMPTY_NO_TAB
                } else if h.has_install(cx) {
                    text::EMPTY_NOTHING
                } else {
                    text::EMPTY_NO_INSTALL
                };
                vstack().pad(Space::S4).align(Align::Center).child(text(Text::Caption, empty).fg(Fg::Subtle)).into_any_element()
            }
        };
        let fill = h.floating || h.maximized;
        let mut card = Card::new().holed().child(header).child(body);
        if fill {
            card = card.grow();
        } else if h.current.is_some() {
            let saved = crate::persist::settings::snapshot(cx);
            card = card.height(saved.restored_preview_height(f64::from(Width::Sidebar.px())) as f32);
        }
        card.into_any_element()
    }
}
