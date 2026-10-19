//! How a preview draws (C# `PreviewPaneView.axaml`, AP-PREV-49): one layout on every 3D render, its chips and pills
//! over the render so the pane spends no rows on them — lighting top left; first person, joints, Frame and the pop-out
//! top right; Loading… bottom left; a problem's amber chip bottom right (no stats or caption: they go to the log); the
//! error centred — and for an anim, the transport under it.

use ap_render::assets::shapes::PreviewShape;
use ap_render::environment::Light;
use ap_render::preview::compose;
use ap_render_data::lighting::PreviewLightState;
use titanium::note_strip::{NoteStrip, StripLane, StripNote};
use titanium::prelude::*;
use viewport::{ViewportHost, viewport};

use super::pane::Pane;
use super::subjects::Kind;
use super::text;
use crate::commands::{Command, act};

fn state_name(s: PreviewLightState) -> &'static str {
    match s {
        PreviewLightState::Morning => "Morning",
        PreviewLightState::Day => "Day",
        PreviewLightState::Sunset => "Sunset",
        PreviewLightState::Night => "Night",
    }
}

/// The lighting chip's words: the state, or the SSI's name.
pub(super) fn light_name(light: &Light) -> String {
    match light {
        Light::Preset(s) => state_name(*s).to_owned(),
        Light::Ssi(name) => name.clone(),
    }
}

/// The SSIs that can light the preview besides APE's four states: those whose skybox is an xmodel of the loaded GDTs
/// (most of the game's skies ship without one), by name, with their skybox. APE's own states' SSIs are left out.
pub(super) fn skies(store: &ap_model::store::AssetStore) -> Vec<(String, String)> {
    const PRESET_SSIS: [&str; 4] = ["default_morning", "default_day", "default_sunset", "default_night"];
    let mut skies: Vec<(String, String)> = store
        .records()
        .filter(|(_, r)| r.type_name().eq_ignore_ascii_case("ssi") && !PRESET_SSIS.iter().any(|p| p.eq_ignore_ascii_case(r.name())))
        .filter_map(|(id, r)| {
            let sky = store.value(id, "skyboxmodel").or_else(|| store.inherited_value(id, "skyboxmodel")).unwrap_or_default().trim().to_owned();
            let model = store.find_typed("xmodel", &sky)?;
            store.record(model).type_name().eq_ignore_ascii_case("xmodel").then(|| (r.name().to_owned(), sky))
        })
        .collect();
    skies.sort_by_key(|(n, _)| n.to_lowercase());
    skies.dedup_by(|a, b| a.0.eq_ignore_ascii_case(&b.0));
    skies
}

/// The amber chip a real problem shows in the viewport's corner.
pub(super) fn problem_chip(label: String, tip: String) -> impl IntoElement {
    panel(Surface::Overlay)
        .id("preview-problem")
        .border(Border::Default)
        .radius(Radius::Sm)
        .pad_x(Space::S1_5)
        .pad_y(Space::S0_5)
        .child(text(Text::MonoSmall, format!("⚠ {label}")).intent(Intent::Caution).tooltip(tip))
}

impl Pane {
    /// What the chip says: the composition's problems, else the model's warnings (a part that couldn't be drawn).
    pub(super) fn problem_chip(&self) -> Option<(String, String)> {
        let warnings = text::warnings_tip(&self.warnings);
        let chip = match compose::problem_chip(&self.problems) {
            Some((label, tip)) if warnings.is_empty() => Some((label, tip)),
            Some((label, tip)) => Some((label, format!("{tip}\n{warnings}"))),
            None => (!self.warnings.is_empty()).then(|| (text::warnings(self.warnings.len()), warnings)),
        };
        match (&self.light_error, chip) {
            (None, chip) => chip,
            (Some(e), None) => Some((text::SKY_NOT_BAKED.into(), format!("{e}\n{}", text::SKY_FALLBACK))),
            (Some(e), Some((label, tip))) => Some((label, format!("{tip}\n{e}\n{}", text::SKY_FALLBACK))),
        }
    }

