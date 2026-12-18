//! A weapon's recoil preview (C# `WeaponPreviewViewModel`, AP-PREV-03, -60 to -70): the first-person viewmodel drawn
//! by APE's renderer and moved by an extension's preview module, with the spray overlay and its readout measured from
//! the same steps. Hip is the idle anim's first frame, ADS the ADS-up anim's last frame, mixed by the driver's ADS
//! fraction. Only the motion the module says it computed is drawn. A weapon with no gun to draw still fires: the
//! overlay and the readout carry it. It steps on a ~60 Hz timer while something moves, and not at all otherwise.

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use ap_ext::sim::readout::{self, Readout};
use ap_ext::sim::{Frame, RecoilDriver, SimulationResult, SimulatorRequest, SprayTrace, Status};
use ap_render::assets::{Kick, RigPose};
use ap_render::preview::compose::{self, CancelFlag, ViewmodelChoice};
use ap_render_data::animation::{AnimBlendClip, AnimClip};
use titanium::actions::FocusHandle;
use titanium::prelude::*;

use super::pane::Pane;
use super::recoil_plan::{self, Plan};
use super::text;
use crate::commands::Command;
use crate::guard::GuardedSpawn as _;

/// How often a moving preview steps.
const STEP_MS: u64 = 16;

/// A recoil preview's state.
pub struct Recoil {
    pub driver: RecoilDriver,
    pub trace: SprayTrace,
    pub request: Option<SimulatorRequest>,
    request_key: Option<String>,
    creating: bool,
    pub waiter: u64,
    /// The module's state when it isn't simulating ("you chose not to load it").
    pub notice: Option<String>,
    /// The module's note on the last step, or the parts it left out.
    pub motion_note: Option<String>,
    pub can_load_module: bool,
    pub can_fire: bool,
    plan_key: Option<String>,
    pub plan_notes: Vec<String>,
    pub ads_note: Option<String>,
    blend: Option<Arc<AnimBlendClip>>,
    /// Why there is no gun (the error's tooltip).
    pub error_detail: Option<String>,
    tick_generation: u64,
    pub ticking: bool,
    /// When the last step ran (the app clock, ms).
    last_step: Option<u64>,
    /// Frames stepped so far (an idle preview doesn't add to it, AP-PREV-70).
    pub frames_stepped: u64,
    shown_trace: u64,
    pub readout: Readout,
    shown_kick: Option<Kick>,
    /// The ADS fraction the viewport last got (scope lenses read it).
    shown_ads: f32,
    load_cancel: Option<CancelFlag>,
    pub fire_focus: FocusHandle,
}

impl Recoil {
    pub fn new(waiter: u64, cx: &mut App) -> Recoil {
        let trace = SprayTrace::new();
        let readout = Readout::of(&trace);
        Recoil {
            driver: RecoilDriver::new(),
            trace,
            request: None,
            request_key: None,
            creating: false,
            waiter,
            notice: None,
            motion_note: None,
            can_load_module: false,
            can_fire: false,
            plan_key: None,
            plan_notes: Vec::new(),
            ads_note: None,
            blend: None,
            error_detail: None,
            tick_generation: 0,
            ticking: false,
            last_step: None,
            frames_stepped: 0,
            shown_trace: u64::MAX,
            readout,
            shown_kick: None,
            shown_ads: 0.0,
            load_cancel: None,
            fire_focus: cx.focus_handle(),
        }
    }

    /// The notice under the render, as written (keys included): the module's state, its note, the plan's notes.
    pub fn raw_notice(&self, question_open: bool) -> Option<String> {
        notice_of(self.notice.as_deref(), self.motion_note.as_deref(), &self.plan_notes, self.ads_note.as_deref(), question_open)
    }

    /// Something moves: the preview should be stepping.
    pub fn wants_frames(&self) -> bool {
        !self.ticking && self.driver.needs_frames()
    }
}

/// The line under the render (C# `RawNotice`): the module's state (none while its question is on screen, which is
/// the notice then), its note, and what the weapon lacks.
pub fn notice_of(state: Option<&str>, motion: Option<&str>, plan_notes: &[String], ads_note: Option<&str>, question_open: bool) -> Option<String> {
    let state = if question_open { None } else { state };
    let parts: Vec<&str> =
        [state, motion].into_iter().flatten().chain(plan_notes.iter().map(String::as_str)).chain(ads_note).filter(|p| !p.is_empty()).collect();
    (!parts.is_empty()).then(|| parts.join(" "))
}

