//! How a preview draws (C# `PreviewPaneView.axaml`, AP-PREV-49): one layout on every 3D render, its chips and pills
//! over the render so the pane spends no rows on them — lighting top left; first person, joints, Frame and the pop-out
//! top right; Loading… bottom left, and once drawn the stats cut to one pill there (the whole line on hover and in the
//! log); a problem's amber chip bottom right; the error centred — and for an anim, the transport under it.
//!
//! While a slow load shows "Loading…" the loader is drawn with it: by the viewport over its own frame, or, with no
//! viewport to draw it in yet, by the pane's 2D loader in the viewport's place.

use ap_render::assets::shapes::PreviewShape;
use ap_render::environment::Light;
use ap_render::preview::compose;
use ap_render::preview::loader::{self, LoaderFrame};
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

/// A preview's error for a person (AP-PREV-08, -19, -26, -43): the headline in the text's own tone beside a danger
/// icon (a caution one while a render still shows under it), what it is about on the line under it, and the raw words
/// behind Show details and on hover, so nothing of them is lost. It floats over the viewport's centre, so opening the
/// details moves nothing around it.
fn error_callout(id: &'static str, raw: &str, reason: Option<&str>, over_render: bool, expanded: bool, toggle: impl Fn(&mut Window, &mut App) + 'static) -> Banner {
    let f = text::friendly_error(raw);
    let mut detail = f.detail.clone();
    if let Some(r) = reason.filter(|r| r.trim() != f.detail) {
        detail = format!("{detail}\n{}", r.trim());
    }
    let (intent, icon) = if over_render { (Intent::Caution, Icon::Warning) } else { (Intent::Danger, Icon::Error) };
    let mut callout = Banner::new(id, intent, icon, f.headline)
        .tooltip(detail.clone())
        .rows(vec![text(Text::MonoSmall, detail).fg(Fg::Muted).into_any_element()], expanded)
        .toggle(expanded, toggle);
    if let Some(s) = f.subject {
        callout = callout.message(s);
    }
    callout
}

impl Pane {
    /// The error callout over this pane's viewport, its details toggled on the pane.
    pub(super) fn error_element(&self, id: &'static str, raw: &str, reason: Option<&str>, over_render: bool, cx: &mut Context<Self>) -> Banner {
        let this = cx.entity();
        error_callout(id, raw, reason, over_render, self.error_details, move |_, cx| {
            this.update(cx, |p, cx| {
                p.error_details = !p.error_details;
                cx.notify();
            })
        })
    }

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

    /// The pane's 2D loader as an element: the moment `frame` says, in the lighting's colours.
    pub(super) fn loader_canvas(&self, id: &'static str, motif: LoaderMotif, frame: LoaderFrame) -> LoaderCanvas {
        let (warm, cool) = loader::light_tints(&self.shared.borrow().light);
        // The phase the viewport's loader draws at the same moment (`passes::loader`).
        let seconds = (loader::now().as_secs_f64() % 3600.0) as f32;
        LoaderCanvas::new(id, seconds)
            .motif(motif)
            .backdrop(motif == LoaderMotif::Constellation)
            .intensity(frame.intensity)
            .tints(warm, cool)
            .animated(frame.animating)
    }

    /// "Loading…" (or what the load is doing) as the status pill. `on_surface`: nothing is drawn under it, so it is
    /// in the theme's colours; over a render it is the chips' glass. Its dot breathes while the pane's own loader
    /// is what moves (the pane is drawn every frame then).
    pub(super) fn status_pill(&self, on_surface: bool, own: LoaderFrame) -> OverlayStatus {
        let glow = if own.animating { 0.5 + 0.5 * (loader::now().as_secs_f32() * 3.2).sin() } else { 1.0 };
        OverlayStatus::new(self.loading_text.clone()).on_surface(on_surface).glow(glow)
    }

    /// The viewport's rendering settings flyout (HDR/SDR output, HDR white level, sky blur, lighting, shape, loader),
    /// drawn as a cog chip beside Frame.
    pub(super) fn render_options_chip(&self) -> Option<OverlayChip> {
        let hub = self.hub.upgrade()?;
        Some(
            OverlayChip::new("preview-render-options", text::RENDER_TITLE)
                .icon(Icon::Settings)
                .tooltip(text::RENDER_TIP)
                .flyout(320., move |_, cx| super::rendering::flyout(&hub, cx)),
        )
    }