    fn showing(&self) -> bool {
        self.view.is_some() && (self.stats.is_some() || self.anim.is_some() || self.kind == Kind::Material && self.error.is_none() && !self.loading)
    }

    pub(super) fn lighting_chip(&self, cx: &App) -> OverlayChip {
        let current = self.shared.borrow().light.clone();
        let item = |light: Light, label: String| {
            let hub = self.hub.clone();
            let chosen = light == current;
            MenuEntry::item(label, move |_, cx| {
                hub.update(cx, |h, cx| h.set_light(light.clone(), cx)).ok();
            })
            .checked(chosen)
        };
        let mut entries: Vec<MenuEntry> = PreviewLightState::ALL.iter().map(|&s| item(Light::Preset(s), state_name(s).to_owned())).collect();
        let skies = skies(&self.document.read(cx).store);
        if !skies.is_empty() {
            entries.push(MenuEntry::Separator);
            entries.push(MenuEntry::Header(text::SKIES_HEADER.into()));
            entries.extend(skies.into_iter().map(|(ssi, sky)| item(Light::Ssi(ssi.clone()), ssi).detail(sky)));
        }
        OverlayChip::new("preview-lighting", light_name(&current)).tooltip(text::LIGHTING_TIP).menu(entries)
    }

    /// What a material is drawn on (APE's Shape menu), for every material preview.
    fn shape_chip(&self) -> OverlayChip {
        let current = self.shared.borrow().shape;
        let entries = PreviewShape::ALL
            .iter()
            .map(|&s| {
                let hub = self.hub.clone();
                MenuEntry::item(s.label(), move |_, cx| {
                    hub.update(cx, |h, cx| h.set_shape(s, cx)).ok();
                })
                .checked(s == current)
            })
            .collect();
        OverlayChip::new("preview-shape", current.label()).tooltip(text::SHAPE_TIP).menu(entries)
    }

    /// "Aim down sights": scope lenses draw as in ADS, for every preview this session.
    fn aim_chip(&self) -> OverlayChip {
        let hub = self.hub.clone();
        let on = self.shared.borrow().session.aim_down_sights;
        OverlayChip::new("preview-aim", "Aim down sights").toggled(on).tooltip(text::AIM_TIP).on_click(move |_, _, cx| {
            hub.update(cx, |h, cx| h.set_aim_down_sights(!on, cx)).ok();
        })
    }

    fn frame_chip(&self, cx: &mut Context<Self>) -> OverlayChip {
        let this = cx.entity();
        OverlayChip::new("preview-frame", "Frame").tooltip(text::frame_tip()).on_click(move |_, _, cx| this.update(cx, |p, cx| p.frame(cx)))
    }

    fn fov_flyout(&self, cx: &mut Context<Self>) -> OverlayChip {
        let this = cx.entity();
        let disabled = !self.anim.as_ref().is_some_and(|a| a.has_view_tag);
        OverlayChip::new("preview-fp-options", "First-person options")
            .icon(Icon::ChevronDown)
            .tooltip(text::FP_OPTIONS_TIP)
            .disabled(disabled.then_some(text::NO_CAMERA_TAG_TIP))
            .flyout(272., move |_, cx| {
                let p = this.read(cx);
                let session = p.shared.borrow().session.clone();
                let looks = p.looks_through(cx);
                let set_fov = {
                    let this = this.clone();
                    move |c: SliderChange, _: &mut Window, cx: &mut App| {
                        let v = match c {
                            SliderChange::Moved(v) | SliderChange::Released(v) => f64::from(v),
                        };
                        this.update(cx, |p, cx| {
                            p.shared.borrow_mut().session.fov = v.round();
                            p.push_camera(cx);
                            cx.notify();
                        });
                    }
                };
                let mut panel = vstack()
                    .gap(Space::S1)
                    .child(
                        hstack()
                            .align(Align::Center)
                            .child(text(Text::Body, "Field of view").fg(Fg::Muted).tooltip(text::FOV_TIP))
                            .child(spacer())
                            .child(text(Text::MonoSmall, format!("{:.0}", session.fov)).fg(Fg::Subtle)),
                    )
                    .child(
                        hstack().child(
                            Slider::new("preview-fov", "First-person field of view", 65., 120., 1., session.fov as f32).large_step(5.).disabled(!looks).on_change(set_fov),
                        ),
                    );
                if p.shows_viewmodel_choice(cx) {
                    let (hands_note, hands_bad) = p.box_note(false, cx);
                    let (gun_note, gun_bad) = p.box_note(true, cx);
                    let note = |s: String, bad: bool| {
                        let t = text(Text::Micro, s.clone()).fg(Fg::Subtle).truncate().tooltip(s);
                        if bad { t.intent(Intent::Danger) } else { t }
                    };
                    panel = panel
                        .child(text(Text::Body, "Hands").fg(Fg::Muted))
                        .child(TextField::new(&p.hands).mono())
                        .child(note(hands_note, hands_bad))
                        .child(text(Text::Body, "Gun").fg(Fg::Muted))
                        .child(TextField::new(&p.gun).mono())
                        .child(note(gun_note, gun_bad));
                }
                panel.into_any_element()
            })
    }