/// The request's identity: the extension and every value, as text.
fn key_of(request: Option<&SimulatorRequest>) -> Option<String> {
    let r = request?;
    let mut s = r.extension.id.clone();
    for (k, v) in &r.values {
        s.push_str(&format!("\n{k}={v}"));
    }
    Some(s)
}

/// The frame as the viewport draws it; `None` at rest (a zero kick draws the plain frame).
pub fn kick_from(frame: &Frame) -> Option<Kick> {
    let k = readout::kick_of(frame);
    let kick = Kick { view_angles: k.view_angles, view_origin: k.view_origin, gun_angles: k.gun_angles, gun_origin: k.gun_origin };
    (!kick.is_zero()).then_some(kick)
}

/// What the weapon tab asks for, read on the UI thread.
struct Asked {
    resolution: recoil_plan::Resolution,
    request: Option<SimulatorRequest>,
    extension_ms: Option<String>,
}

impl Pane {
    fn ask(&self, cx: &App) -> Asked {
        let doc = self.document.read(cx);
        let store = &doc.store;
        let id = self.record;
        let type_name = store.record(id).type_name().to_owned();
        let value = |k: &str| {
            store
                .value(id, k)
                .map(str::to_owned)
                .or_else(|| store.inherited_value(id, k).map(str::to_owned))
                .unwrap_or_else(|| store.default_of(&type_name, k).to_owned())
        };
        let is_xmodel = |n: &str| store.find_typed("xmodel", n).is_some();
        let anim = |n: &str| -> Option<HashMap<String, String>> {
            let a = store.find_typed("xanim", n)?;
            Some(store.effective_values(a).iter().map(|(k, v)| (k.to_owned(), v.clone())).collect())
        };
        let name = store.record(id).name().to_owned();
        let resolution = recoil_plan::resolve(&name, &value, &is_xmodel, &anim);
        let ext = ap_ext::AssetExtensions::read(store, id, doc.extension_schemas(&type_name));
        let settings = crate::persist::settings::snapshot(cx);
        let request = ext.recoil_request(settings.recoil_provider.as_deref());
        let extension_ms = request.as_ref().and_then(|r| {
            let key = r.extension.simulator.as_ref()?.bindings.get("fireIntervalMs")?;
            ext.set_value(&r.extension.id, key)
        });
        Asked { resolution, request, extension_ms }
    }

    /// The weapon's values may have changed: the plan and the module's values are compared as text, so only a change
    /// that matters reloads the viewmodel or remakes the simulation.
    pub(super) fn reload_recoil(&mut self, cx: &mut Context<Self>) {
        let asked = self.ask(cx);
        let Some(r) = &mut self.recoil else { return };
        let t = asked.resolution.timing;
        r.driver.fire_time = recoil_plan::fire_time_of(asked.extension_ms.as_deref(), t.fire_time);
        r.driver.ads_in_time = t.ads_in;
        r.driver.ads_out_time = t.ads_out;
        self.set_request(asked.request, cx);
        let Some(r) = &mut self.recoil else { return };
        match asked.resolution.plan {
            None => {
                if let Some(c) = r.load_cancel.take() {
                    c.store(true, Ordering::Relaxed);
                }
                r.plan_key = None;
                r.plan_notes.clear();
                r.ads_note = None;
                self.clear_scene(asked.resolution.problem, None, cx);
            }
            Some(plan) => {
                if r.plan_key.as_deref() == Some(plan.key.as_str()) {
                    return;
                }
                r.plan_key = Some(plan.key.clone());
                r.plan_notes = plan.notes.clone();
                self.load_scene(plan, cx);
            }
        }
        cx.notify();
    }

    pub(super) fn clear_scene(&mut self, error: Option<String>, detail: Option<String>, cx: &mut Context<Self>) {
        self.end_loading();
        if let Some(v) = &self.view {
            v.handle.update(|r| {
                r.model = None;
                r.pose = None;
                r.kick = None;
            });
        }
        self.caption = None;
        self.problems.clear();
        self.warnings.clear();
        self.error = error;
        if let Some(r) = &mut self.recoil {
            r.blend = None;
            r.error_detail = detail;
            r.shown_kick = None;
        }
        cx.notify();
    }

