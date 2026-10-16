//! The scene data over a real Black Ops III install, read-only. Skipped unless `APEX_TEST_BO3` names the install.
//!
//! * `assetviewer.led` and `source_data\ssi.gdt` become the four preview lighting states.
//! * A sample of the install's xmesh caches become CPU meshes (and GPU-shaped meshes), and a sample of its xanim caches
//!   are bound to the skeleton of the model they were made for and evaluated.
//! * The image cache's index finds the built-in images the lighting needs.
//!
//! With `APEX_SCENE_ORACLE` naming a summary of the same LED printed by the C# oracle (`oracle-scene led`), the LED is also
//! compared with it. Nothing from the install is copied anywhere.

#![allow(clippy::expect_used, clippy::unwrap_used, clippy::panic, reason = "a test fails by panicking")]

#![allow(clippy::print_stderr, reason = "the corpus numbers are the point of this test")]
#![allow(clippy::disallowed_methods, reason = "integration test reads a BO3 install, read only")]

mod scene_support;

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Instant;

use ap_render_data::animation::{AnimClip, AnimSkeleton, XAnimClip, XAnimType};
use ap_render_data::assets::image_cache::FileSigner;
use ap_render_data::assets::{BuiltinImages, GpuMesh, ImageCache, ImageClass, XAnimData, XMeshData};
use ap_render_data::lighting::{LedFile, LightingStates, PreviewLightState};
use scene_support::*;

fn install() -> Option<PathBuf> {
    std::env::var("APEX_TEST_BO3").ok().map(PathBuf::from).filter(|p| p.is_dir())
}

/// Every `step`-th entry of a directory listing, sorted: a stable sample across the alphabet.
fn sample(dir: &Path, step: usize) -> Vec<PathBuf> {
    let mut all: Vec<PathBuf> = std::fs::read_dir(dir).map(|rd| rd.flatten().map(|e| e.path()).collect()).unwrap_or_default();
    all.sort();
    all.into_iter().step_by(step.max(1)).collect()
}

#[test]
fn ap_prev_corpus_the_installs_led_and_ssi_become_the_four_lighting_states() {
    let Some(root) = install() else { return };
    let started = Instant::now();
    let led_path = LightingStates::led_path(&root);
    let led = LedFile::load(&led_path).expect("assetviewer.led parses");
    let states = LightingStates::load(&led_path, Some(&LightingStates::ssi_gdt_path(&root)), None).expect("the lighting states load");
    eprintln!("assetviewer.led: {} volumes, {} lumps, {} states in {:?}", led.volumes.len(), led.lumps.len(), states.states.len(), started.elapsed());

    assert_eq!(led.version, 29);
    let vol = &led.volumes[0];
    assert_eq!(states.states.len(), 4, "morning, day, sunset and night");
    for (i, kind) in PreviewLightState::ALL.iter().enumerate() {
        let p = states.get(*kind).expect("the state is there");
        assert_eq!(p.state as usize, i);
        let ssi = p.ssi_name.as_str();
        assert!(ssi.starts_with("default_"), "{ssi}");
        let sun = p.sun.as_ref().unwrap_or_else(|| panic!("{ssi} is in ssi.gdt"));
        assert!(sun.intensity() > 0.0 && sun.linear_color().x >= 0.0 && (sun.world_direction().length() - 1.0).abs() < 1e-5, "{ssi}: {sun:?}");
        assert!(sun.ev_min <= sun.ev_max, "{ssi}");
        let exposure = p.exposure().expect("with a sun there is an exposure");
        assert!(exposure.is_finite() && exposure > 0.0, "{ssi}: {exposure}");

        // The uploads are the sizes the shaders expect: 32^3 voxels per ambient-cube axis as BC6H, a 256 cube.
        let (nx, ny, nz) = p.probe_config.voxel_dimensions;
        for v in p.probe_volumes() {
            assert_eq!(v.data.len() as i32, (nx / 4) * (ny / 4) * (2 * nz) * 16, "{ssi} irradiance volume");
            assert_eq!(v.row_pitch() * (v.height / 4).max(1) * v.depth, v.data.len() as i32);
        }
        let refl = p.reflection();
        assert_eq!(refl.face_size, 256, "{ssi}");
        assert_eq!(refl.mip_count(), 7, "256 down to the 4x4 block");
        for (m, faces) in refl.mips.iter().enumerate() {
            let side = (refl.face_size >> m).max(1);
            let blocks = ((side + 3) / 4) * ((side + 3) / 4);
            assert!(faces.iter().all(|f| f.len() as i32 == blocks * 16), "{ssi} mip {m}");
        }
        assert!(!p.sun_shadow_tree().is_empty(), "{ssi}");
        assert!(p.global_probe_exposure() > 0.0);
        assert!(p.global_probe_data(ap_render_data::assets::math::Vec3::new(-200.0, 0.0, 80.0)).iter().all(|f| f.is_finite()));
        let sst = p.sun_shadow_tree_source_tree();
        assert_eq!(sst.world_to_sst_transform.len(), 16);
        assert!(!sst.mips.is_empty() && sst.mips[0].len() > 1);
    }
    assert_eq!(vol.light_state_info.len(), 4);
    assert_eq!(vol.probes.len(), 1, "one probe, the global one");

    if let Ok(oracle) = std::env::var("APEX_SCENE_ORACLE") {
        let want: Vec<String> = std::fs::read_to_string(&oracle).expect("the oracle summary reads").lines().map(str::to_string).collect();
        // The export info spans several lines: compare from the first line that starts a record.
        let got = led_summary(&led);
        let join = |v: &[String]| v.join("\n");
        assert_eq!(join(&want), join(&got), "the LED differs from the C# oracle's");
        eprintln!("assetviewer.led matches the C# oracle ({} lines)", want.len());
    }
}

