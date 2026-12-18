//! Renderer proofs on a WARP device over a read-only install (`APEX_TEST_BO3`): the first-person camera, the joints
//! overlay, kick, drawing on demand, depth-to-alpha, subsurface scattering, the `$default`/nodraw/hidden rules and the
//! refcounted GPU models (AP-PREV-36, -37, -41, -67; AP-RND-13, -18, -35, -37, -39). Each frame is compared with another
//! drawn the same way, so no oracle render (Activision content) is needed. Skipped unless the install is named; nothing
//! is written there (Apex's caches go to a temp folder, and APE's caches are only read).

// allow: the numbers behind a failed or skipped proof are its report.
#![allow(clippy::print_stderr)]
// allow: the helpers of a test fail it the way the test itself does.
#![allow(clippy::expect_used, clippy::panic, clippy::unwrap_used)]
#![cfg(windows)]

use std::path::PathBuf;
use std::rc::Rc;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use ap_render::assets::kick::transform;
use ap_render::assets::shapes::{PreviewShape, preview_sphere};
use ap_render::assets::{DECAL_UNDERLAY_MATERIAL, Kick, ModelOptions, Overlay, PreparedModel, PreviewPose, prepare_meshes, prepare_shape};
use ap_render::constants::M4;
use ap_render::data::{DataOptions, RenderData};
use ap_render::device::DeviceResources;
use ap_render::environment::Environment;
use ap_render::renderer::PreviewRenderer;
use ap_render::scene::PreviewCamera;
use ap_render::shooter::Shooter;
use ap_render_data::conversion::CachePolicy;
use viewport::{Gpu, GpuOptions, Image, Renderer, render_offscreen};

const SIZE: u32 = 96;
/// The install's plain material every model can fall back on.
const STATIC_MATERIAL: &str = "$default";
/// `skin` materials of the install's GDTs (render class 4), and flowing or scrolling ones; the first whose images the
/// install has is used.
const SKIN_MATERIALS: [&str; 8] = [
    "xmaterial_6793031e3877ff3c",
    "xmaterial_7b9b2e94443f7b19",
    "xmaterial_59467ce2271e447",
    "xmaterial_5eea0408f20669",
    "xmaterial_9d6be4ef72d0e60",
    "mtl_c_gen_arm_short_clean_suit",
    "mtl_c_usa_unioninsp_redshirt1_head",
    "xmaterial_5751e2737e89db30",
];
const TIME_MATERIALS: [&str; 22] = [
    "t7_zm_sta_water_flood_stagnant_green_scroll",
    "t7_zm_sta_flame_slow",
    "mtl_p7_zm_sta_dragon_console_screen_green",
    "mtl_p7_zm_sta_nixie_fillament_green",
    "mtl_p7_zm_sta_wall_map_on_glow",
    "mtl_p7_zm_sta_monitor_sophia_numbers_01",
    "mtl_p7_zm_sta_gauge_01_face",
    "mc_mtl_zombie_teleporter_glow2",
    "mtl_p7_zm_sta_115_glass_bubbles",
    "mtl_c_zom_parasite_radioactif_01",
    "t7_water_sta_flood_stagnant",
    "t7_water_cp_bio_muddy_waterfall_aldwych",
    "t7_water_ocean_surface_flow_ald",
    "t7_water_zm_vodka_flow_vista",
    "mtl_zmb_tesla_tube_dist_1",
    "gfx_trail_sparkles_scroll_em",
    "gfx_dni_mesh_scroll_em_alpha",
    "gfx_wisp_tile_alpha_1_scroll_em",
    "gfx_light_bokeh_soft_flash_scroll_em",
    "gfx_lightning_beam_trail_em_scroll",
    "t7_zm_chalk_buy_fastburst",
    "gfx_gradient_hill_steep_magic_scroll_em",
];

struct Rig {
    gpu: Gpu,
    r: PreviewRenderer,
    data: Arc<RenderData>,
    env: Arc<Environment>,
    _cache: tempfile::TempDir,
    /// One proof at a time: each loads the install's data and a device, which a parallel run would multiply.
    _serial: std::sync::MutexGuard<'static, ()>,
}

static SERIAL: Mutex<()> = Mutex::new(());

fn rig() -> Option<Rig> {
    let root = PathBuf::from(std::env::var_os("APEX_TEST_BO3")?);
    let serial = SERIAL.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let cache = tempfile::tempdir().expect("temp cache");
    let data = Arc::new(
        RenderData::open(&root, DataOptions { apex_cache_root: Some(cache.path().to_path_buf()), policy: CachePolicy::from_env_value(Some("ape-only")), ..DataOptions::default() })
            .expect("install data"),
    );
    let env = Arc::new(Environment::load(data.clone()).expect("lighting"));
    let gpu = Gpu::create(GpuOptions { force_warp: true, ..GpuOptions::default() }).expect("a WARP device");
    let mut r = PreviewRenderer::new(env.clone());
    r.time_override = Some(Duration::ZERO);
    r.camera = Shooter::sphere_camera();
    r.device_created(&gpu).expect("device");
    Some(Rig { gpu, r, data, env, _cache: cache, _serial: serial })
}

