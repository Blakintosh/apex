//! How the image view, a material's slots and the recoil preview draw (C# `PreviewPaneView.axaml`, AP-PREV-09, -10,
//! -14, -16, -17, -63 to -68): the image flat over its checkerboard with the channel pills and the info line under it;
//! the slots as cards that wrap; and the recoil preview — the render with the spray overlay on it, the module's line,
//! Fire / Hip | ADS / Reset, and the last burst's readout — with the module's question as a card on the render.

use ap_ext::sim::readout;
use titanium::preview_parts::{ChannelPills, CheckerImage, HoldButton, HoldScope, ImageTile, ImageTiles, SprayOverlay};
use titanium::prelude::*;
use viewport::viewport;

use ap_render::preview::image::ChannelMode;
use super::pane::Pane;
use super::text;
use crate::commands::{Command, act};

impl Pane {
    /// The image view (AP-PREV-09 to -11).
    pub(super) fn image_element(&self, cx: &mut Context<Self>) -> AnyElement {
        let Some(view) = &self.image else { return vstack().into_any_element() };
        let mut frame = ViewportFrame::new("preview-image").body(CheckerImage::new("preview-image-bitmap", view.shown.clone()).margin(10.).down_only());
        if self.loading_shown {
            frame = frame.center(OverlayText::new(self.loading_text.clone()).fg(Fg::Muted));
        } else if let Some(e) = &self.error {
            frame = frame.center(OverlayText::new(e.clone()).lines(4));
        }
        let this = cx.entity();
        let options = ChannelMode::ALL.iter().map(|m| (SharedString::from(m.pill().0), SharedString::from(m.pill().1))).collect();
        let selected = ChannelMode::ALL.iter().position(|m| *m == view.mode).unwrap_or(0);
        let pills = ChannelPills::new("preview-channels", "Channel", options, selected).on_pick(move |i, _, cx| {
            this.update(cx, |p, cx| p.set_channel(ChannelMode::ALL[i], cx));
        });
        let info = view.info.clone().unwrap_or_default();
        vstack()
            .fill()
            .gap(Space::S2)
            .child(vstack().grow().child(frame))
            .child(hstack().gap(Space::S3).align(Align::Center).child(pills).child(spacer()).child(text(Text::MonoSmall, info.clone()).fg(Fg::Subtle).truncate().tooltip(info)))
            .into_any_element()
    }

    /// A material's slots: cards that wrap, scrolling past 128 px (AP-PREV-14, -16).
    pub(super) fn slots_element(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if self.slots.is_empty() {
            return None;
        }
        let tiles = self
            .slots
            .iter()
            .enumerate()
            .map(|(i, s)| {
                let hub = self.hub.clone();
                let name = s.name.clone();
                let mut tile = ImageTile::new(("preview-slot", i), s.label.clone(), s.name.clone(), s.status.clone()).image(s.thumb.clone()).tooltip(s.tip()).disabled(!s.can_open);
                if s.can_open {
                    let doc = self.document.clone();
                    tile = tile.on_click(move |_, window, cx| {
                        let Some(id) = doc.read(cx).store.find_typed("image", &name) else { return };
                        let Some(bench) = hub.upgrade().and_then(|h| h.read(cx).bench.upgrade()) else { return };
                        bench.update(cx, |b, cx| b.open_asset(id, true, window, cx));
                    });
                }
                tile
            })
            .collect();
        let _ = cx;
        Some(ImageTiles::new("preview-slots", tiles).into_any_element())
    }