    fn view_chips(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let mut chips = Vec::new();
        let showing = self.showing();
        if self.kind == Kind::Anim && showing {
            let this = cx.entity();
            let has_tag = self.anim.as_ref().is_some_and(|a| a.has_view_tag);
            let looks = self.looks_through(cx);
            let session = self.shared.borrow().session.clone();
            let toggle_fp = this.clone();
            chips.push(
                OverlayGroup::new("preview-fp")
                    .tooltip(if has_tag { text::FIRST_PERSON_TIP } else { text::NO_CAMERA_TAG_TIP })
                    .chip(
                        OverlayChip::new("preview-fp-toggle", "First person")
                            .toggled(looks)
                            .disabled((!has_tag).then_some(text::NO_CAMERA_TAG_TIP))
                            .on_click(move |_, _, cx| {
                                toggle_fp.update(cx, |p, cx| {
                                    let mut sh = p.shared.borrow_mut();
                                    sh.session.first_person = !sh.session.first_person;
                                    drop(sh);
                                    p.push_camera(cx);
                                    cx.notify();
                                })
                            }),
                    )
                    .chip(self.fov_flyout(cx))
                    .into_any_element(),
            );
            let toggle_joints = this.clone();
            chips.push(
                OverlayChip::new("preview-joints", "Joints")
                    .toggled(session.joints)
                    .tooltip(text::JOINTS_TIP)
                    .on_click(move |_, _, cx| {
                        toggle_joints.update(cx, |p, cx| {
                            let mut sh = p.shared.borrow_mut();
                            sh.session.joints = !sh.session.joints;
                            drop(sh);
                            p.push_camera(cx);
                            cx.notify();
                        })
                    })
                    .into_any_element(),
            );
            if !looks {
                chips.push(self.frame_chip(cx).into_any_element());
            }
        } else if showing {
            chips.push(self.frame_chip(cx).into_any_element());
        }
        // Also over a shape that couldn't be drawn (its cache missing), to go back to the sphere.
        if self.kind == Kind::Material && self.view.is_some() && (showing || self.shared.borrow().shape != PreviewShape::Sphere) {
            chips.insert(0, self.shape_chip().into_any_element());
        }
        // The recoil preview aims with its own ADS (A).
        if showing && self.reads_aim && self.kind != Kind::Weapon {
            chips.push(self.aim_chip().into_any_element());
        }
        if self.compact {
            let hub = self.hub.clone();
            let label = Command::PreviewWindow.info().name;
            chips.push(
                OverlayChip::new("preview-popout-chip", label)
                    .icon(Icon::PopOut)
                    .tooltip(text::tip(Command::PreviewWindow))
                    .on_click(move |_, window, cx| {
                        hub.update(cx, |h, cx| h.toggle_floating(window, cx)).ok();
                    })
                    .into_any_element(),
            );
        }
        chips
    }