#[test]
fn ap_data_corpus_a_sample_of_xmesh_caches_loads_into_cpu_and_gpu_meshes() {
    let Some(root) = install() else { return };
    let dir = root.join("share/assetconvert/ToolsGfx/xmeshes/v39");
    let folders = sample(&dir, 40);
    let started = Instant::now();
    let (mut files, mut surfaces, mut verts, mut tris, mut skinned, mut skipped) = (0, 0, 0, 0, 0, 0);
    for folder in &folders {
        for f in sample(folder, 7).into_iter().take(3) {
            let Ok(meta) = std::fs::metadata(&f) else { continue };
            if meta.len() <= 4 {
                skipped += 1;
                continue;
            }
            let mesh = XMeshData::load(&f, &Lz4Files).unwrap_or_else(|e| panic!("{}: {e}", f.display()));
            assert_eq!(mesh.bones.len(), mesh.base_mats.len(), "{}", f.display());
            // The GPU form: 16-bit indices hold, every index points at a vertex, the bone indices are in range.
            match GpuMesh::from_xmesh(&mesh) {
                Ok(gpu) => {
                    for (s, cpu) in gpu.surfaces.iter().zip(&mesh.surfaces) {
                        assert_eq!(s.indices.len(), s.triangle_count * 21);
                        assert!(s.indices.iter().all(|&i| usize::from(i) < s.vertices.len().max(1)), "{} {}", f.display(), s.material);
                        for v in &cpu.vertices {
                            assert!(v.position.x.is_finite() && v.position.y.is_finite() && v.position.z.is_finite(), "{}", f.display());
                        }
                    }
                    assert!(gpu.bounds_min.x <= gpu.bounds_max.x || gpu.surfaces.is_empty());
                    assert_eq!(gpu.bind_pose.len(), mesh.bones.len());
                }
                Err(e) => assert!(e.to_string().contains("65534"), "{}: {e}", f.display()),
            }
            if let Some(sk) = AnimSkeleton::from_xmesh(&mesh) {
                skinned += 1;
                assert_eq!(sk.bone_count(), mesh.bones.len());
                assert!(sk.root_count() >= 1);
            }
            files += 1;
            surfaces += mesh.surfaces.len();
            verts += mesh.total_vertices();
            tris += mesh.total_triangles();
        }
    }
    eprintln!("xmesh: {files} files from {} folders ({skinned} with a skeleton, {skipped} header-only skipped): {surfaces} surfaces, {verts} vertices, {tris} triangles in {:?}", folders.len(), started.elapsed());
    assert!(files >= 100, "only {files} xmesh files were sampled");
}