impl Rig {
    fn sphere(&self, material: &str, options: &ModelOptions) -> Arc<PreparedModel> {
        Arc::new(prepare_meshes(&self.data, material, vec![preview_sphere(material)], None, options).expect("sphere"))
    }

    fn plain(&self) -> Arc<PreparedModel> {
        self.sphere(STATIC_MATERIAL, &ModelOptions { skip_broken_materials: true, ..ModelOptions::default() })
    }

    /// The first of `names` that builds as itself (not drawn with `$default`) and satisfies `wanted`.
    fn first_usable(&self, names: &[&str], wanted: impl Fn(&PreparedModel) -> bool) -> Option<(String, Arc<PreparedModel>)> {
        let options = ModelOptions { skip_broken_materials: true, ..ModelOptions::default() };
        names.iter().find_map(|n| {
            let m = self.sphere(n, &options);
            (m.defaulted.is_empty() && wanted(&m)).then(|| ((*n).to_owned(), m))
        })
    }

    fn shoot(&mut self) -> Image {
        self.shoot_at(Duration::ZERO)
    }

    fn shoot_at(&mut self, time: Duration) -> Image {
        render_offscreen(&self.gpu, &mut self.r, (SIZE, SIZE), 1.0, time).expect("a frame")
    }
}

/// (largest, mean) per-channel difference over RGB.
fn diff(a: &Image, b: &Image) -> (u8, f64) {
    assert_eq!((a.width, a.height), (b.width, b.height));
    let (mut max, mut sum, mut n) = (0u8, 0u64, 0u64);
    for (i, (x, y)) in a.rgba.iter().zip(&b.rgba).enumerate() {
        if i % 4 == 3 {
            continue;
        }
        let d = x.abs_diff(*y);
        max = max.max(d);
        sum += u64::from(d);
        n += 1;
    }
    (max, sum as f64 / n as f64)
}

/// A pose that skins nothing but offers an overlay and a view tag.
struct Fake {
    model: Arc<PreparedModel>,
    attached: Vec<Arc<PreparedModel>>,
    overlay: Option<Overlay>,
    tag: Option<M4>,
}

impl PreviewPose for Fake {
    fn model(&self) -> &Arc<PreparedModel> {
        &self.model
    }
    fn attached(&self) -> &[Arc<PreparedModel>] {
        &self.attached
    }
    fn bones(&mut self, _: usize, _: usize) -> Option<Rc<[u8]>> {
        None
    }
    fn overlay(&mut self) -> Option<Overlay> {
        self.overlay.clone()
    }
    fn view_tag(&mut self) -> Option<M4> {
        self.tag
    }
    fn time(&self) -> f32 {
        0.0
    }
    fn set_time(&mut self, _: f32) {}
    fn seconds(&self) -> f32 {
        0.0
    }
}

#[test]
fn ap_prev_67_zero_kick_draws_the_byte_identical_plain_frame() {
    let Some(mut rig) = rig() else { return };
    rig.r.model = Some(rig.plain());
    let plain = rig.shoot();
    assert!(plain.rgba.iter().any(|&b| b != plain.rgba[0]), "something is drawn");
    rig.r.kick = Some(Kick::default());
    assert_eq!(rig.shoot().rgba, plain.rgba, "an all-zero kick runs no kick code");
    rig.r.kick = None;
    assert_eq!(rig.shoot().rgba, plain.rgba, "and drawing is deterministic");
}

#[test]
fn ap_prev_67_view_kick_moves_the_camera_with_the_viewmodel_and_gun_kick_moves_only_the_viewmodel() {
    let Some(mut rig) = rig() else { return };
    // With nothing to draw but the sky, only the camera can change the frame.
    rig.r.model = None;
    let sky = rig.shoot();
    rig.r.kick = Some(Kick { gun_angles: [0.0, 20.0, 0.0], gun_origin: [0.0, 8.0, 0.0], ..Kick::default() });
    assert_eq!(rig.shoot().rgba, sky.rgba, "a gun kick leaves the camera (so the sky) alone");
    rig.r.kick = Some(Kick { view_angles: [-12.0, 15.0, 0.0], ..Kick::default() });
    let (max, mean) = diff(&rig.shoot(), &sky);
    eprintln!("view kick on the sky: max {max} mean {mean:.3}");
    assert!(mean > 0.05, "a view kick turns the camera");

    // With the model: a view kick that only slides the camera and model together changes little; the same slide as a
    // gun kick moves the model against a still camera.
    rig.r.model = Some(rig.plain());
    rig.r.kick = None;
    let plain = rig.shoot();
    rig.r.kick = Some(Kick { view_origin: [0.0, 6.0, 0.0], ..Kick::default() });
    let (_, together) = diff(&rig.shoot(), &plain);
    rig.r.kick = Some(Kick { gun_origin: [0.0, 6.0, 0.0], ..Kick::default() });
    let (_, alone) = diff(&rig.shoot(), &plain);
    eprintln!("slide together {together:.3}, model alone {alone:.3}");
    assert!(alone > 0.2, "a gun kick moves the model on screen");
    assert!(together < alone / 3.0, "a view kick moves the model with the camera");
}

