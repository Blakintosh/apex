//! APE's preview frame of one prepared model as a `viewport::Renderer` (C# `PreviewSceneRenderer`): the model's LODs
//! and sun-shadow LODs chosen per frame like APE, the lighting state's skybox at the camera, LED lighting, and APE's cb9
//! for the camera (reversed-Z infinite projection). The model's GPU copy is remade from the prepared model after a
//! device loss, with no CPU work.
//!
//! The UI changes it through `ViewportHandle::update`; it lives on the render thread.

use std::collections::HashMap;
use std::rc::Rc;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use anyhow::{Context as _, Result};
use viewport::{Frame, Gpu, Renderer};

use crate::assets::pose::MemberBones;
use crate::assets::{GpuModel, Kick, PreparedModel, PreviewPose};
use crate::constants::{M4, PreviewConsts};
use crate::device::{Acquired, DeviceResources};
use crate::environment::{Environment, Light};
use crate::passes::lighting::SceneLighting;
use crate::passes::overlay::LineOverlayPass;
use crate::passes::{DrawItem, FrameInputs};
use crate::scene::matrix::{mul, translation};
use crate::scene::{PreviewCamera, scene_time, sun_shadow_views};
use crate::targets::TargetSet;
use crate::timer::GpuTimer;

/// Per-frame numbers, shared with the UI.
#[derive(Clone, Debug, Default)]
pub struct PreviewStats {
    /// Time to record the frame, ms.
    pub cpu_ms: f64,
    /// GPU time of the newest frame measured (NaN until the first arrives).
    pub gpu_ms: f64,
    pub width: u32,
    pub height: u32,
    /// Main-view LOD APE's selection picked, and its triangles.
    pub lod: usize,
    pub triangles: usize,
    pub frames: u64,
    pub adapter: String,
    /// Why the model's GPU copy couldn't be made (the frame still draws the sky).
    pub model_error: Option<String>,
    /// What's drawn reads cb9 `time`: the viewport draws continuously.
    pub animates: bool,
    /// The model's GPU copy is drawn (not still being made, or failed).
    pub model_ready: bool,
    /// The model's GPU copy is being made on a worker (the previous model, if any, stays drawn meanwhile).
    pub model_loading: bool,
    pub sky_ready: bool,
    /// A material reads the ADS state (`aim_down_sights`): the preview offers its "Aim down sights".
    pub reads_aim: bool,
    /// Why the chosen sky isn't lighting the preview (its bake failed; the frame is lit as Day).
    pub light_error: Option<String>,
}

pub type SharedStats = Arc<Mutex<PreviewStats>>;

/// Wakes the host when something the frame waited for (a skybox) became ready.
pub type Waker = Arc<dyn Fn() + Send + Sync>;

/// Hears each pass's marker name as a frame is drawn (C# `PassCompleted`); while one is set the full APE sequence runs.
pub type PassListener = Arc<dyn Fn(&str) + Send + Sync>;

/// A frame's GPU time is polled this long after it, and again while any timing query is pending (C#: 30 ms).
pub const GPU_TIME_POLL: Duration = Duration::from_millis(30);