    fn frame_element(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let showing = self.showing();
        let mut frame = ViewportFrame::new("preview-render");
        if showing && let Some(v) = &self.view {
            let this = cx.entity();
            frame = frame
                .body(viewport(&v.handle).focus(&self.focus_view).on_input(move |e, _, cx| this.update(cx, |p, cx| p.input(e, cx))))
                .top_left(self.lighting_chip(cx));
        }
        for chip in self.view_chips(cx) {
            frame = frame.top_right(chip);
        }
        if self.loading_shown && showing {
            frame = frame.bottom_left(OverlayText::new(self.loading_text.clone()));
        }
        // Drawn by WARP: the same frame, slower (AP-PREV-45).
        if showing
            && let Some(status) = ViewportHost::global(cx).map(|h| h.status())
            && let Some((label, tip)) = super::data::software_note(status.warp, &status.adapter)
        {
            frame = frame.bottom_left(OverlayText::new(label).tooltip("preview-software", tip));
        }
        // The viewport shows nothing on top of the model unless something is wrong (the stats and where each part came
        // from go to the log): one small amber chip, its sentence on hover.
        if showing && let Some(line) = &self.status_line {
            frame = frame.bottom_right(OverlayText::new(line.clone()).mono().tooltip("preview-warnings", text::warnings_tip(&self.warnings)));
        } else if showing && let Some((label, tip)) = self.problem_chip() {
            frame = frame.bottom_right(problem_chip(label, tip));
        }
        // 0.4.4's fallback chip: the render couldn't be drawn with the game's shaders (the reason is its tooltip).
        if self.chip
            && let Some(reason) = &self.fallback
        {
            frame = frame.bottom_left(OverlayText::new(super::data::FALLBACK_CHIP).tooltip("preview-fallback", reason.clone()));
        }
        if let Some(recovering) = &self.recovering {
            // A lost device is being replaced (AP-RND-03).
            frame = frame.center(OverlayText::new(recovering.clone()).fg(Fg::Muted));
        } else if self.loading_shown && !showing {
            frame = frame.center(OverlayText::new(self.loading_text.clone()).fg(Fg::Muted));
        } else if !self.loading_shown
            && let Some(e) = &self.error
        {
            let mut t = OverlayText::new(e.clone()).lines(4);
            if let Some(reason) = &self.fallback {
                t = t.tooltip("preview-error", reason.clone());
            }
            frame = frame.center(t);
        }
        frame.into_any_element()
    }

    fn transport(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let a = self.anim.as_ref()?;
        if !self.has_transport() {
            return None;
        }
        let this = cx.entity();
        let looping = self.shared.borrow().session.looping;
        let (back, play, fwd, slide, lp) = (this.clone(), this.clone(), this.clone(), this.clone(), this.clone());
        // The notetrack strip under the slider, on its frames (AP-NOTE-31).
        let notes: Vec<StripNote> = a
            .timeline
            .markers()
            .iter()
            .map(|m| StripNote {
                frame: m.frame,
                lane: if m.source == ap_audio::NotetrackSource::Export { StripLane::FromAnim } else { StripLane::Gdt },
                name: m.label.clone().into(),
                silent: m.is_silent(),
                describe: m.describe().into(),
            })
            .collect();
        let (seek, scrub, start, end) = (this.clone(), this.clone(), this.clone(), this);
        let marks = NoteStrip::new("preview-notetracks", a.last_frame, a.frame, notes)
            .on_seek(move |f, _, cx| seek.update(cx, |p, cx| p.scrub_to(f, cx)))
            .on_scrub(move |f, _, cx| scrub.update(cx, |p, cx| p.scrub_to(f, cx)))
            .on_scrub_start(move |_, cx| start.update(cx, |p, cx| p.begin_scrub(cx)))
            .on_scrub_end(move |_, cx| end.update(cx, |p, cx| p.end_scrub(cx)));
        Some(
            vstack()
                .gap(Space::S1)
                .pad_x(Space::S1)
                .child(
                    // Buttons and Loop beside the slider at the top; the strip under the slider, its lane names in the
                    // room under the buttons.
                    hstack()
                        .gap(Space::S1)
                        .align(Align::Start)
                        .child(IconButton::new("preview-step-back", Icon::StepBack, text::tip(Command::PreviousFrame)).on_click(move |_, _, cx| back.update(cx, |p, cx| p.step(-1, cx))))
                        .child(
                            IconButton::new("preview-play", if a.playing { Icon::Pause } else { Icon::Play }, "Play or pause animation")
                                .on_click(move |_, _, cx| play.update(cx, |p, cx| p.toggle_play(cx))),
                        )
                        .child(IconButton::new("preview-step-forward", Icon::StepForward, text::tip(Command::NextFrame)).on_click(move |_, _, cx| fwd.update(cx, |p, cx| p.step(1, cx))))
                        .child(
                            vstack()
                                .grow()
                                .gap(Space::S2)
                                .child(
                                    hstack().child(Slider::new("preview-frame-slider", "Animation frame", 0., a.last_frame.max(0) as f32, 1., a.frame as f32).on_change(
                                        move |c, _, cx| slide.update(cx, |p, cx| p.slider(c, cx)),
                                    )),
                                )
                                .child(hstack().pad_x(Space::S4).child(marks)),
                        )
                        .child(Checkbox::new("preview-loop", "Loop", looping).on_toggle(move |on, _, cx| lp.update(cx, |p, cx| p.set_loop(on, cx)))),
                )
                .child(text(Text::MonoSmall, a.label.clone()).fg(Fg::Subtle).truncate().tooltip(text::LOOP_TIP))
                .into_any_element(),
        )
    }
}