    fn load_scene(&mut self, plan: Plan, cx: &mut Context<Self>) {
        let Some(r) = &mut self.recoil else { return };
        if let Some(c) = r.load_cancel.take() {
            c.store(true, Ordering::Relaxed);
        }
        let cancel: CancelFlag = Arc::new(AtomicBool::new(false));
        r.load_cancel = Some(cancel.clone());
        self.begin_loading(cx);
        let last_hands = self.shared.borrow().session.hands.clone();
        let Some(hub) = self.hub.upgrade() else { return };
        hub.update(cx, |h, cx| h.sync_overlay(cx));
        let this = cx.entity().downgrade();
        hub.update(cx, |h, cx| {
            h.with_data(cx, move |data, cx| {
                this.update(cx, |p, cx| p.run_scene(data, plan, last_hands, cancel, cx)).ok();
            });
        });
    }

    fn run_scene(&mut self, data: &super::data::Loaded, plan: Plan, last_hands: Option<String>, cancel: CancelFlag, cx: &mut Context<Self>) {
        if cancel.load(Ordering::Relaxed) {
            return;
        }
        let ready = match data {
            Ok(r) => r.clone(),
            Err(reason) => return self.clear_scene(Some(recoil_plan::CANT_DRAW.into()), Some(reason.clone()), cx),
        };
        let pd = ready.pd.clone();
        let flag = cancel.clone();
        let work = cx.guarded_spawn(move || {
            let raw = |fields: &HashMap<String, String>| {
                let f = fields.iter().find(|(k, _)| k.eq_ignore_ascii_case("filename")).map(|(_, v)| v.trim().to_owned()).unwrap_or_default();
                (!f.is_empty()).then(|| ap_render::preview::load::anim_file(&pd, &f)).flatten()
            };
            let choice = ViewmodelChoice { hands: None, gun: Some(plan.viewmodel.gun_model.clone()), last_hands, ..ViewmodelChoice::default() };
            let scene = compose::prepare_viewmodel(&pd, &plan.idle_anim, &plan.idle_fields, &choice, raw(&plan.idle_fields).as_deref(), Some(plan.viewmodel.clone()), &flag)
                .map_err(|e| format!("{e:#}"))?;
            let (ads, ads_note) = match (&plan.ads_anim, &plan.ads_fields) {
                (Some(name), Some(fields)) => match compose::load_authored_clip(&pd, name, fields, raw(fields).as_deref()) {
                    Ok(c) => (Some(c.clip), None),
                    Err(_) => (None, Some(format!("adsUpAnim {name} couldn't be read, so ADS keeps the hip pose."))),
                },
                _ => (None, None),
            };
            Ok::<_, String>((scene, ads, ads_note, plan))
        });
        let env = ready.env.clone();
        cx.spawn(async move |this, cx| {
            let result = work.await;
            this.update(cx, |p, cx| {
                if cancel.load(Ordering::Relaxed) {
                    return;
                }
                match result {
                    None => p.clear_scene(Some(text::FAILED.into()), None, cx),
                    Some(Err(reason)) => p.clear_scene(Some(recoil_plan::CANT_DRAW.into()), Some(reason), cx),
                    Some(Ok((scene, ads, ads_note, plan))) => p.show_scene(scene, ads, ads_note, &plan, &env, cx),
                }
            })
            .ok();
        })
        .detach(); // detach: a superseded load is dropped by its cancel flag
    }