pub struct PreviewRenderer {
    env: Arc<Environment>,
    pub model: Option<Arc<PreparedModel>>,
    /// Skinning (`None` = bind pose). A pose made for another model is ignored.
    pub pose: Option<Box<dyn PreviewPose>>,
    pub camera: PreviewCamera,
    /// Look from the pose's view tag with this FOV, when it has one.
    pub first_person_fov: Option<f32>,
    /// Recoil on the model and the camera; `None` or all zeros draws exactly the plain frame.
    pub kick: Option<Kick>,
    /// One of APE's lighting states, or an SSI (its probe baked on first use).
    pub light: Light,
    /// Bake an SSI's probe when it hasn't got one (off in the bake's own renderer).
    pub bake_skies: bool,
    /// The ADS fraction, 0 (hip) to 1, for shaders that read the preview's ADS state (scope lenses).
    pub aim_down_sights: f32,
    /// User sun rotation (degrees) replacing the state's.
    pub sun_pitch: Option<f32>,
    pub sun_yaw: Option<f32>,
    /// Model coverage into the output's alpha (APE's widget); off for a composited viewport.
    pub depth_to_alpha: bool,
    /// cb9 `time` from this instead of the host's clock (deterministic frames).
    pub time_override: Option<Duration>,
    pub stats: SharedStats,
    /// Called when a skybox becomes ready; without it the sky loads on the render thread, blocking that frame.
    pub waker: Option<Waker>,
    /// Diagnostics: told each pass as it completes.
    pub on_pass: Option<PassListener>,
    dev: Option<Rc<DeviceResources>>,
    targets: Option<TargetSet>,
    gpu_model: Option<(Arc<PreparedModel>, Rc<GpuModel>)>,
    attached: HashMap<usize, (Arc<PreparedModel>, Rc<GpuModel>)>,
    /// Models whose GPU copy failed, so a frame doesn't try again.
    failed: Vec<usize>,
    overlay: Option<LineOverlayPass>,
    timer: Option<GpuTimer>,
    sky_requested: Vec<Light>,
    bake_requested: Vec<String>,
    frames: u64,
}

impl PreviewRenderer {
    pub fn new(env: Arc<Environment>) -> PreviewRenderer {
        PreviewRenderer {
            env,
            model: None,
            pose: None,
            camera: PreviewCamera::default(),
            first_person_fov: None,
            kick: None,
            light: Light::default(),
            bake_skies: true,
            aim_down_sights: 0.0,
            sun_pitch: None,
            sun_yaw: None,
            depth_to_alpha: false,
            time_override: None,
            stats: SharedStats::default(),
            waker: None,
            on_pass: None,
            dev: None,
            targets: None,
            gpu_model: None,
            attached: HashMap::new(),
            failed: Vec::new(),
            overlay: None,
            timer: None,
            sky_requested: Vec::new(),
            bake_requested: Vec::new(),
            frames: 0,
        }
    }

    pub fn environment(&self) -> &Arc<Environment> {
        &self.env
    }

    /// The last frame's HDR lit buffer (RT33, R11G11B10 float, before exposure and tonemapping).
    pub fn read_hdr(&self, gpu: &Gpu) -> Result<crate::gpu::ReadbackImage> {
        let t = self.targets.as_ref().context("no frame drawn")?.get(crate::targets::id::HDR)?;
        let texture: windows::Win32::Graphics::Direct3D11::ID3D11Texture2D = windows::core::Interface::cast(&t.resource)?;
        crate::gpu::read_subresource(gpu.device(), gpu.context(), &texture, 0, 0)
    }

    fn with_stats(&self, f: impl FnOnce(&mut PreviewStats)) {
        f(&mut self.stats.lock().unwrap_or_else(PoisonError::into_inner));
    }

    /// The GPU copy of `model`: on the device already, or (with a waker) made on a worker and picked up when it is
    /// ready, else made now.
    fn acquire(&self, dev: &DeviceResources, model: &Arc<PreparedModel>) -> Acquired {
        match &self.waker {
            Some(wake) => dev.acquire_later(model, wake),
            None => match dev.acquire(model) {
                Ok(g) => Acquired::Ready(g),
                Err(e) => Acquired::Failed(format!("{e:#}")),
            },
        }
    }