impl Render for Pane {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.drawn += 1;
        match self.kind {
            Kind::Image => {
                let this = cx.entity();
                let body = self.image_element(cx);
                return key_scope("Viewport", &self.focus_root).on_action(move |_: &act::FramePreview, _, cx| this.update(cx, |p, cx| p.frame(cx))).child(body).into_any_element();
            }
            Kind::Weapon => return self.recoil_element(cx),
            _ => {}
        }
        // A material without the install is one centred line: no viewport, no slots (AP-PREV-17).
        if self.kind == Kind::Material && self.stock.is_none() && self.document.read(cx).root.is_none() {
            let line = self.error.clone().unwrap_or_default();
            return vstack()
                .fill()
                .align(Align::Center)
                .justify(Justify::Center)
                .pad(Space::S5)
                .child(vstack().width(Width::FieldMedium).align(Align::Center).child(text(Text::Caption, line).fg(Fg::Subtle)))
                .into_any_element();
        }
        let frame = self.frame_element(cx);
        // In the xanim editor the notetracks dock carries the transport (AP-PREV-58).
        let transport = if self.kind == Kind::Anim && !self.compact { self.transport(cx) } else { None };
        let summary = (self.kind == Kind::Material && !self.compact).then(|| self.summary.clone()).flatten();
        let slots = if self.kind == Kind::Material && !self.compact { self.slots_element(cx) } else { None };
        let body = vstack()
            .fill()
            .gap(Space::S1)
            .child(vstack().grow().child(frame))
            .children(summary.map(|s| hstack().pad_x(Space::S1).child(text(Text::MonoSmall, s).fg(Fg::Subtle).truncate())))
            .children(slots)
            .children(transport);
        let this = cx.entity();
        if self.kind == Kind::Anim {
            let (a, b, c, d, e) = (this.clone(), this.clone(), this.clone(), this.clone(), this);
            key_scope("AnimPreview", &self.focus_root)
                .on_action(move |_: &act::PlayPause, _, cx| a.update(cx, |p, cx| p.toggle_play(cx)))
                .on_action(move |_: &act::PreviousFrame, _, cx| b.update(cx, |p, cx| p.step(-1, cx)))
                .on_action(move |_: &act::NextFrame, _, cx| c.update(cx, |p, cx| p.step(1, cx)))
                .on_action(move |_: &act::FirstFrame, _, cx| d.update(cx, |p, cx| p.go_to(false, cx)))
                .on_action(move |_: &act::LastFrame, _, cx| e.update(cx, |p, cx| p.go_to(true, cx)))
                .child(body)
                .into_any_element()
        } else {
            key_scope("Viewport", &self.focus_root).on_action(move |_: &act::FramePreview, _, cx| this.update(cx, |p, cx| p.frame(cx))).child(body).into_any_element()
        }
    }
}