#[test]
fn ap_prev_36_a_first_person_pose_puts_the_camera_on_its_tag() {
    let Some(mut rig) = rig() else { return };
    let model = rig.plain();
    rig.r.model = Some(model.clone());
    rig.r.camera = PreviewCamera::new([0.0, 300.0, 40.0], 0.0, 90.0);
    // The tag sits where the sphere camera does and looks the way it does (10 degrees down).
    let want = Shooter::sphere_camera();
    let tag = transform([want.pitch, want.yaw, 0.0], want.position);
    rig.r.pose = Some(Box::new(Fake { model: model.clone(), attached: Vec::new(), overlay: None, tag: Some(tag) }));
    let away = rig.shoot();
    rig.r.first_person_fov = Some(want.fov);
    let through = rig.shoot();
    rig.r.pose = None;
    rig.r.first_person_fov = None;
    rig.r.camera = want;
    let direct = rig.shoot();
    let (max, mean) = diff(&through, &direct);
    eprintln!("through the tag vs the same camera: max {max} mean {mean:.4}");
    assert!(mean < 0.1, "looking through the tag is the camera at the tag");
    assert!(diff(&away, &direct).1 > 0.5, "and not the orbit camera");
    // A wider FOV shows more.
    rig.r.pose = Some(Box::new(Fake { model, attached: Vec::new(), overlay: None, tag: Some(tag) }));
    rig.r.first_person_fov = Some(110.0);
    assert!(diff(&rig.shoot(), &direct).1 > 0.5);
}

#[test]
fn ap_prev_37_the_joints_overlay_is_drawn_after_post_and_moves_with_the_kick() {
    let Some(mut rig) = rig() else { return };
    let model = rig.plain();
    rig.r.model = Some(model.clone());
    let cam = Shooter::sphere_camera();
    let (forward, _, up) = cam.axes();
    let at = |d: f32, u: f32| [0, 1, 2].map(|i| cam.position[i] + forward[i] * d + up[i] * u);
    // A joint dead centre, with a line to one above it.
    let overlay = Overlay { segments: vec![at(40.0, 0.0), at(40.0, 6.0)], joints: vec![at(40.0, 0.0), at(40.0, 6.0)] };
    let none = rig.shoot();
    rig.r.pose = Some(Box::new(Fake { model: model.clone(), attached: Vec::new(), overlay: Some(overlay), tag: None }));
    let with = rig.shoot();
    assert_ne!(none.rgba, with.rgba, "the overlay changes the frame");
    let c = with.pixel(SIZE / 2, SIZE / 2);
    eprintln!("joint pixel {c:?}, without {:?}", none.pixel(SIZE / 2, SIZE / 2));
    // The marker is the 0.95 white laid over the finished (tonemapped, anti-aliased) image, so it is near white
    // whatever the post did under it.
    assert!(c[0] >= 235 && c[1] >= 235 && c[2] >= 235, "{c:?}");
    // A kick moves the overlay with the viewmodel: the joint leaves the centre.
    rig.r.kick = Some(Kick { gun_origin: [0.0, 8.0, 0.0], ..Kick::default() });
    let kicked = rig.shoot();
    let k = kicked.pixel(SIZE / 2, SIZE / 2);
    assert!(k[0] < 235 || k[1] < 235 || k[2] < 235, "the joint moved off the centre: {k:?}");
    // No overlay from the pose (the Joints chip off, a model with geometry) draws the plain frame.
    rig.r.kick = None;
    rig.r.pose = Some(Box::new(Fake { model, attached: Vec::new(), overlay: None, tag: None }));
    assert_eq!(rig.shoot().rgba, none.rgba);
}

#[test]
fn ap_rnd_18_depth_to_alpha_is_off_for_the_composited_viewport_and_masks_the_model_when_on() {
    let Some(mut rig) = rig() else { return };
    rig.r.model = Some(rig.plain());
    let off = rig.shoot();
    // The composited viewport's swap chain ignores alpha; what the frame leaves there is one value, not the model.
    let distinct = |i: &Image| i.rgba.as_chunks::<4>().0.iter().map(|p| p[3]).collect::<std::collections::BTreeSet<u8>>();
    eprintln!("alpha values off: {:?}", distinct(&off));
    assert!(distinct(&off).len() > 8, "off: the alpha channel is SMAA's luma, not a mask");
    rig.r.depth_to_alpha = true;
    let on = rig.shoot();
    let (covered, clear) = on.rgba.as_chunks::<4>().0.iter().fold((0, 0), |(o, c), p| if p[3] == 255 { (o + 1, c) } else { (o, c + 1) });
    eprintln!("depth to alpha: {covered} covered, {clear} not");
    eprintln!("alpha values on: {:?}", distinct(&on));
    assert!(covered > 0 && clear > 0, "on: the model's coverage is in the alpha, the sky is not");
    assert!(distinct(&on).len() <= 2, "on: the alpha is a mask");
    assert_eq!(on.pixel(SIZE / 2, SIZE / 2)[3], 255, "the middle is the model");
    assert_eq!(diff(&on, &off).0, 0, "and the colour is untouched");
}