    /// The GPU copy of the current model. A new model is made off this thread; the previous one stays drawn until it
    /// is ready, and a failure empties the view and says why.
    fn sync_model(&mut self, dev: &DeviceResources) {
        let current = self.gpu_model.as_ref().map(|(p, _)| p.clone());
        let same = match (&current, &self.model) {
            (Some(a), Some(b)) => Arc::ptr_eq(a, b),
            (None, None) => true,
            _ => false,
        };
        if same {
            self.with_stats(|s| s.model_loading = false);
            return;
        }
        let Some(model) = self.model.clone() else {
            if let Some((_, g)) = self.gpu_model.take() {
                dev.release(g);
            }
            self.failed.clear();
            self.with_stats(|s| {
                s.model_ready = false;
                s.model_loading = false;
                s.model_error = None;
            });
            return;
        };
        let key = Arc::as_ptr(&model) as usize;
        if self.failed.contains(&key) {
            return;
        }
        match self.acquire(dev, &model) {
            Acquired::Ready(g) => {
                if let Some((_, old)) = self.gpu_model.replace((model, g)) {
                    dev.release(old);
                }
                self.with_stats(|s| {
                    s.model_error = None;
                    s.model_ready = true;
                    s.model_loading = false;
                });
            }
            Acquired::Pending => self.with_stats(|s| s.model_loading = true),
            Acquired::Failed(e) => {
                self.failed.push(key);
                if let Some((_, old)) = self.gpu_model.take() {
                    dev.release(old);
                }
                self.with_stats(|s| {
                    s.model_error = Some(e);
                    s.model_ready = false;
                    s.model_loading = false;
                });
            }
        }
    }

    /// GPU copies of the pose's attached models: made for new ones, handed back for those gone.
    fn sync_attached(&mut self, dev: &DeviceResources) {
        let wanted: Vec<Arc<PreparedModel>> = self.pose.as_ref().map(|p| p.attached().to_vec()).unwrap_or_default();
        let keys: Vec<usize> = wanted.iter().map(|m| Arc::as_ptr(m) as usize).collect();
        let gone: Vec<usize> = self.attached.keys().filter(|k| !keys.contains(k)).copied().collect();
        for k in gone {
            if let Some((_, g)) = self.attached.remove(&k) {
                dev.release(g);
            }
        }
        for (m, k) in wanted.into_iter().zip(keys) {
            if self.attached.contains_key(&k) || self.failed.contains(&k) {
                continue;
            }
            match self.acquire(dev, &m) {
                Acquired::Ready(g) => {
                    self.attached.insert(k, (m, g));
                }
                Acquired::Pending => {}
                Acquired::Failed(e) => {
                    self.failed.push(k);
                    let e = format!("{}: {e}", m.name);
                    self.with_stats(|s| s.model_error = Some(e));
                }
            }
        }
    }

    /// The light's sky on the device, starting its CPU half when it isn't ready (the frame draws the clear colour).
    fn sky(&mut self, dev: &DeviceResources, light: &Light) -> Option<Rc<GpuModel>> {
        if let Some(s) = dev.sky(light) {
            return Some(s);
        }
        if self.env.sky_if_loaded(light).is_some() {
            return None;
        }
        match &self.waker {
            None => {
                let _ = self.env.sky(light);
                dev.sky(light)
            }
            Some(waker) => {
                if !self.sky_requested.contains(light) {
                    self.sky_requested.push(light.clone());
                    let (env, waker, light) = (self.env.clone(), waker.clone(), light.clone());
                    rayon::spawn(move || {
                        let _ = env.sky(&light);
                        waker();
                    });
                }
                None
            }
        }
    }

    /// Starts an SSI's bake when it hasn't got one: on a worker with a waker (the frame lights provisionally until
    /// it is done), else now.
    fn bake(&mut self, light: &Light) {
        let Light::Ssi(name) = light else { return };
        if !self.bake_skies || self.env.baked(name).is_some() {
            return;
        }
        match &self.waker {
            None => {
                let _ = self.env.bake(name);
            }
            Some(waker) => {
                if !self.bake_requested.iter().any(|n| n.eq_ignore_ascii_case(name)) {
                    self.bake_requested.push(name.clone());
                    let (env, waker, name) = (self.env.clone(), waker.clone(), name.clone());
                    rayon::spawn(move || {
                        let _ = env.bake(&name);
                        waker();
                    });
                }
            }
        }
    }