    fn show_scene(
        &mut self,
        scene: compose::ViewmodelScene,
        ads: Option<Arc<dyn AnimClip>>,
        ads_note: Option<String>,
        plan: &Plan,
        env: &Arc<ap_render::environment::Environment>,
        cx: &mut Context<Self>,
    ) {
        self.end_loading();
        self.reported_reset();
        let Some(handle) = self.ensure_view(env, cx) else {
            return self.clear_scene(Some(recoil_plan::CANT_DRAW.into()), Some("3D preview unavailable".into()), cx);
        };
        let Some(r) = &mut self.recoil else { return };
        let idle = scene.clip.clip.clone();
        let blend = Arc::new(AnimBlendClip::new(idle.clone(), ads.clone().unwrap_or(idle), if ads.is_some() { 1.0 } else { 0.0 }));
        blend.set_weight(r.driver.ads());
        r.blend = Some(blend.clone());
        r.ads_note = ads_note;
        r.error_detail = None;
        r.shown_kick = None;
        let primary = scene.primary.model.clone();
        let attached: Vec<_> = scene.attached.iter().map(|p| p.model.clone()).collect();
        let mut probe = RigPose::new(primary.clone(), attached.clone(), scene.rig.clone(), blend.clone());
        let has_tag = ap_render::assets::PreviewPose::view_tag(&mut probe).is_some();
        let animated = probe.matched_bones() > 0;
        let framing = ap_render::assets::PreviewPose::framing_bounds(&mut probe).unwrap_or_else(|| primary.bounds());
        self.warnings = primary.warnings.clone();
        for a in &attached {
            self.warnings.extend(a.warnings.iter().cloned());
        }
        let rig = scene.rig;
        let model = primary.clone();
        handle.update(move |r| {
            r.model = Some(model.clone());
            r.pose = Some(Box::new(RigPose::new(model, attached, rig, blend)));
            r.kick = None;
        });
        let caption = recoil_plan::caption(&scene.description, &plan.idle_anim, ads.as_ref().and(plan.ads_anim.as_deref()), has_tag);
        self.log_event(&format!("caption | {caption}"));
        self.caption = Some(caption.into());
        self.problems = scene.problems.clone();
        self.error = (!animated).then(|| "The viewmodel has no skeleton to animate.".to_owned());
        self.frame_on(framing);
        self.push_camera(cx);
        self.apply_frame(cx);
        cx.notify();
    }

    // ── The simulation ───────────────────────────────────────────────────────────────────────────────────────────

    fn set_request(&mut self, request: Option<SimulatorRequest>, cx: &mut Context<Self>) {
        let Some(r) = &mut self.recoil else { return };
        let key = key_of(request.as_ref());
        if key == r.request_key {
            return;
        }
        // A changed extension stops waiting for the old one's question.
        if let (Some(old), Some(hub)) = (r.request.as_ref().map(|q| q.extension.clone()), self.hub.upgrade()) {
            let waiter = r.waiter;
            hub.update(cx, |h, cx| h.withdraw(&old, waiter, cx));
        }
        let Some(r) = &mut self.recoil else { return };
        r.request_key = key;
        r.request = request;
        self.recreate_simulation(false, cx);
    }

    fn drop_simulation(&mut self) {
        let Some(r) = &mut self.recoil else { return };
        r.driver.set_simulation(None);
        r.can_fire = false;
        r.motion_note = None;
        r.trace.clear();
    }

    /// Asks the host for a simulation for the current values (`reconsider`: "Load module…" asks again).
    pub(super) fn recreate_simulation(&mut self, reconsider: bool, cx: &mut Context<Self>) {
        self.drop_simulation();
        self.apply_frame(cx);
        let Some(r) = &mut self.recoil else { return };
        let Some(request) = r.request.clone() else {
            r.notice = None;
            r.can_load_module = false;
            return;
        };
        let Some(hub) = self.hub.upgrade() else { return };
        let waiter = r.waiter;
        let status = hub.update(cx, |h, _| h.module_status(&request.extension));
        let Some(r) = &mut self.recoil else { return };
        if matches!(status, Status::NotLoaded | Status::Pending) {
            r.notice = Some(readout::waiting_for_answer(&request.extension.id));
        }
        r.creating = true;
        let result = hub.update(cx, |h, cx| h.module_for(&request.extension, waiter, reconsider, cx));
        let Some(r) = &mut self.recoil else { return };
        r.creating = false;
        let Some(module) = result else {
            cx.notify();
            return;
        };
        let sim = match module.module {
            Some(m) => hub.update(cx, |h, _| h.create_simulation(&m, &request.values)),
            None => SimulationResult { simulation: None, status: module.status, message: module.message },
        };
        self.apply_simulation(sim, cx);
    }