#[test]
fn ap_rnd_39_a_static_material_draws_the_same_frame_at_any_time_and_a_time_driven_one_keeps_the_viewport_drawing() {
    let Some(mut rig) = rig() else { return };
    rig.r.time_override = None;
    rig.r.model = Some(rig.plain());
    let a = rig.shoot_at(Duration::ZERO);
    let b = rig.shoot_at(Duration::from_secs(7));
    assert_eq!(a.rgba, b.rgba, "a static material draws the identical frame at any time");
    assert!(!rig.r.stats.lock().unwrap().animates, "so a frame is drawn only when something changes");

    // Every flowing material that builds here reads cb9 time and keeps the viewport drawing; at least one shows it.
    let options = ModelOptions { skip_broken_materials: true, ..ModelOptions::default() };
    let (mut readers, mut changed) = (0, 0);
    for name in TIME_MATERIALS {
        let m = rig.sphere(name, &options);
        if !m.defaulted.is_empty() || !m.reads_scene_time() {
            continue;
        }
        readers += 1;
        rig.r.model = Some(m);
        let t0 = rig.shoot_at(Duration::ZERO);
        assert!(rig.r.stats.lock().unwrap().animates, "{name} reads cb9 time, so the viewport draws continuously");
        let t1 = rig.shoot_at(Duration::from_millis(1700));
        let (max, mean) = diff(&t0, &t1);
        eprintln!("{name}: between two times max {max} mean {mean:.3}");
        changed += usize::from(max > 0);
    }
    if readers == 0 {
        eprintln!("none of the install's flowing materials builds and reads cb9 time here; the water case is skipped");
        return;
    }
    assert!(changed > 0, "a time-driven material changes with time ({readers} read it)");
}

#[test]
fn ap_rnd_13_a_skin_material_runs_the_subsurface_pass() {
    let Some(mut rig) = rig() else { return };
    let has_sss = |m: &PreparedModel| m.materials.values().flatten().any(|p| p.contains_key(&ap_render::passes::Technique::Sss));
    let Some((name, skin)) = rig.first_usable(&SKIN_MATERIALS, has_sss) else {
        eprintln!("none of the install's skin materials builds with an SSS technique here; skipped");
        return;
    };
    eprintln!("skin material: {name}");
    let heard = Arc::new(Mutex::new(Vec::<String>::new()));
    let sink = heard.clone();
    rig.r.on_pass = Some(Arc::new(move |name: &str| sink.lock().unwrap().push(name.to_owned())));
    rig.r.model = Some(rig.plain());
    rig.shoot();
    assert!(!heard.lock().unwrap().iter().any(|n| n == "SSS Blur"), "no skin, no blur");
    rig.r.model = None;
    let sky_only = rig.shoot();
    heard.lock().unwrap().clear();
    rig.r.model = Some(skin);
    let lit = rig.shoot();
    let names = heard.lock().unwrap().clone();
    eprintln!("passes: {names:?}");
    assert!(names.iter().any(|n| n == "SSS Blur"), "the lit pass and both blurs ran");
    let centre = lit.pixel(SIZE / 2, SIZE / 2);
    assert_ne!(centre, sky_only.pixel(SIZE / 2, SIZE / 2), "the skin covers the middle");
    assert!(centre[..3].iter().any(|&c| c > 0), "lit, not black: {centre:?}");
}

#[test]
fn ap_rnd_35_a_missing_material_draws_default_nodraw_and_hidden_surfaces_are_dropped() {
    let Some(mut rig) = rig() else { return };
    let strict = ModelOptions::default();
    let lenient = ModelOptions { skip_broken_materials: true, ..ModelOptions::default() };
    let missing = "no_such_material_zz";
    assert!(prepare_meshes(&rig.data, missing, vec![preview_sphere(missing)], None, &strict).is_err(), "strict refuses a missing material");
    let m = prepare_meshes(&rig.data, missing, vec![preview_sphere(missing)], None, &lenient).expect("lenient");
    assert!(m.defaulted.contains(missing), "it draws with $default");
    assert!(m.materials.get(missing).is_some_and(Option::is_some));
    assert!(m.warnings.iter().any(|w| w.contains(missing)), "and says so: {:?}", m.warnings);

    // nodraw (also as a skinOverride's target) and hidden materials are never prepared.
    let nodraw = prepare_meshes(&rig.data, "nodraw", vec![preview_sphere("nodraw")], None, &lenient).expect("nodraw");
    assert!(nodraw.materials.is_empty());
    let overridden = prepare_meshes(&rig.data, "m", vec![preview_sphere("m")], Some("m nodraw"), &lenient).expect("override");
    assert!(overridden.materials.is_empty(), "a skinOverride to nodraw hides the surface");
    let swapped = prepare_meshes(&rig.data, "m", vec![preview_sphere("m")], Some("m $default"), &lenient).expect("swap");
    assert!(swapped.materials.contains_key("$default") && !swapped.materials.contains_key("m"), "skinOverride replaces the material");
    let hidden = prepare_meshes(&rig.data, "h", vec![preview_sphere("h")], None, &ModelOptions { hidden_materials: vec!["H".into()], ..lenient.clone() }).expect("hidden");
    assert!(hidden.materials.is_empty());
    // Nothing drawable draws the sky only, without an error.
    rig.r.model = Some(Arc::new(nodraw));
    rig.shoot();
    assert!(rig.r.stats.lock().unwrap().model_error.is_none());
}