    #[allow(clippy::too_many_lines)]
    fn draw(&mut self, gpu: &Gpu, frame: &mut Frame<'_>) -> Result<()> {
        let started = Instant::now();
        let dev = self.dev.clone().context("no device")?;
        let (w, h) = (frame.width.max(1), frame.height.max(1));
        if self.targets.as_ref().is_none_or(|t| (t.width, t.height) != (w, h)) {
            self.targets = Some(TargetSet::new(gpu.device(), w, h));
        }
        self.sync_model(&dev);
        self.sync_attached(&dev);
        let light = match &self.light {
            Light::Preset(s) if !self.env.has_state(*s) => Light::Preset(self.env.lighting.states[0].state),
            l => l.clone(),
        };
        self.bake(&light);

        // A pose bound to another model (the host swaps model and pose one after the other) isn't applied.
        let model_ptr = self.gpu_model.as_ref().map(|(p, _)| Arc::as_ptr(p));
        let pose_applies = self.pose.as_ref().is_some_and(|p| Some(Arc::as_ptr(p.model())) == model_ptr);
        // A playing pose advances one step per frame drawn, and keeps frames coming while it plays.
        let ticking = pose_applies && self.pose.as_mut().is_some_and(|p| p.tick(frame.time));
        let mut camera = self.camera;
        if let (Some(fov), true) = (self.first_person_fov, pose_applies)
            && let Some(tag) = self.pose.as_mut().and_then(|p| p.view_tag())
        {
            camera = first_person_camera(&tag, fov);
        }
        let kick = self.kick.filter(|k| !k.is_zero());
        if let Some(k) = kick.filter(Kick::moves_view) {
            camera = kicked(&camera, &k.view());
        }
        let mut builder = self.env.scene_builder(&light, camera, w, h)?;
        builder.sun_pitch_override = self.sun_pitch;
        builder.sun_yaw_override = self.sun_yaw;
        builder.time = scene_time(self.time_override.unwrap_or(frame.time));
        builder.siege_time = siege_time(self.pose.as_deref(), pose_applies);
        let (main, setup) = builder.build();
        let views = setup.as_ref().map(|s| sun_shadow_views(&main, s));
        let origin = ap_render_data::assets::math::Vec3::new(camera.position[0], camera.position[1], camera.position[2]);

        let mut items: Vec<DrawItem> = Vec::new();
        if let Some((_, g)) = &self.gpu_model {
            items = match (&mut self.pose, pose_applies) {
                (Some(p), true) => g.select_for_frame(&main, views.as_ref(), origin, Some(&mut MemberBones { pose: p.as_mut(), member: 0 })),
                _ => g.select_for_frame(&main, views.as_ref(), origin, None),
            };
        }
        if pose_applies && let Some(p) = &mut self.pose {
            let attached = p.attached().to_vec();
            for (i, m) in attached.iter().enumerate() {
                if let Some((_, g)) = self.attached.get(&(Arc::as_ptr(m) as usize)) {
                    items.extend(g.select_for_frame(&main, views.as_ref(), origin, Some(&mut MemberBones { pose: p.as_mut(), member: i + 1 })));
                }
            }
        }
        let kick_world: Option<M4> = kick.map(|k| mul(&k.gun(), &k.view()));
        if let Some(kw) = &kick_world {
            for it in &mut items {
                it.object.world_matrix = mul(&it.object.world_matrix, kw);
            }
        }
        // The SSI skybox at the camera origin (t30 world translation), sortDepth 1.
        let mut sky_items = Vec::new();
        let sky = self.sky(&dev, &light);
        if let Some(sky) = &sky {
            sky_items = sky.select_for_frame(&main, None, origin, None);
            let world = translation(camera.position);
            for it in &mut sky_items {
                it.object.world_matrix = world;
            }
        }
        let lighting = dev.lighting(&light)?;
        let rc = &dev.rc;
        rc.upload_preview(&PreviewConsts { aim_down_sights: self.aim_down_sights.clamp(0.0, 1.0), in_preview: 1.0, ..PreviewConsts::default() })?;
        let targets = self.targets.as_ref().context("no targets")?;
        if let Some(t) = &mut self.timer {
            t.begin(gpu.context());
        }
        let listener = self.on_pass.clone();
        let mut heard = |name: &str| {
            if let Some(f) = &listener {
                f(name);
            }
        };
        let diagnostics: Option<&mut dyn FnMut(&str)> = if listener.is_some() { Some(&mut heard) } else { None };
        dev.frame.render(
            rc,
            targets,
            &FrameInputs {
                scene: main,
                sun_views: views,
                items: &items,
                sky_items: &sky_items,
                lighting: SceneLighting { unused: &dev.unused, state: &lighting },
                output: frame.target,
                depth_to_alpha: self.depth_to_alpha,
            },
            diagnostics,
        )?;
        if pose_applies
            && let Some(mut overlay) = self.pose.as_mut().and_then(|p| p.overlay())
            && let Some(pass) = &self.overlay
        {
            if let Some(kw) = &kick_world {
                let place = |p: [f32; 3]| crate::scene::matrix::transform_point(p, kw);
                overlay.segments = overlay.segments.into_iter().map(place).collect();
                overlay.joints = overlay.joints.into_iter().map(place).collect();
            }
            pass.draw(gpu.device(), gpu.context(), frame.target, (w, h), &main.transforms.wld_to_clp, &overlay.segments, &overlay.joints)?;
        }
        let gpu_ms = match &mut self.timer {
            Some(t) => {
                t.end(gpu.context());
                t.poll(gpu.context());
                // The result usually lands a frame or two later: look again in 30 ms, without drawing.
                if t.has_pending() {
                    frame.poll_after(GPU_TIME_POLL);
                }
                t.last_ms
            }
            None => f64::NAN,
        };
        self.frames += 1;
        let (lod, tris) = match &self.gpu_model {
            Some((_, g)) => {
                let lod = g.last_selection.get().0;
                (lod, g.lods.get(lod).map_or(0, |l| l.1))
            }
            None => (0, 0),
        };
        let animates = self.model.as_ref().is_some_and(|m| m.reads_scene_time()) || self.attached.values().any(|(m, _)| m.reads_scene_time());
        let reads_aim = self.model.as_ref().is_some_and(|m| m.reads_aim()) || self.attached.values().any(|(m, _)| m.reads_aim());
        frame.set_continuous(animates || ticking);
        let (cpu, frames, adapter, sky_ready) = (started.elapsed().as_secs_f64() * 1000.0, self.frames, gpu.adapter_name().to_owned(), sky.is_some());
        let light_error = self.env.light_error(&light);
        self.with_stats(|s| {
            s.cpu_ms = cpu;
            s.gpu_ms = gpu_ms;
            s.width = w;
            s.height = h;
            s.lod = lod;
            s.triangles = tris;
            s.frames = frames;
            s.adapter = adapter;
            s.animates = animates;
            s.sky_ready = sky_ready;
            s.reads_aim = reads_aim;
            s.light_error = light_error;
        });
        Ok(())
    }
}

