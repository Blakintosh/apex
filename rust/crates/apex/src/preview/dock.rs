//! The Preview pane's chrome (C# `PreviewDockView`, AP-PREV-51, -53 to -57): "Preview", the subject picker, the
//! lock, the rendering options (…, new in the port), ⤢ and ⧉ over the current preview, or one line saying why there's nothing to show. It fills the room it is
//! given: the Preview row at the top of the left column (16:9 of the column, or the height the user gave it), the
//! whole column in the Preview layout, or its own window.

use titanium::prelude::*;

use super::subjects::Kind;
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
        let stock = h.active_stock(cx);
        let label: SharedString = match (h.locked_name(), h.subject.and_then(|i| h.subjects.get(i))) {
            (Some(name), _) => name.to_owned().into(),
            (None, Some(s)) => s.label.clone().into(),
            (None, None) if !has_tab => "".into(),
            (None, None) if stock.is_some() => text::stock_label(stock.as_ref().is_some_and(|o| o.loading)).into(),
            (None, None) if has_install => text::LABEL_NOTHING.into(),
            (None, None) => text::LABEL_NO_INSTALL.into(),
        };
        // A pane header matching Assets, Filters and the 36 px tab strip (35 px + 1 px hairline = 36 px).
        let mut row = pane_header().child(text(Text::BodyStrong, "Preview"));
        // Off (issue #1): the header says so and offers the way back; nothing else applies.
        if h.off {
            let hub_on = self.hub.clone();
            let tip = text::tip(Command::ShowPreview);
            return row.child(text(Text::Body, text::OFF_LABEL).fg(Fg::Muted)).child(spacer()).child(
                Button::new("preview-on", text::TURN_ON).size(ControlSize::Compact).tooltip(tip).on_click(move |_, window, cx| {
                    hub_on.update(cx, |h, cx| h.set_off(false, window, cx)).ok();
                }),
            );
        }
        if has_tab {
            if h.subjects.len() > 1 && h.locked_name().is_none() {
                let entries = h
                    .subjects
                    .iter()
                    .enumerate()
                    .map(|(i, s)| {
                        let hub = self.hub.clone();
                        MenuEntry::item(s.label.clone(), move |window, cx| {
                            hub.update(cx, |h, cx| h.choose(i, window, cx)).ok();
                        })
                        .detail(s.name.clone())
                        .radio(Some(i) == h.subject)
                    })
                    .collect();
                row = row.child(hstack().pad_x(Space::S1).child(MenuButton::new("preview-subject", label, entries).outlined().size(ControlSize::Compact)));
            } else {
                // One subject: no choice to make, so it is quiet words, set as far from the title as the chip is.
                row = row.child(hstack().grow().align(Align::Center).pad_x(Space::S1).child(text(Text::Body, label).fg(Fg::Muted).truncate()));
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
            } else if !locked && h.current.as_ref().is_some_and(|p| p.read(cx).kind == Kind::Weapon) {
                // A weapon's recoil preview belongs to its tab (AP-PREV-54).
                lock = lock.disabled("A weapon's recoil preview stays with its tab");
            }
            row = row.child(lock);
        }
        let hub_off = self.hub.clone();
        row = row.child(IconButton::new("preview-off", Icon::EyeOff, text::tip_off()).on_click(move |_, window, cx| {
            hub_off.update(cx, |h, cx| h.set_off(true, window, cx)).ok();
        }));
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
                let empty: SharedString = if h.off {
                    text::EMPTY_OFF.into()
                } else if h.active.is_none() {
                    text::EMPTY_NO_TAB.into()
                } else if let Some(origin) = h.active_stock(cx) {
                    text::stock_empty(origin.loading, !origin.problem.is_empty(), &origin.kind()).into()
                } else if h.has_install(cx) {
                    text::EMPTY_NOTHING.into()
                } else {
                    text::EMPTY_NO_INSTALL.into()
                };
                vstack().pad(Space::S4).align(Align::Center).child(text(Text::Caption, empty).fg(Fg::Subtle)).into_any_element()
            }
        };
        // A pane of the left column; in its own window it is the card. Its header sits straight on the card's plate
        // (no raised strip, matching Assets and Filters) with a hairline under it. It takes the room its row gives it:
        // the row's height is the window's to decide, never the subject's, so opening an asset moves nothing.
        let card = if h.floating { Card::new().holed() } else { Card::new().flat().holed() };
        card.child(header).child(divider()).child(body).grow().into_any_element()
    }
}