#[test]
fn ap_rnd_37_gpu_models_are_shared_while_used_and_the_three_most_recently_released_stay_resident() {
    let Some(rig) = rig() else { return };
    let dev = DeviceResources::get(&rig.gpu, &rig.env).expect("device resources");
    let models: Vec<Arc<PreparedModel>> = (0..5).map(|_| rig.plain()).collect();
    let first = dev.acquire(&models[0]).expect("first");
    let again = dev.acquire(&models[0]).expect("again");
    assert!(Rc::ptr_eq(&first, &again), "one model, one GPU copy");
    drop(again);
    let mut weak = vec![Rc::downgrade(&first)];
    dev.release(first);
    for m in &models[1..] {
        let g = dev.acquire(m).expect("model");
        weak.push(Rc::downgrade(&g));
        dev.release(g);
    }
    let alive: Vec<bool> = weak.iter().map(|w| w.upgrade().is_some()).collect();
    assert_eq!(alive, [false, false, true, true, true], "3 idle models are kept");
    // Switching back to a kept one re-uses it (no upload).
    let kept = dev.acquire(&models[3]).expect("kept");
    assert!(Rc::ptr_eq(&kept, &weak[3].upgrade().expect("still there")));
}

#[test]
fn ap_rnd_37_attached_models_are_acquired_as_the_pose_names_them() {
    let Some(mut rig) = rig() else { return };
    let (gun, extra) = (rig.plain(), rig.plain());
    let dev = DeviceResources::get(&rig.gpu, &rig.env).expect("device resources");
    rig.r.model = Some(gun.clone());
    rig.r.pose = Some(Box::new(Fake { model: gun.clone(), attached: vec![extra.clone()], overlay: None, tag: None }));
    rig.shoot();
    let held = dev.acquire(&extra).expect("the attachment's copy");
    assert_eq!(Rc::strong_count(&held), 2, "the renderer holds the attachment's GPU copy while the pose names it");
    // The pose no longer names it: the renderer hands it back (the device keeps it idle).
    rig.r.pose = Some(Box::new(Fake { model: gun, attached: Vec::new(), overlay: None, tag: None }));
    rig.shoot();
    drop(held);
    let idle = dev.acquire(&extra).expect("idle copy");
    assert_eq!(Rc::strong_count(&idle), 1, "resident and idle: nothing draws it now");
}

#[test]
fn ap_prev_13_every_preview_shape_draws_the_material_on_all_its_surfaces() {
    let Some(rig) = rig() else { return };
    let options = ModelOptions { skip_broken_materials: true, decal_underlay: true, ..ModelOptions::default() };
    for shape in PreviewShape::ALL.into_iter().filter_map(PreviewShape::xmodel) {
        let m = prepare_shape(&rig.data, STATIC_MATERIAL, shape, &options).unwrap_or_else(|e| panic!("{shape}: {e:#}"));
        assert!(m.triangle_count(0) > 0, "{shape} has triangles");
        assert!(m.lods.iter().flat_map(|l| &l.surfaces).all(|s| s.material == STATIC_MATERIAL), "{shape}: every surface is the material");
        assert_eq!(m.materials.keys().collect::<Vec<_>>(), [STATIC_MATERIAL], "{shape}: no skinOverride swaps it");
    }
    // A decal lands on the dark shapes' own black plastic, on the others on the plain underlay.
    let decals = ["mc_mtl_main_minigun_carry_decal", "mtl_wpn_t7_loot_ar_m16_decal", "mtl_attach_t7_loot_ar_an94_decals"];
    let Some(decal) = decals.into_iter().find(|d| prepare_shape(&rig.data, d, "ape_preview_cube", &options).is_ok_and(|m| m.materials.contains_key(DECAL_UNDERLAY_MATERIAL)))
    else {
        eprintln!("skipped the underlay check: none of {decals:?} builds as a decal here");
        return;
    };
    let dark = prepare_shape(&rig.data, decal, "ape_preview_cube_reveal_dark", &options).expect("dark");
    assert!(dark.materials.contains_key("t7_plastic_black_matte") && !dark.materials.contains_key(DECAL_UNDERLAY_MATERIAL), "{:?}", dark.materials.keys());
}