/// The camera looking out of a view tag (AP-PREV-36): at the tag's origin, its X axis forward, its Y axis left (so
/// right is −Y) and Z up, with `fov` (the renderer's, see `camera::preview_fov`).
pub fn first_person_camera(tag: &M4, fov: f32) -> PreviewCamera {
    let forward = normalize([tag[0][0], tag[0][1], tag[0][2]]);
    let left = normalize([tag[1][0], tag[1][1], tag[1][2]]);
    PreviewCamera::from_axes([tag[3][0], tag[3][1], tag[3][2]], forward, [-left[0], -left[1], -left[2]], fov)
}

fn normalize(v: [f32; 3]) -> [f32; 3] {
    let l = ((v[0] * v[0] + v[1] * v[1]) + v[2] * v[2]).sqrt();
    [v[0] / l, v[1] / l, v[2] / l]
}

/// `camera` moved by a view kick: the camera's frame in model space, then the kick (row vectors).
pub fn kicked(camera: &PreviewCamera, view: &M4) -> PreviewCamera {
    let (forward, right, _) = camera.axes();
    let p = crate::scene::matrix::transform_point(camera.position, view);
    let n = |v: [f32; 3]| [0, 1, 2].map(|j| v[0] * view[0][j] + v[1] * view[1][j] + v[2] * view[2][j]);
    PreviewCamera::from_axes(p, n(forward), n(right), camera.fov)
}