#[test]
fn ap_prev_corpus_a_sample_of_xanim_caches_binds_to_the_model_they_were_made_for_and_evaluates() {
    let Some(root) = install() else { return };
    let tools = root.join("share/assetconvert/ToolsGfx");
    let anims = sample(&tools.join("xanims/v11"), 3);
    let started = Instant::now();
    let (mut played, mut with_motion, mut matched_total, mut no_model, mut notes) = (0, 0, 0usize, 0, 0usize);
    let (mut list, mut results) = (Vec::new(), Vec::new());
    for folder in &anims {
        for f in sample(folder, 1).into_iter().take(2) {
            let Ok(meta) = std::fs::metadata(&f) else { continue };
            if meta.len() <= 4 {
                continue;
            }
            let data = XAnimData::load(&f, &Lz4Files).unwrap_or_else(|e| panic!("{}: {e}", f.display()));
            assert!(data.framerate > 0.0 || data.frame_count <= 1, "{}", f.display());
            assert_eq!(data.delta_rotations.len(), data.delta_translations.len());
            for b in &data.bones {
                assert_eq!(b.rotations.len(), b.translations.len());
                assert_eq!(b.extra.len(), b.rotations.len() * 16);
            }
            notes += data.notetracks.len();

            // `<anim>_<hash>_<model>_<hash>.lz4`: the model's xmesh folder is the model name, with or without _lod0.
            let stem = f.file_stem().unwrap().to_string_lossy().into_owned();
            let anim = folder.file_name().unwrap().to_string_lossy().into_owned();
            let rest = stem.strip_prefix(&format!("{anim}_")).unwrap_or(&stem);
            let parts: Vec<&str> = rest.split('_').collect();
            let model_parts = &parts[1.min(parts.len())..parts.len().saturating_sub(1)];
            let model = model_parts.join("_").to_lowercase();
            let mesh_dir = [tools.join("xmeshes/v39").join(&model), tools.join("xmeshes/v39").join(format!("{model}_lod0"))].into_iter().find(|d| d.is_dir());
            let Some(mesh_dir) = mesh_dir else {
                no_model += 1;
                continue;
            };
            let Some(mesh_file) = sample(&mesh_dir, 1).into_iter().find(|p| {
                p.file_name().is_some_and(|n| n.to_string_lossy().starts_with("pct100_")) && std::fs::metadata(p).is_ok_and(|m| m.len() > 4)
            }) else {
                no_model += 1;
                continue;
            };
            let mesh = XMeshData::load(&mesh_file, &Lz4Files).unwrap_or_else(|e| panic!("{}: {e}", mesh_file.display()));
            let Some(sk) = AnimSkeleton::from_xmesh(&mesh).map(Arc::new) else {
                no_model += 1;
                continue;
            };
            let ty = if data.delta_rotations.iter().any(|q| q.w != 1.0) { XAnimType::Delta } else { XAnimType::Relative };
            list.push(format!("{}|{}|{}", mesh_file.display(), f.display(), ty.to_gdt()));
            let clip = Arc::new(XAnimClip::new(Arc::new(data), ty)) as Arc<dyn AnimClip>;
            let mut pose = Arc::clone(&clip).bind(Arc::clone(&sk));
            let mut buf = vec![0.0f32; sk.bone_count() * 16];
            let mut hashes = Vec::new();
            for t in [0.0f32, 0.25, 0.5, 0.999, 1.0] {
                pose.evaluate(t, &mut buf);
                assert!(buf.iter().all(|f| f.is_finite()), "{} at {t}: a non-finite bone value", f.display());
                hashes.push(format!("{:016x}", fnv(&buf)));
            }
            results.push(format!("{} matched={} h={}", results.len(), pose.matched_bones(), hashes.join(",")));
            played += 1;
            matched_total += pose.matched_bones();
            if pose.matched_bones() > 0 {
                with_motion += 1;
            }
            let _ = pose.posed_bone_bounds(0.0);
            assert!(clip.duration() >= 0.0);
        }
    }
    eprintln!("xanim: {played} clips evaluated on their model ({with_motion} with matched bones, {matched_total} bone matches, {notes} notetracks), {no_model} without a model found, in {:?}", started.elapsed());
    assert!(played >= 20, "only {played} xanim clips were played");
    // The poses against the C# ones: write the sample (`APEX_SCENE_POSE_LIST`), run `oracle-scene poses` over it, and point
    // `APEX_SCENE_POSE_ORACLE` at its output.
    if let Ok(path) = std::env::var("APEX_SCENE_POSE_LIST") {
        std::fs::write(&path, list.join("
") + "
").expect("the list writes");
    }
    if let Ok(path) = std::env::var("APEX_SCENE_POSE_ORACLE") {
        let want = std::fs::read_to_string(&path).expect("the oracle output reads");
        let want: Vec<&str> = want.lines().collect();
        assert_eq!(want.len(), results.len(), "the oracle ran over another sample");
        let bad: Vec<String> = want
            .iter()
            .zip(&results)
            .enumerate()
            .filter(|(_, (w, g))| **w != g.as_str())
            .map(|(i, (w, g))| format!("C#:   {w}
Rust: {g}
  {}", list[i]))
            .collect();
        assert!(bad.is_empty(), "{} of {} poses differ from the C# oracle's:
{}", bad.len(), want.len(), bad.iter().take(3).cloned().collect::<Vec<_>>().join("
"));
        eprintln!("{} xanim poses match the C# oracle bit for bit", want.len());
    }
    assert!(with_motion * 2 >= played, "most clips should drive some bones ({with_motion} of {played})");
}

/// FNV-1a over the float bits, as the oracle hashes a bone buffer.
fn fnv(buf: &[f32]) -> u64 {
    let mut h: u64 = 14695981039346656037;
    for x in buf {
        for b in x.to_bits().to_le_bytes() {
            h ^= u64::from(b);
            h = h.wrapping_mul(1099511628211);
        }
    }
    h
}

struct NoSigner;

impl FileSigner for NoSigner {
    fn file_signature(&self, _: &Path) -> Option<String> {
        None
    }
}

#[test]
fn ap_data_corpus_the_image_cache_index_finds_the_lightings_builtin_images() {
    let Some(root) = install() else { return };
    let tools = root.join("share/assetconvert/ToolsGfx");
    let started = Instant::now();
    let cache = ImageCache::new(tools.join("images/v20"), root.join("texture_assets"), Vec::new(), Arc::new(NoSigner));
    let n = cache.find_by_source_name("env_brdf_generic.tif").len();
    eprintln!("image index built; env_brdf_generic.tif has {n} entries; {:?}", started.elapsed());

    let brdf = LightingStates::load_env_brdf(&cache, &Lz4Files).expect("reads").expect("$env_brdf_generic is cached");
    assert_eq!((brdf.dxgi_format, brdf.width(), brdf.height(), brdf.mip_count()), (49, 64, 64, 1), "R8G8_UNORM 64x64: {}", brdf.describe());

    let mut found = 0;
    for name in BuiltinImages::names() {
        if let Some(img) = BuiltinImages::load(&cache, name, None, &Lz4Files).unwrap_or_else(|e| panic!("{name}: {e}")) {
            found += 1;
            assert!(img.width() > 0 && img.height() > 0 && img.mip_count() > 0, "{name}");
        }
    }
    eprintln!("{found} of {} built-in images are in the cache", BuiltinImages::names().count());
    assert!(found >= 20);
    // Name-only matches prefer the class asked for.
    let normal = BuiltinImages::load(&cache, "$identitynormalmap", Some(ImageClass::Normal), &Lz4Files).unwrap();
    assert!(normal.is_some_and(|i| i.dxgi_format != 0));

    // A sample of image files decodes whole.
    let settings = sample(&tools.join("images/v20"), 6);
    let mut decoded = 0;
    for dir in &settings {
        for f in sample(dir, 97).into_iter().take(3) {
            if std::fs::metadata(&f).is_ok_and(|m| m.len() > 4) {
                ImageCache::load_file(&f, &Lz4Files).unwrap_or_else(|e| panic!("{}: {e}", f.display()));
                decoded += 1;
            }
        }
    }
    eprintln!("{decoded} sampled image files decode");
    assert!(decoded >= 20);
}

#[test]
fn ap_data_55_corpus_the_locator_finds_apes_own_caches_by_exact_hash() {
    use ap_render_data::assets::{CacheDirs, CacheMatch, CacheOrigin, CachePolicy, ModelCacheLocator, ToolsGfxBackend, XBinCache};
    use ap_render_data::conversion::{ApexToolsGfxCache, ConversionLog};
    use ap_render_data::hashing::XModelLodParameters;

    let Some(root) = install() else { return };
    // The model Shots' auto-LOD checks use: three auto LODs in APE's cache (ww2_house_assets.gdt has customAutogenParams 0).
    let rel = Path::new("world_war_2").join("xmodels").join("aac_armoire_closed_body").join("aac_armoire_closed_body_lod0.xmodel_bin");
    let bin = root.join("model_export").join(rel);
    if !bin.is_file() || !root.join("share/assetconvert/ToolsGfx/xmeshes/v39/aac_armoire_closed_body_lod0").is_dir() {
        eprintln!("SKIP the install's aac_armoire_closed_body caches are not here");
        return;
    }
    let scratch = std::env::temp_dir().join(format!("ap-render-data-corpus-{}", std::process::id()));
    let apex = Arc::new(ApexToolsGfxCache::new(&scratch));
    let locator = ModelCacheLocator::new(
        CacheDirs::for_install(&root, &apex),
        ToolsGfxBackend::new(Arc::clone(&apex), ConversionLog::new()),
        CachePolicy { convert_missing: false, ..CachePolicy::default() },
        None,
    );
    let p = XModelLodParameters::default();
    let mut faces = Vec::new();
    for pct in [100u32, 50, 25, 12] {
        let loc = if pct == 100 { locator.find_xmesh(&bin, &p, 100, None) } else { locator.find_autogen_xmesh(&bin, &p, pct, None) }
            .unwrap_or_else(|| panic!("no xmesh cache for {pct}%"));
        if pct == 100 {
            assert_eq!((loc.match_kind, loc.origin), (CacheMatch::Exact, CacheOrigin::Ape), "the recomputed hash names APE's own file: {:?}", loc.path);
        }
        let mesh = XMeshData::load(&loc.path, &Lz4Files).expect("loads");
        faces.push(GpuMesh::from_xmesh(&mesh).expect("packs").surfaces.iter().map(|s| s.triangle_count).sum::<usize>());
    }
    eprintln!("aac_armoire_closed_body LODs: {faces:?} faces");
    assert!(faces.iter().all(|f| *f > 0) && faces.windows(2).all(|w| w[0] > w[1]), "each LOD has fewer faces: {faces:?}");
    // The xbin (material list) is APE's exact file too for a model whose export has not been touched since: count the
    // exact hits over the first models of the same folder that have an xbin cache.
    let models = root.join("model_export").join("world_war_2").join("xmodels");
    let (mut exact, mut by_name) = (0, 0);
    for d in sample(&models, 1) {
        let Some(stem) = d.file_name().map(|n| n.to_string_lossy().to_lowercase()) else { continue };
        let bin = d.join(format!("{stem}_lod0.xmodel_bin"));
        if !bin.is_file() || !root.join("share/assetconvert/ToolsGfx/xbins/v1").join(format!("{stem}_lod0")).is_dir() {
            continue;
        }
        let xbin = locator.find_xbin(&bin).expect("an xbin cache");
        assert_eq!(xbin.origin, CacheOrigin::Ape);
        let materials = XBinCache::load(&xbin.path, &Lz4Files).expect("loads");
        assert!(!materials.is_empty() && materials.iter().all(|m| !m.is_empty()), "{materials:?}");
        match xbin.match_kind {
            CacheMatch::Exact => exact += 1,
            CacheMatch::ByName => by_name += 1,
        }
        if exact + by_name >= 40 {
            break;
        }
    }
    eprintln!("xbin caches: {exact} found by exact hash, {by_name} only by name (the export changed since APE converted it)");
    assert!(exact > 0 || by_name == 0, "no xbin key matched APE's: the key is wrong");
    // Nothing was converted or written.
    assert!(locator.backend().log().events().is_empty());
    let _ = std::fs::remove_dir_all(&scratch);
}