#[test]
fn ap_rnd_08_a_tessellated_decal_lands_on_an_underlay_drawn_through_its_tessellation() {
    let Some(mut rig) = rig() else { return };
    // The blak tessellated decals; skipped on an install without them. Their programs may not be in APE's caches yet,
    // so this data compiles what is missing (into the rig's temp cache).
    let data = RenderData::open(&rig.data.install.root, DataOptions { apex_cache_root: Some(rig._cache.path().to_path_buf()), ..DataOptions::default() }).expect("install data");
    // mud_puddle_decal_hd is lit_decal_reveal_plus_height: a volume decal that only tessellates in the preview.
    let decals = ["tess_test_decal_conform", "tess_test_decal", "mud_puddle_decal_hd"];
    let options = ModelOptions { skip_broken_materials: true, decal_underlay: true, ..ModelOptions::default() };
    let mut checked = 0;
    for decal in decals {
        let Ok(m) = prepare_meshes(&data, decal, vec![preview_sphere(decal)], None, &options) else { continue };
        let Some(Some(passes)) = m.materials.get(decal) else { continue };
        if !passes.get(&ap_render::passes::Technique::GbufferDecal).is_some_and(|p| p.tessellates()) {
            continue;
        }
        let twin = format!("{DECAL_UNDERLAY_MATERIAL}|{decal}");
        let underlay = m.materials.get(&twin).and_then(Option::as_ref).unwrap_or_else(|| panic!("{decal}: no tessellated underlay in {:?}", m.materials.keys()));
        assert!(underlay[&ap_render::passes::Technique::Gbuffer].tessellates(), "{decal}: the underlay has the decal's relief");
        assert!(m.lods[0].surfaces.iter().any(|s| s.material == twin), "{decal}: the twin surface draws it");
        rig.r.model = Some(Arc::new(m));
        rig.shoot();
        assert!(rig.r.stats.lock().unwrap().model_error.is_none(), "{decal}: drawn");
        checked += 1;
    }
    if checked == 0 {
        eprintln!("skipped: none of {decals:?} is a tessellated decal here");
    }
}

#[test]
fn ap_prev_42_a_baked_sky_lights_like_the_led_and_a_sky_that_cant_draw_lights_as_day() {
    use ap_render::environment::{Environment, Light};
    use ap_render_data::lighting::PreviewLightState;
    let Some(rig) = rig() else { return };
    let env = Arc::new(Environment::load(rig.data.clone()).expect("lighting"));
    // APE's Day state, baked as if it were any other SSI: its probe exposure and colour come back within 5%.
    let day = env.state(PreviewLightState::Day).clone();
    let bake = env.bake(&day.ssi_name).expect("bake");
    let near = |a: f32, b: f32| (a - b).abs() <= 0.05 * b.abs();
    assert!(near(bake.exposure, day.global_probe_exposure()), "P {} vs the LED's {}", bake.exposure, day.global_probe_exposure());
    let (c, l) = (bake.average_cube_color, day.average_global_probe_color());
    assert!(near(c.x, l.x) && near(c.y, l.y) && near(c.z, l.z), "colour {c:?} vs the LED's {l:?}");
    assert_eq!(bake.reflection_mips.len(), day.probe_state().reflection_mips.len());
    assert_eq!(bake.irradiance_textures.each_ref().map(Vec::len), day.probe_state().irradiance_textures.each_ref().map(Vec::len));
    // An SSI with no drawable sky: the bake says why, and the light falls back to Day.
    let nothing = Light::Ssi("no_such_ssi_zz".into());
    assert!(env.bake("no_such_ssi_zz").is_err());
    assert!(env.light_error(&nothing).is_some());
    assert_eq!(env.lighting(&nothing).ssi_name, day.ssi_name);
}

/// Per pixel of a depth-to-alpha frame: how far it is from the nearest pixel that is the model's (`model`) or the
/// sky's (not), in pixels, capped at `reach`; 0 on such a pixel itself.
fn distance_from(on: &Image, model: bool, reach: u32) -> Vec<u32> {
    let (w, h) = (on.width as i32, on.height as i32);
    let is_model = |x: i32, y: i32| on.pixel(x as u32, y as u32)[3] == 255;
    (0..h)
        .flat_map(|y| (0..w).map(move |x| (x, y)))
        .map(|(x, y)| {
            if is_model(x, y) == model {
                return 0;
            }
            let r = reach as i32;
            let mut best = reach;
            for dy in -r..=r {
                for dx in -r..=r {
                    let (nx, ny) = (x + dx, y + dy);
                    if nx >= 0 && ny >= 0 && nx < w && ny < h && is_model(nx, ny) == model {
                        best = best.min(dx.unsigned_abs().max(dy.unsigned_abs()));
                    }
                }
            }
            best
        })
        .collect()
}

