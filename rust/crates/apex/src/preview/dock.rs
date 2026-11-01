//! The Preview pane's chrome (C# `PreviewDockView`, AP-PREV-51, -53 to -57): "Preview", the subject picker, the
//! lock, ⤢ and ⧉ over the current preview, or one line saying why there's nothing to show. Docked it is a card in the
//! right column at 16:9 of the column (or the height the user gave it); in the Preview layout or its own window it
//! takes the room.

use titanium::preview_parts::CornerGrip;
use titanium::prelude::*;

use super::subjects::Kind;
use crate::chrome::layout::{self, Right};
use super::{Hub, text};
use crate::commands::Command;

/// What the corner grip says (AP-SHELL-28).
pub const GRIP_TIP: &str = "Drag to resize the preview's width and height together; double-click for 16:9";

/// The rows an anim's transport takes under its render.
const ANIM_TRANSPORT: f32 = 120.0;
/// The room a material's summary and a row of its slot cards take under its sphere.
const MATERIAL_SLOTS: f32 = 134.0;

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
        let mut row = hstack().pad_x(Space::S3).pad_y(Space::S1).gap(Space::S1).align(Align::Center).child(text(Text::Body, "Preview").fg(Fg::Default));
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

/// The docked preview's height as `DockView` draws it: folded to its header with nothing to render (AP-SHELL-26),
/// else the render's height and the transport under it (AP-PREV-57); `None` when it fills its place (floating,
/// maximized, a weapon's recoil preview (AP-PREV-03), or the Inspector tucked away). The column's dock slot is this
/// high, since the dock draws a pane in whatever room it is given.
pub(super) fn docked_height(h: &Hub, cx: &App) -> Option<f32> {
    let recoil = h.current.as_ref().is_some_and(|p| p.read(cx).kind == Kind::Weapon);
    let alone = matches!(h.frame.right.get(), Some(Right::PreviewOnly));
    if h.floating || h.maximized || recoil || alone {
        return None;
    }
    let Some(current) = h.current.as_ref() else { return Some(layout::PREVIEW_FOLDED) };
    // An anim's transport (the slider, the notetrack strip and the readout) goes under the render, not into it.
    // A material's summary and slots likewise (one row of cards; more scroll).
    let p = current.read(cx);
    let transport = match p.kind {
        Kind::Anim => ANIM_TRANSPORT,
        Kind::Material if !p.slots.is_empty() => MATERIAL_SLOTS,
        _ => 0.0,
    };
    Some(h.preview_height(cx) + transport)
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
        // A pane of the card around the right column; in its own window it is the card.
        let card = if h.floating { Card::new().holed() } else { Card::new().flat().holed() };
        // The header is a raised strip named "Preview", so the pane reads as its own place at a glance (issue #1).
        let card = card.child(panel(Surface::Raised).child(header)).child(divider()).child(body);
        let Some(card_height) = docked_height(h, cx) else { return card.grow().into_any_element() };
        let card = card.height(card_height);
        // Nothing to render: the row folds to its 36 px header (AP-SHELL-26).
        if h.current.is_none() {
            return card.into_any_element();
        }
        // The corner grip sizes the column's width and the preview's height together; a double-click goes back to
        // 16:9 (AP-PREV-57, AP-SHELL-28).
        let (width, height) = (h.right_width(cx), h.preview_height(cx));
        let (resize, release, reset) = (self.hub.clone(), self.hub.clone(), self.hub.clone());
        CornerGrip::new("preview-corner", width, height, card)
            .tooltip(GRIP_TIP)
            .on_resize(move |w, ht, _, cx| {
                resize.update(cx, |h, cx| h.drag_grip(w, ht, cx)).ok();
            })
            .on_release(move |_, cx| {
                release.update(cx, |h, cx| h.end_grip(cx)).ok();
            })
            .on_reset(move |_, cx| {
                reset.update(cx, |h, cx| h.reset_preview_height(cx)).ok();
            })
            .into_any_element()
    }
}