    fn apply_simulation(&mut self, result: SimulationResult, cx: &mut Context<Self>) {
        let Some(r) = &mut self.recoil else { return };
        let id = r.request.as_ref().map(|q| q.extension.id.clone()).unwrap_or_default();
        match result.simulation {
            Some(sim) => {
                r.driver.set_simulation(Some(sim));
                r.trace.clear();
                r.notice = None;
                r.can_load_module = false;
                r.can_fire = true;
                self.apply_frame(cx);
                self.wake(cx);
            }
            None => {
                r.notice = Some(result.message.unwrap_or_else(|| readout::not_simulating(&id)));
                r.can_load_module = matches!(result.status, Status::Declined | Status::Failed | Status::NotLoaded);
            }
        }
        cx.notify();
    }

    /// The extension's module came to a state (loaded by another preview's answer, declined, turned off): follow it.
    pub fn module_changed(&mut self, extension_id: &str, cx: &mut Context<Self>) {
        let Some(r) = &mut self.recoil else { return };
        if r.creating || !r.request.as_ref().is_some_and(|q| q.extension.id.eq_ignore_ascii_case(extension_id)) {
            return;
        }
        let Some(ext) = r.request.as_ref().map(|q| q.extension.clone()) else { return };
        let Some(hub) = self.hub.upgrade() else { return };
        if hub.update(cx, |h, _| h.module_status(&ext)) == Status::TurnedOff {
            self.drop_simulation();
            let message = hub.update(cx, |h, _| h.module_message(&ext));
            if let Some(r) = &mut self.recoil {
                r.can_load_module = false;
                r.notice = message;
            }
            self.apply_frame(cx);
            cx.notify();
            return;
        }
        if r.driver.simulation().is_none() {
            self.recreate_simulation(false, cx);
        }
    }

    /// "Load module…": forget a "Don't load" (or a failed load) and ask again.
    pub(super) fn load_module(&mut self, cx: &mut Context<Self>) {
        if self.recoil.as_ref().is_some_and(|r| r.request.is_some()) {
            self.recreate_simulation(true, cx);
        }
    }

    // ── Input ───────────────────────────────────────────────────────────────────────────────────────────────────

    /// The trigger goes down (Space, or the Fire button pressed): a round now, then one per fire time.
    pub(super) fn press_trigger(&mut self, cx: &mut Context<Self>) {
        let Some(r) = &mut self.recoil else { return };
        if !r.can_fire || r.driver.is_trigger_held() {
            return;
        }
        r.driver.press_trigger();
        self.wake(cx);
    }

    pub(super) fn release_trigger(&mut self) {
        if let Some(r) = &mut self.recoil {
            r.driver.release_trigger();
        }
    }

    /// One round (Enter on Fire, the palette).
    pub(super) fn fire_once(&mut self, cx: &mut Context<Self>) {
        self.press_trigger(cx);
        self.release_trigger();
    }

    pub(super) fn set_ads(&mut self, on: bool, cx: &mut Context<Self>) {
        let Some(r) = &mut self.recoil else { return };
        r.driver.set_aim_down_sights(on);
        self.wake(cx);
        cx.notify();
    }

    pub(super) fn toggle_ads(&mut self, cx: &mut Context<Self>) {
        let on = !self.recoil.as_ref().is_some_and(|r| r.driver.aim_down_sights());
        self.set_ads(on, cx);
    }

    /// Back to a fresh burst at rest (R), the overlay and readout cleared.
    pub(super) fn reset_recoil(&mut self, cx: &mut Context<Self>) {
        let Some(r) = &mut self.recoil else { return };
        if !r.can_fire {
            return;
        }
        r.driver.reset();
        r.trace.clear();
        self.apply_frame(cx);
        cx.notify();
    }

    // ── Frames ──────────────────────────────────────────────────────────────────────────────────────────────────