#[test]
fn the_skybox_blur_softens_the_sky_alone_and_off_is_the_byte_identical_frame() {
    let Some(mut rig) = rig() else { return };
    rig.r.model = Some(rig.plain());
    // The alpha says which pixels are the model's.
    rig.r.depth_to_alpha = true;
    let plain = rig.shoot();
    rig.r.skybox_blur = 0.0;
    assert_eq!(rig.shoot().rgba, plain.rgba, "0%: the pass is not run");
    rig.r.skybox_blur = 0.5;
    let soft = rig.shoot();
    assert_ne!(soft.rgba, plain.rgba, "50%: the frame changes");
    assert_eq!(rig.shoot().rgba, soft.rgba, "and is drawn the same every time");

    // Not one of the model's own pixels changes (those SMAA can reach from the outline aside: 4 pixels in).
    let from_sky = distance_from(&plain, false, 6);
    let from_model = distance_from(&plain, true, 12);
    let px = |i: &Image, n: usize| [i.rgba[n * 4], i.rgba[n * 4 + 1], i.rgba[n * 4 + 2]];
    let pixels = (SIZE * SIZE) as usize;
    let inside: Vec<usize> = (0..pixels).filter(|&n| from_sky[n] >= 4).collect();
    assert!(inside.len() > 200, "the sphere fills a good part of the frame: {}", inside.len());
    let changed = inside.iter().filter(|&&n| px(&soft, n) != px(&plain, n)).count();
    assert_eq!(changed, 0, "of {} pixels inside the model", inside.len());
    let alpha = |i: &Image| i.rgba.iter().skip(3).step_by(4).copied().collect::<Vec<u8>>();
    assert_eq!(alpha(&soft), alpha(&plain), "and its coverage is the same");

    // The sky is smoother: less difference between neighbours, away from the model's outline.
    let roughness = |i: &Image| {
        let mut sum = 0u64;
        for y in 0..SIZE {
            for x in 0..SIZE - 1 {
                let (a, b) = ((y * SIZE + x) as usize, (y * SIZE + x + 1) as usize);
                if from_model[a] >= 4 && from_model[b] >= 4 {
                    sum += (0..3).map(|c| u64::from(px(i, a)[c].abs_diff(px(i, b)[c]))).sum::<u64>();
                }
            }
        }
        sum
    };
    let (rough, smooth) = (roughness(&plain), roughness(&soft));
    eprintln!("sky roughness: {rough} sharp, {smooth} at 50%");
    assert!(smooth * 2 < rough || rough == 0, "the sky's detail is blurred away");

    // No halo: beside the model the blurred sky is the sky a model-less frame blurs to, not the frame's clear colour
    // leaking out from under the model.
    rig.r.model = None;
    let sky_soft = rig.shoot();
    let ring: Vec<usize> = (0..pixels).filter(|&n| (4..=8).contains(&from_model[n])).collect();
    let far: Vec<usize> = (0..pixels).filter(|&n| from_model[n] >= 12).collect();
    let mean = |set: &[usize]| set.iter().map(|&n| (0..3).map(|c| f64::from(px(&soft, n)[c].abs_diff(px(&sky_soft, n)[c]))).sum::<f64>() / 3.0).sum::<f64>() / set.len().max(1) as f64;
    eprintln!("blurred sky with and without the model: {:.2} beside it ({} px), {:.2} far from it ({} px)", mean(&ring), ring.len(), mean(&far), far.len());
    assert!(mean(&far) < 0.5, "far from the model the sky is blurred as if it were not there");
    assert!(mean(&ring) < 6.0, "beside it too, near enough: no halo");

    // More blur reaches further; and off again is the plain frame, byte for byte.
    rig.r.model = Some(rig.plain());
    rig.r.skybox_blur = 1.0;
    let studio = roughness(&rig.shoot());
    eprintln!("sky roughness at 100%: {studio}");
    assert!(studio <= smooth);
    rig.r.skybox_blur = 0.0;
    assert_eq!(rig.shoot().rgba, plain.rgba, "back at 0% the frame is the plain one");
}

#[test]
fn a_studio_or_solid_background_hides_the_sky_alone_and_the_skybox_is_the_byte_identical_frame() {
    use ap_render::passes::background::Background;
    let Some(mut rig) = rig() else { return };
    rig.r.model = Some(rig.plain());
    rig.r.depth_to_alpha = true;
    let plain = rig.shoot();
    rig.r.background = Background::Skybox;
    assert_eq!(rig.shoot().rgba, plain.rgba, "the skybox is APE's frame");

    let from_sky = distance_from(&plain, false, 6);
    let px = |i: &Image, n: usize| [i.rgba[n * 4], i.rgba[n * 4 + 1], i.rgba[n * 4 + 2]];
    let pixels = (SIZE * SIZE) as usize;
    let inside: Vec<usize> = (0..pixels).filter(|&n| from_sky[n] >= 4).collect();
    let from_model = distance_from(&plain, true, 6);
    let outside: Vec<usize> = (0..pixels).filter(|&n| from_model[n] >= 4).collect();
    assert!(!inside.is_empty() && !outside.is_empty());
    let alpha = |i: &Image| i.rgba.iter().skip(3).step_by(4).copied().collect::<Vec<u8>>();
    for background in [Background::Studio { grid: false }, Background::Studio { grid: true }, Background::Solid { shade: 0.25 }] {
        // The blur is for the sky only: set, it changes nothing behind another background.
        rig.r.skybox_blur = 0.0;
        rig.r.background = background;
        let shot = rig.shoot();
        rig.r.skybox_blur = 0.8;
        assert_eq!(rig.shoot().rgba, shot.rgba, "{background:?}: the blur isn't run");
        assert_eq!(rig.shoot().rgba, shot.rgba, "{background:?}: drawn the same every time");
        assert_ne!(shot.rgba, plain.rgba, "{background:?}: the sky is gone");
        // The model is lit and shaded as under the sky: not one of its pixels changes, nor its coverage.
        let changed = inside.iter().filter(|&&n| px(&shot, n) != px(&plain, n)).count();
        assert_eq!(changed, 0, "{background:?}: of {} pixels inside the model", inside.len());
        assert_eq!(alpha(&shot), alpha(&plain), "{background:?}: the same coverage");
        // What is behind it is neutral grey.
        let grey = outside.iter().all(|&n| {
            let [r, g, b] = px(&shot, n);
            r.abs_diff(g) <= 2 && g.abs_diff(b) <= 2
        });
        assert!(grey, "{background:?}: a neutral background");
        if let Background::Solid { .. } = background {
            let first = px(&shot, outside[0]);
            assert!(outside.iter().all(|&n| px(&shot, n).iter().zip(first).all(|(a, b)| a.abs_diff(b) <= 1)), "one grey");
            // 25% grey on screen, near enough through the game's tonemap.
            assert!((50..=80).contains(&first[0]), "the shade lands near its level: {first:?}");
        }
    }
    rig.r.skybox_blur = 0.0;
    rig.r.background = Background::Skybox;
    assert_eq!(rig.shoot().rgba, plain.rgba, "back on the skybox the frame is the plain one");
}