    /// The recoil preview (AP-PREV-63 to -68).
    #[allow(clippy::too_many_lines, reason = "one layout: the render with its overlay and card, the line, the controls, the readout")]
    pub(super) fn recoil_element(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let Some(r) = &self.recoil else { return vstack().into_any_element() };
        let hub = self.hub.upgrade();
        let ext_id = r.request.as_ref().map(|q| q.extension.id.clone());
        let question = hub.as_ref().zip(ext_id.as_ref()).and_then(|(h, id)| {
            h.read(cx).question_for(id).map(|q| (q.question.clone(), q.details))
        });
        let fov = self.shared.borrow().session.fov;
        let this = cx.entity();
        // The render, the spray over it, the chips and pills.
        let trace = &r.trace;
        let trail: Vec<(f32, f32)> = (0..trace.trail_count()).map(|i| trace.trail_point(i)).map(|p| (p[0], p[1])).collect();
        let dots: Vec<(f32, f32)> = (0..trace.dot_count()).map(|i| trace.dot(i)).map(|p| (p[0], p[1])).collect();
        let overlay = SprayOverlay::new("preview-spray", fov).trail(trail).dots(dots).show_spray(trace.view_supported());
        let mut body = hstack().fill();
        if let Some(v) = &self.view {
            let input = this.clone();
            body = body.child(viewport(&v.handle).focus(&self.focus_view).on_input(move |e, _, cx| input.update(cx, |p, cx| p.input(e, cx))));
        }
        let mut frame = ViewportFrame::new("preview-recoil").body(body.child(overlay));
        if self.view.is_some() && self.caption.is_some() {
            frame = frame.top_left(self.lighting_chip());
        }
        if let Some(recovering) = &self.recovering {
            frame = frame.center(OverlayText::new(recovering.clone()).fg(Fg::Muted));
        }
        if self.loading_shown {
            frame = frame.bottom_left(OverlayText::new(self.loading_text.clone()));
        }
        if !self.loading_shown
            && let Some(e) = &self.error
        {
            let tip = r.error_detail.clone().unwrap_or_else(|| e.clone());
            frame = frame.bottom_left(OverlayText::new(e.clone()).lines(3).tooltip("preview-recoil-error", tip));
        }
        if let Some(c) = &self.caption {
            frame = frame.bottom_left(OverlayText::new(c.clone()).mono().lines(2).tooltip("preview-caption", c.clone()));
        }
        if !self.warnings.is_empty() {
            frame = frame.bottom_right(OverlayText::new(text::warnings(self.warnings.len())).mono().tooltip("preview-warnings", text::warnings_tip(&self.warnings)));
        }
        if let (Some((q, details)), Some(id)) = (&question, &ext_id) {
            let (load, dont, more) = (hub.clone(), hub.clone(), hub.clone());
            let (id1, id2, id3) = (id.clone(), id.clone(), id.clone());
            let (focus1, focus2) = (self.focus_root.clone(), self.focus_root.clone());
            let mut card = vstack()
                .gap(Space::S2)
                .child(text(Text::Subhead, q.title.clone()))
                .child(text(Text::Caption, ap_ext::sim::question::LEAD).fg(Fg::Muted))
                .child(hstack().gap(Space::S2).child(text(Text::Caption, "Extension").fg(Fg::Subtle)).child(text(Text::Caption, q.extension_line())))
                .child(hstack().gap(Space::S2).child(text(Text::Caption, "File").fg(Fg::Subtle)).child(text(Text::MonoSmall, q.file_name.clone())));
            if let Some(change) = &q.change {
                card = card.child(text(Text::Caption, change.clone()));
            }
            card = card.child(
                hstack().child(Button::new("module-question-details", "Details").kind(ButtonKind::Ghost).tooltip("The module's full path and SHA-256").on_click(move |_, _, cx| {
                    if let Some(h) = &more {
                        h.update(cx, |h, cx| h.toggle_question_details(&id3, cx));
                    }
                })),
            );
            if *details {
                card = card.child(text(Text::MonoSmall, q.details.clone()).fg(Fg::Muted));
            }
            card = card.child(
                hstack()
                    .gap(Space::S2)
                    .child(spacer())
                    .child(Button::new("module-question-dont-load", "Don't load").on_click(move |_, window, cx| {
                        if let Some(h) = &dont {
                            h.update(cx, |h, cx| h.answer_question(&id1, Some(false), cx));
                        }
                        focus1.focus(window, cx);
                    }))
                    .child(Button::new("module-question-load", "Load").kind(ButtonKind::Primary).on_click(move |_, window, cx| {
                        if let Some(h) = &load {
                            h.update(cx, |h, cx| h.answer_question(&id2, Some(true), cx));
                        }
                        focus2.focus(window, cx);
                    })),
            );
            frame = frame.center(Card::new().pad(Space::S4).child(card));
        }
        // The module's line, two lines kept for it.
        let raw = r.raw_notice(question.is_some());
        let shown = match (&raw, &r.request) {
            (Some(t), Some(q)) => Some(ap_ext::key_text::to_labels(t, &q.extension).into_owned()),
            (t, _) => t.clone(),
        };
        let mut line = hstack().gap(Space::S2).align(Align::Center).min_height(ControlSize::Large);
        if let Some(s) = shown {
            let tip = raw.clone().unwrap_or_default();
            line = line.child(vstack().grow().child(text(Text::Caption, s).fg(Fg::Subtle).tooltip(tip)));
        } else {
            line = line.child(spacer());
        }
        if r.can_load_module {
            let (l, f) = (this.clone(), self.focus_root.clone());
            line = line.child(
                Button::new("recoil-load-module", "Load module…").kind(ButtonKind::Ghost).tooltip("Ask again whether to load the extension's preview module").on_click(move |_, window, cx| {
                    f.focus(window, cx);
                    l.update(cx, |p, cx| p.load_module(cx));
                }),
            );
        }
        // Fire, Hip | ADS, Reset.
        let can_fire = r.can_fire;
        let (press, release, click) = (this.clone(), this.clone(), this.clone());
        let fire = HoldButton::new("recoil-fire", "Fire")
            .focus(&r.fire_focus)
            .tooltip(self.fire_tip())
            .disabled(!can_fire)
            .on_press(move |_, cx| press.update(cx, |p, cx| p.press_trigger(cx)))
            .on_release(move |_, cx| release.update(cx, |p, _| p.release_trigger()))
            .on_click(move |_, cx| click.update(cx, |p, cx| p.fire_once(cx)));
        let (ads_pick, focus_ads) = (this.clone(), self.focus_root.clone());
        let ads = Segmented::new("recoil-ads", "Hip or aim down sights", vec!["Hip".into(), "ADS".into()], usize::from(r.driver.aim_down_sights()))
            .compact()
            .on_pick(move |i, window, cx| {
                ads_pick.update(cx, |p, cx| p.set_ads(i == 1, cx));
                // The keyboard goes back to the preview, so Space fires next (AP-PREV-63).
                focus_ads.focus(window, cx);
            });
        let (reset_this, focus_reset) = (this.clone(), self.focus_root.clone());
        let mut reset = Button::new("recoil-reset", "Reset").kind(ButtonKind::Ghost).tooltip(text::tip(Command::ResetRecoil));
        reset = if can_fire {
            reset.on_click(move |_, window, cx| {
                reset_this.update(cx, |p, cx| p.reset_recoil(cx));
                focus_reset.focus(window, cx);
            })
        } else {
            reset.disabled(readout::fire_tip("", false, 0.0))
        };
        let controls = hstack().gap(Space::S3).align(Align::Center).child(fire).child(ads).child(reset);
        // The last burst.
        let ro = &r.readout;
        let column = |label: &'static str, tip: &'static str, value: String| {
            vstack().grow().child(text(Text::Micro, label).fg(Fg::Subtle).tooltip(tip)).child(text(Text::MonoSmall, value))
        };
        let measures = match ro.measure_note {
            Some(note) => hstack().grow().child(text(Text::Caption, note).fg(Fg::Muted).tooltip(note)).into_any_element(),
            None => hstack()
                .grow()
                .child(column("Climb", "How far the view went up during the last burst", ro.climb.clone()))
                .child(column("Drift", "How far the view went sideways during the last burst, and which way", ro.drift.clone()))
                .child(column(
                    "Settles in",
                    "From the last round until the view is back within 0.05° of where it started, and stays there for 0.1 s",
                    ro.settle.clone(),
                ))
                .into_any_element(),
        };
        let shots = vstack()
            .align(Align::End)
            .child(text(Text::Micro, "Shots").fg(Fg::Subtle).tooltip("Rounds in the last burst. A round fired before the view settles joins the burst"))
            .child(text(Text::MonoSmall, ro.shots.clone()));
        let readout_row = hstack().gap(Space::S3).min_height(ControlSize::Large).child(measures).child(shots);
        let body = vstack()
            .fill()
            .gap(Space::S1_5)
            .child(vstack().grow().child(frame))
            .child(line)
            .child(controls)
            .child(readout_row);
        let (fire_a, ads_a, reset_a, up, esc, press_root) = (this.clone(), this.clone(), this.clone(), this.clone(), this.clone(), this);
        let focus = self.focus_root.clone();
        HoldScope::new("preview-recoil-root", "RecoilPreview", &self.focus_root)
            .on_action(move |_: &act::Fire, _, cx| fire_a.update(cx, |p, cx| p.press_trigger(cx)))
            .on_action(move |_: &act::AimDownSights, _, cx| ads_a.update(cx, |p, cx| p.toggle_ads(cx)))
            .on_action(move |_: &act::ResetRecoil, _, cx| reset_a.update(cx, |p, cx| p.reset_recoil(cx)))
            .on_key_up(move |e, _, cx| {
                if e.keystroke.key == "space" {
                    up.update(cx, |p, _| p.release_trigger());
                }
            })
            .on_key_down(move |e, window, cx| {
                // While the question is open, Esc and Enter are its default answer: Don't load.
                let k = e.keystroke.key.as_str();
                if (k == "escape" || k == "enter") && !e.keystroke.modifiers.modified() {
                    esc.update(cx, |p, cx| {
                        let id = p.recoil.as_ref().and_then(|r| r.request.as_ref().map(|q| q.extension.id.clone()));
                        if let (Some(id), Some(hub)) = (id, p.hub.upgrade())
                            && hub.read(cx).question_for(&id).is_some()
                        {
                            hub.update(cx, |h, cx| h.answer_question(&id, Some(false), cx));
                        }
                    });
                    focus.focus(window, cx);
                }
            })
            .on_press(move |window, cx| {
                // A click on the render (not a control) keeps the keyboard in the preview (AP-PREV-59).
                let f = press_root.read(cx).focus_root.clone();
                if !f.contains_focused(window, cx) {
                    f.focus(window, cx);
                }
            })
            .child(body)
            .into_any_element()
    }
}