impl Renderer for PreviewRenderer {
    fn device_created(&mut self, gpu: &Gpu) -> Result<()> {
        self.dev = Some(DeviceResources::get(gpu, &self.env)?);
        self.timer = Some(GpuTimer::new(gpu.device(), 4)?);
        self.overlay = Some(LineOverlayPass::new(gpu.device())?);
        let adapter = gpu.adapter_name().to_owned();
        self.with_stats(|s| s.adapter = adapter);
        Ok(())
    }

    fn device_destroyed(&mut self) {
        // Everything device-side goes; the prepared models (CPU) stay, so the next device remakes them.
        self.gpu_model = None;
        self.attached.clear();
        self.failed.clear();
        self.targets = None;
        self.overlay = None;
        self.timer = None;
        self.dev = None;
        self.with_stats(|s| s.model_ready = false);
    }

    fn render(&mut self, gpu: &Gpu, frame: &mut Frame<'_>) -> Result<()> {
        self.draw(gpu, frame)
    }

    fn poll(&mut self, gpu: &Gpu) -> Option<Duration> {
        let t = self.timer.as_mut()?;
        if t.poll(gpu.context()) {
            let ms = t.last_ms;
            self.with_stats(|s| s.gpu_ms = ms);
        }
        self.timer.as_ref().is_some_and(GpuTimer::has_pending).then_some(GPU_TIME_POLL)
    }
}

impl Drop for PreviewRenderer {
    fn drop(&mut self) {
        if let (Some(dev), Some((_, g))) = (&self.dev, self.gpu_model.take()) {
            dev.release(g);
        }
    }
}

/// cb9 `siegeTime` for a frame: the pose's seconds while it poses the shown model, else 0. 0.4.4 documented it as the
/// playing xanim's time but never set it, so siege-animated materials stood still under a playing clip.
fn siege_time(pose: Option<&dyn PreviewPose>, applies: bool) -> f32 {
    pose.filter(|_| applies).map_or(0.0, PreviewPose::seconds)
}

#[cfg(test)]
mod tests {
    use std::collections::{HashMap, HashSet};
    use std::rc::Rc;
    use std::sync::Arc;

    use super::{first_person_camera, kicked, siege_time};
    use crate::assets::kick::transform;
    use crate::assets::{ModelOptions, PreparedModel, PreviewPose};
    use crate::scene::builder::tests::morning;
    use crate::scene::{PreviewCamera, SceneConstantsBuilder};

    struct Playing {
        model: Arc<PreparedModel>,
        time: f32,
        duration: f32,
    }

    impl PreviewPose for Playing {
        fn model(&self) -> &Arc<PreparedModel> {
            &self.model
        }
        fn bones(&mut self, _: usize, _: usize) -> Option<Rc<[u8]>> {
            None
        }
        fn time(&self) -> f32 {
            self.time
        }
        fn set_time(&mut self, t: f32) {
            self.time = t;
        }
        fn seconds(&self) -> f32 {
            self.time * self.duration
        }
    }

    #[test]
    fn ap_rnd_fix_siege_time_follows_the_playing_clip() {
        let model = Arc::new(PreparedModel {
            name: "m".into(),
            options: ModelOptions::default(),
            lods: Vec::new(),
            overrides: HashMap::new(),
            materials: HashMap::new(),
            defaulted: HashSet::new(),
            warnings: Vec::new(),
        });
        let pose = Playing { model, time: 0.5, duration: 3.0 };
        assert_eq!(siege_time(Some(&pose), true), 1.5);
        // A pose of another model, or none: 0, as before.
        assert_eq!(siege_time(Some(&pose), false), 0.0);
        assert_eq!(siege_time(None, true), 0.0);
        // And it reaches cb9.
        let mut b = SceneConstantsBuilder::new(PreviewCamera::default(), 64, 64, morning());
        b.siege_time = siege_time(Some(&pose), true);
        assert_eq!(b.build().0.siege_time, 1.5);
    }