#[test]
fn a_loader_is_drawn_only_where_nothing_is_on_screen_on_the_live_clock_and_never_in_a_deterministic_frame() {
    use ap_render::preview::loader;
    let Some(mut rig) = rig() else { return };
    rig.r.model = Some(rig.plain());
    let plain = rig.shoot();
    let loader_on = |rig: &Rig| rig.r.stats.lock().unwrap().loader;
    let ms = Duration::from_millis;
    // The loader's clock, stepped by hand; a load whose loader came up at 1 s.
    let at = |rig: &mut Rig, t: u64| rig.r.loader_time = Some(ms(t));
    at(&mut rig, 2000);

    // Deterministic frames (`time_override`, as the rig and every capture sets it): told a load is showing, nothing.
    rig.r.loading_since = Some(ms(1000));
    assert_eq!(rig.shoot().rgba, plain.rgba, "a frame with its time set never has a loader");
    assert!(!loader_on(&rig));

    // On the live clock, with the model on screen: a reload leaves the render alone, byte for byte, all through.
    rig.r.time_override = None;
    let live = rig.shoot();
    for step in 0..6 {
        at(&mut rig, 2000 + step * 400);
        assert_eq!(rig.shoot().rgba, live.rgba, "a reload never draws over the model");
        assert!(!loader_on(&rig));
    }
    rig.r.loading_since = None;
    assert_eq!(rig.shoot().rgba, live.rgba, "and its end is no event either");

    // With nothing on screen: the loader, which is the whole picture (the theme's dark viewport, its dots and its
    // network).
    rig.r.model = None;
    let sky = rig.shoot();
    at(&mut rig, 10_000);
    rig.r.loading_since = Some(ms(9000));
    let cold = rig.shoot();
    assert!(loader_on(&rig));
    let (max, mean) = diff(&cold, &sky);
    eprintln!("cold loader over the empty frame: max {max} mean {mean:.2}");
    assert!(mean > 20.0, "the loader replaces the empty frame");
    let dark = cold.rgba.as_chunks::<4>().0.iter().filter(|p| p[0] < 70 && p[1] < 70 && p[2] < 90).count();
    assert!(dark * 10 > cold.rgba.len() / 4 * 9, "{dark} pixels are the empty viewport's colour");
    // The same moment is the same frame: the loader is its clock's and nothing else's; and it moves with the clock.
    assert_eq!(rig.shoot().rgba, cold.rgba);
    at(&mut rig, 12_000);
    assert_ne!(rig.shoot().rgba, cold.rgba);
    // The user's choice of no animation: the plain frame.
    rig.r.loader_animated = false;
    assert_eq!(rig.shoot().rgba, sky.rgba, "Minimal: no loader");
    rig.r.loader_animated = true;

    // The model lands: the loader fades over a moment, and then the fresh frame is there, byte for byte.
    at(&mut rig, 14_000);
    rig.r.loading_since = Some(ms(13_000));
    rig.shoot();
    rig.r.loading_since = None;
    rig.r.model = Some(rig.plain());
    rig.shoot();
    assert!(loader_on(&rig), "the fade is the loader's last moment");
    at(&mut rig, 14_000 + loader::FADE_OUT.as_millis() as u64 / 2);
    let fading = rig.shoot();
    assert!(loader_on(&rig) && diff(&fading, &live).0 > 0, "half way through it");
    at(&mut rig, 14_000 + loader::FADE_OUT.as_millis() as u64);
    assert_eq!(rig.shoot().rgba, live.rgba, "settled: the fresh frame, byte for byte");
    assert!(!loader_on(&rig));
}