    /// What a material is drawn on (APE's Shape menu), for every material preview.
    fn shape_chip(&self) -> OverlayChip {
        let current = self.shared.borrow().shape;
        let entries = super::rendering::shape_entries(&self.hub, current);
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

    /// The frame and the events at it, while the transport lives in the active editor (compact) or isn't shown:
    /// "F23 / 79 · fly_an94_mag_out". It follows the pose drawn (the transport's whole frame) and the timeline's markers.
    pub(super) fn frame_overlay(&self) -> Option<String> {
        let a = self.anim.as_ref()?;
        if !self.compact && self.has_transport() {
            return None;
        }
        let at = a.frame.round() as i32;
        // Exported cues often mirror the actions at this pose. Count the visible
        // actions first and lead with the selected one when stepping through a stack.
        let here = a.timeline.markers().iter().filter(|m| m.frame == at);
        let actions = here.clone().any(|m| m.id.is_some());
        let mut events = Vec::new();
        for m in here.filter(|m| !actions || m.id.is_some()) {
            events.push(m.param.as_deref().filter(|s| !s.is_empty()).or(m.action.as_deref()).unwrap_or(&m.label));
            if m.id.is_some() && m.id == self.highlighted_note {
                let end = events.len() - 1;
                events.swap(0, end);
            }
        }
        Some(text::frame_overlay(a.frame, a.last_frame, &events))
    }

    fn view_chips(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let mut chips = Vec::new();
        let showing = self.showing();
        if self.kind == Kind::Anim {
            // The setup stays reachable while loading and when the preview failed (no model, no camera tag, …).
            let narrow = self.hub.upgrade().is_some_and(|hub| {
                let hub = hub.read(cx);
                !hub.floating && !hub.maximized && hub.column_width(cx) < 400.
            });
            // Use the same single rim as Joints and render options. On narrow previews
            // the Viewhands flyout also has the complete camera switch.
            if !narrow {
                chips.push(self.camera_chip(cx).into_any_element());
            }
            chips.push(self.setup_chip(cx).into_any_element());
        }
        if self.kind == Kind::Anim && showing {
            let this = cx.entity();
            let looks = self.looks_through(cx);
            let session = self.shared.borrow().session.clone();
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
        } else if showing && self.kind != Kind::Anim {
            chips.push(self.frame_chip(cx).into_any_element());
        }
        // The error callout owns shape recovery if the shape failed before a viewport existed.
        if self.kind == Kind::Material && showing {
            chips.insert(0, self.shape_chip().into_any_element());
        }
        // The recoil preview aims with its own ADS (A).
        if showing && self.reads_aim && self.kind != Kind::Weapon {
            chips.push(self.aim_chip().into_any_element());
        }
        if showing && self.view.is_some()
            && let Some(chip) = self.render_options_chip()
        {
            chips.push(chip.into_any_element());
        }
        // Compact (the transport in the active editor) keeps the preview in its usual place, under the dock's own
        // pop-out and lock: no chip of its own.
        chips
    }

    fn frame_element(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let showing = self.showing();
        // The pane's own 2D loader: on while there is no viewport frame to show a loader in.
        let own = self.own_loader(cx);
        // The viewport is in the frame while it has something to show, and while a load shows its loader in it (where
        // nothing is drawn yet; a reload leaves the previous render as it is).
        let live = self.view.is_some() && (showing || (self.loading_shown && self.loader_on(cx)));
        let mut frame = ViewportFrame::new("preview-render");
        if live && let Some(v) = &self.view {
            let this = cx.entity();
            let main = viewport(&v.handle).focus(&self.focus_view).on_input(move |e, _, cx| this.update(cx, |p, cx| p.input(e, cx)));
            // Saved / Draft side by side: the saved half beside this one (`saved`).
            frame = frame.body(self.compare_body(main.into_any_element(), cx));
            // A viewport made under the 2D loader keeps it until its own first frame is up.
            if own.shown {
                frame = frame.cover(self.loader_canvas("preview-loader", LoaderMotif::Constellation, own));
            }
        } else if own.shown {
            frame = frame.body(self.loader_canvas("preview-loader", LoaderMotif::Constellation, own));
        }
        for chip in self.view_chips(cx) {
            frame = frame.top_right(chip);
        }
        // "Loading…" in the corner, out of the picture's way: over the render on a reload, and over the loader's
        // background on a first load.
        if self.loading_shown && self.recovering.is_none() {
            frame = frame.bottom_left(self.status_pill(!showing && !live, own));
        }
        // The frame and its events, while the transport is in the editor (it follows the pose drawn).
        if showing
            && !self.loading_shown
            && let Some(line) = self.frame_overlay()
        {
            frame = frame.bottom_left(OverlayText::new(line.clone()).mono().tooltip("preview-frame-events", line));
        }
        // What is drawn, in the corner once it is up and nothing is wrong: the stats line cut down, the whole line on
        // hover (and in the log).
        if showing
            && !self.compact
            && !self.loading_shown
            && self.status_line.is_none()
            && let Some(stats) = &self.stats
        {
            frame = frame.bottom_left(OverlayText::new(text::compact_model_stats(stats)).mono().tooltip("preview-stats", stats.clone()));
        }
        // Drawn by WARP: the same frame, slower (AP-PREV-45).
        if showing
            && let Some(status) = ViewportHost::global(cx).map(|h| h.status())
            && let Some((label, tip)) = super::data::software_note(status.warp, &status.adapter)
        {
            frame = frame.bottom_left(OverlayText::new(label).tooltip("preview-software", tip));
        }
        // Something wrong is one small amber chip, its sentence on hover (where each part came from goes to the log).
        if showing && let Some(line) = &self.status_line {
            frame = frame.bottom_right(OverlayText::new(line.clone()).mono().tooltip("preview-warnings", text::warnings_tip(&self.warnings)));
        } else if showing && let Some((label, tip)) = self.problem_chip() {
            frame = frame.bottom_right(problem_chip(label, tip));
        }
        // 0.4.4's fallback chip: the render couldn't be drawn with the game's shaders (the reason is its tooltip).
        if self.chip && showing && self.error.is_none() && self.recovering.is_none() && !self.loading_shown
            && let Some(reason) = &self.fallback
        {
            frame = frame.bottom_left(OverlayText::new(super::data::FALLBACK_CHIP).tooltip("preview-fallback", reason.clone()));
        }
        if let Some(recovering) = &self.recovering {
            // A lost device is being replaced (AP-RND-03).
            frame = frame.center(OverlayText::new(recovering.clone()).fg(Fg::Muted));
        } else if !self.loading_shown
            && let Some(e) = self.error.clone()
        {
            let reason = self.fallback.clone();
            let mut error = self.error_element("preview-error", &e, reason.as_deref(), showing, cx);
            if self.kind == Kind::Material && self.shared.borrow().shape != PreviewShape::Sphere && !self.slots.is_empty() {
                let hub = self.hub.clone();
                error = error.trailing(
                    Button::new("preview-use-sphere", "Use sphere")
                        .size(ControlSize::Compact)
                        .tooltip("Switch material previews to the built-in sphere")
                        .on_click(move |_, _, cx| {
                            hub.update(cx, |h, cx| h.set_shape(PreviewShape::Sphere, cx)).ok();
                        }),
                );
            }
            frame = frame.center(error);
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
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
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
        let strip = if self.kind == Kind::Material && !self.compact {
            let room = self.hub.upgrade().map_or(0., |h| h.read(cx).material_room(window, cx));
            super::slots::strip(room)
        } else {
            super::slots::Strip::Hidden
        };
        // Give comparison its own line. Two independent overlay groups collide in the dock.
        let compare = self.compare_chips(cx);
        let summary = (compare.is_none() && strip != super::slots::Strip::Hidden).then(|| self.summary.clone()).flatten();
        let slots = self.slots_element(strip, cx);
        let body = vstack()
            .fill()
            .gap(Space::S1)
            .child(vstack().grow().child(frame))
            .children(compare)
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
            let compare = this.clone();
            key_scope("Viewport", &self.focus_root)
                .on_action(move |_: &act::FramePreview, _, cx| this.update(cx, |p, cx| p.frame(cx)))
                .on_action(move |_: &act::CompareSaved, _, cx| compare.update(cx, |p, cx| p.toggle_saved(cx)))
                .child(body)
                .into_any_element()
        }
    }
}