    /// Starts stepping when something moves and nothing is stepping yet.
    fn wake(&mut self, cx: &mut Context<Self>) {
        let Some(r) = &mut self.recoil else { return };
        if !r.wants_frames() {
            return;
        }
        r.ticking = true;
        r.tick_generation += 1;
        r.last_step = Some(crate::clock::now().0);
        let generation = r.tick_generation;
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_millis(STEP_MS)).await;
                let more = this.update(cx, |p, cx| p.step_recoil(generation, cx)).unwrap_or(false);
                if !more {
                    break;
                }
            }
        })
        .detach(); // detach: it ends when the driver comes to rest or a newer one starts
    }

    fn step_recoil(&mut self, generation: u64, cx: &mut Context<Self>) -> bool {
        let Some(r) = &mut self.recoil else { return false };
        if r.tick_generation != generation || !r.ticking {
            return false;
        }
        let now = crate::clock::now().0;
        let seconds = r.last_step.map_or(0.0, |t| now.saturating_sub(t) as f32 / 1000.0);
        r.last_step = Some(now);
        let (more, stepped) = r.driver.step(seconds);
        r.frames_stepped += 1;
        if let Some(s) = stepped {
            r.trace.add(s.dt, s.shots, &s.frame);
        }
        if !more {
            r.trace.rest();
            r.ticking = false;
        }
        self.apply_frame(cx);
        cx.notify();
        more
    }

    /// The driver's state onto the viewport: the kick (supported parts only), the pose's ADS mix, the readout.
    pub(super) fn apply_frame(&mut self, _cx: &mut Context<Self>) {
        let Some(r) = &mut self.recoil else { return };
        let frame = r.driver.frame().clone();
        let kick = if r.driver.simulation().is_some() && frame.ok { kick_from(&frame) } else { None };
        let weight = r.driver.ads();
        let reweigh = r.blend.as_ref().is_some_and(|b| b.weight() != weight);
        if let Some(b) = &r.blend
            && reweigh
        {
            b.set_weight(weight);
        }
        let aims = r.shown_ads != weight;
        if (kick != r.shown_kick || reweigh || aims)
            && let Some(v) = &self.view
        {
            r.shown_kick = kick;
            r.shown_ads = weight;
            v.handle.update(move |rd| {
                rd.kick = kick;
                rd.aim_down_sights = weight;
                if reweigh && let Some(p) = rd.pose.as_mut() {
                    p.refresh();
                }
            });
        }
        if r.driver.simulation().is_some() {
            r.motion_note = readout::note_of(&frame);
        }
        if r.trace.version() != r.shown_trace {
            r.shown_trace = r.trace.version();
            r.readout = Readout::of(&r.trace);
        }
    }

    /// The Fire button's tooltip (AP-PREV-69).
    pub(super) fn fire_tip(&self) -> String {
        let r = self.recoil.as_ref();
        readout::fire_tip(&text::tip(Command::Fire), r.is_some_and(|r| r.can_fire), r.map_or(0.1, |r| r.driver.fire_time))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ap_ext::sim::Parts;

    #[test]
    fn ap_prev_67_only_supported_parts_kick_and_a_zero_kick_is_none() {
        let mut f = Frame { ok: true, supported: Parts::VIEW_ANGLES, view_angles: [-1.0, 0.5, 0.0], gun_origin: [0.0, 0.0, 2.0], ..Frame::default() };
        let k = kick_from(&f).expect("kick");
        assert_eq!(k.view_angles, [-1.0, 0.5, 0.0]);
        assert_eq!(k.gun_origin, [0.0; 3], "gun origin isn't supported");
        f.view_angles = [0.0; 3];
        assert_eq!(kick_from(&f), None);
    }

    #[test]
    fn ap_prev_70_a_preview_at_rest_asks_for_no_frames() {
        let d = RecoilDriver::new();
        assert!(!d.needs_frames(), "no simulation, at hip: nothing moves");
        let mut d2 = RecoilDriver::new();
        d2.set_aim_down_sights(true);
        assert!(d2.needs_frames(), "ADS moving asks for frames");
        let (_, _) = d2.step(10.0);
        assert!(!d2.needs_frames(), "settled at ADS");
    }

    #[test]
    fn ap_prev_68_the_notice_joins_state_motion_and_plan_notes() {
        let notes = vec!["No adsUpAnim: ADS keeps the hip pose.".to_owned()];
        assert_eq!(notice_of(Some("Off."), None, &notes, None, false).as_deref(), Some("Off. No adsUpAnim: ADS keeps the hip pose."));
        assert_eq!(notice_of(Some("Off."), None, &[], None, true), None, "the question is the notice while it is open");
        assert_eq!(notice_of(None, Some("Not simulated: gun origin."), &[], Some("x"), false).as_deref(), Some("Not simulated: gun origin. x"));
        assert_eq!(key_of(None), None);
    }
}