    /// A tag whose X axis is the engine's `forward` for these angles, at `origin`.
    fn tag(angles: [f32; 3], origin: [f32; 3]) -> crate::constants::M4 {
        transform(angles, origin)
    }

    fn near(a: [f32; 3], b: [f32; 3]) -> bool {
        a.iter().zip(b).all(|(x, y)| (x - y).abs() < 1e-4)
    }

    #[test]
    fn ap_prev_36_the_first_person_camera_sits_on_the_tag_and_looks_along_its_x_axis() {
        // Yaw 90 turns +X to +Y; the camera is at the tag's origin and faces +Y, whatever the framing camera was.
        let c = first_person_camera(&tag([0.0, 90.0, 0.0], [10.0, 20.0, 30.0]), 80.0);
        assert!(near(c.position, [10.0, 20.0, 30.0]));
        let (forward, right, up) = c.axes();
        assert!(near(forward, [0.0, 1.0, 0.0]), "{forward:?}");
        // Looking along +Y, the tag's left (Y axis of the tag = -X here) is the camera's left: right is +X.
        assert!(near(right, [1.0, 0.0, 0.0]), "{right:?}");
        assert!(near(up, [0.0, 0.0, 1.0]), "{up:?}");
        assert_eq!(c.fov, 80.0);
    }

    #[test]
    fn ap_prev_36_pitch_and_roll_of_the_tag_come_through_the_camera() {
        // Pitch -30 looks 30 degrees up (the camera's pitch is + down), and the tag's Z axis stays its up.
        let t = tag([-30.0, 0.0, 15.0], [0.0; 3]);
        let c = first_person_camera(&t, 65.0);
        assert!((c.pitch + 30.0).abs() < 1e-3 && c.yaw.abs() < 1e-3, "{c:?}");
        let (forward, right, up) = c.axes();
        assert!(near(forward, [t[0][0], t[0][1], t[0][2]]));
        assert!(near(right, [-t[1][0], -t[1][1], -t[1][2]]), "{right:?}");
        assert!(near(up, [t[2][0], t[2][1], t[2][2]]), "{up:?}");
    }

    #[test]
    fn ap_prev_67_a_view_kick_turns_the_camera_with_the_viewmodel_and_a_pure_origin_kick_slides_it() {
        let cam = PreviewCamera::new([0.0; 3], 0.0, 0.0);
        // The same transform for camera and viewmodel keeps the model where it was in the view: a point 10 ahead stays
        // 10 ahead of the kicked camera.
        let view = transform([-5.0, 3.0, 0.0], [1.0, 2.0, 3.0]);
        let kicked_cam = kicked(&cam, &view);
        let (forward, _, _) = kicked_cam.axes();
        let p = crate::scene::matrix::transform_point([10.0, 0.0, 0.0], &view);
        let to_point = [p[0] - kicked_cam.position[0], p[1] - kicked_cam.position[1], p[2] - kicked_cam.position[2]];
        let len = (to_point[0] * to_point[0] + to_point[1] * to_point[1] + to_point[2] * to_point[2]).sqrt();
        assert!((len - 10.0).abs() < 1e-3);
        assert!(near([to_point[0] / len, to_point[1] / len, to_point[2] / len], forward), "{to_point:?} {forward:?}");
        let slid = kicked(&cam, &transform([0.0; 3], [4.0, 0.0, 0.0]));
        assert!(near(slid.position, [4.0, 0.0, 0.0]) && slid.pitch == 0.0 && slid.yaw == 0.0);
    }
}
