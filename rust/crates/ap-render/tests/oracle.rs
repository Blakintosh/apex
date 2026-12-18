//! ap-render against the C# renderer (AP-RND-42): the oracle (`oracle/`, Apex 0.4.4's own Apex.Render) rendered the
//! cases of `oracle/cases.txt` to PNGs with a manifest of the exact cameras; this draws the same frames and compares
//! them pixel by pixel. It runs only when `APEX_TEST_BO3` (the install) and `APEX_RENDER_ORACLE` (the oracle's out dir)
//! are set; the renders are Activision content and never in the repository. The Rust frames and a difference image go
//! to `<oracle dir>/rust`, and `report.txt` there lists max and mean error per image.
//!
//! Both sides read APE's caches only (`APEX_TOOLSGFX_CACHE=ape-only` for the oracle; this test uses that policy unless
//! the variable says otherwise), so the comparison is of the renderers alone.

// allow: the per-image numbers are the test's report.
#![allow(clippy::print_stderr)]
// allow: the helpers of a test fail it the way the test itself does.
#![allow(clippy::expect_used, clippy::panic)]
#![cfg(windows)]

use std::path::{Path, PathBuf};
use std::sync::Arc;

use ap_render::assets::shapes::preview_sphere;
use ap_render::assets::anim::load_cached_clip;
use ap_render::assets::{ClipPose, ModelOptions, PreviewPose, PreparedModel, prepare_meshes, prepare_model};
use ap_render_data::assets::gdt::GdtLookup;
use ap_render::data::{DataOptions, RenderData};
use ap_render::environment::Environment;
use ap_render::scene::PreviewCamera;
use ap_render::shooter::Shooter;
use ap_render_data::conversion::CachePolicy;
use ap_render_data::lighting::PreviewLightState;

/// Largest per-channel difference allowed anywhere, and mean over all channels.
const MAX_ERROR: u8 = 24;
const MEAN_ERROR: f64 = 0.5;

struct Case {
    file: String,
    kind: String,
    name: String,
    state: PreviewLightState,
    size: u32,
    camera: PreviewCamera,
    /// An anim's normalised time.
    t: f32,
}

fn hex(s: &str) -> f32 {
    f32::from_bits(u32::from_str_radix(s, 16).expect("hex float"))
}

fn state(s: &str) -> PreviewLightState {
    match s {
        "Day" => PreviewLightState::Day,
        "Sunset" => PreviewLightState::Sunset,
        "Night" => PreviewLightState::Night,
        _ => PreviewLightState::Morning,
    }
}

fn manifest(dir: &Path) -> Vec<Case> {
    let text = std::fs::read_to_string(dir.join("manifest.txt")).expect("the oracle's manifest.txt");
    text.lines()
        .filter(|l| !l.trim().is_empty())
        .map(|l| {
            let p: Vec<&str> = l.split_whitespace().collect();
            Case {
                file: p[0].to_owned(),
                kind: p[1].to_owned(),
                name: p[2].to_owned(),
                state: state(p[3]),
                size: p[4].parse().expect("size"),
                camera: PreviewCamera { position: [hex(p[5]), hex(p[6]), hex(p[7])], pitch: hex(p[8]), yaw: hex(p[9]), roll: hex(p[10]), fov: hex(p[11]) },
                t: p.get(12).map_or(0.0, |x| hex(x)),
            }
        })
        .collect()
}

fn read_png(path: &Path) -> (u32, u32, Vec<u8>) {
    let decoder = png::Decoder::new(std::io::BufReader::new(std::fs::File::open(path).expect("oracle png")));
    let mut reader = decoder.read_info().expect("png header");
    let mut buf = vec![0; reader.output_buffer_size().expect("png size")];
    let info = reader.next_frame(&mut buf).expect("png frame");
    buf.truncate(info.buffer_size());
    (info.width, info.height, buf)
}

#[test]
fn ap_rnd_42_frames_match_the_c_sharp_renderer() {
    let (Some(root), Some(oracle)) = (std::env::var_os("APEX_TEST_BO3"), std::env::var_os("APEX_RENDER_ORACLE")) else {
        return;
    };
    let oracle = PathBuf::from(oracle);
    let out = oracle.join("rust");
    std::fs::create_dir_all(&out).expect("out dir");
    let cache = tempfile::tempdir().expect("temp cache");
    let policy = match std::env::var("APEX_TOOLSGFX_CACHE") {
        Ok(v) => CachePolicy::from_env_value(Some(&v)),
        Err(_) => CachePolicy::from_env_value(Some("ape-only")),
    };
    let data = Arc::new(
        RenderData::open(Path::new(&root), DataOptions { apex_cache_root: Some(cache.path().to_path_buf()), policy, ..DataOptions::default() })
            .expect("install data"),
    );
    let env = Arc::new(Environment::load(data.clone()).expect("lighting"));
    let mut shooter = Shooter::new(env).expect("device");
    let mut report = Vec::new();
    let mut failures = Vec::new();
    for case in manifest(&oracle) {
        let options = ModelOptions { skip_broken_materials: true, ..ModelOptions::default() };
        let (model, pose): (Arc<PreparedModel>, Option<Box<dyn PreviewPose>>) = match case.kind.as_str() {
            "anim" => {
                let f = data.gdt.find_typed(&case.name, "xanim").expect("xanim").fields;
                let model = Arc::new(prepare_model(&data, &f["previewModel"], &options).expect("model"));
                let clip = load_cached_clip(&data, &case.name).expect("clip").clip;
                let mut p = ClipPose::new(model.clone(), clip);
                p.set_time(case.t);
                (model, Some(Box::new(p)))
            }
            "model" => (Arc::new(prepare_model(&data, &case.name, &options).expect("model")), None),
            "material" => {
                let options = ModelOptions { decal_underlay: true, ..options };
                (Arc::new(prepare_meshes(&data, &case.name, vec![preview_sphere(&case.name)], None, &options).expect("material")), None)
            }
            other => panic!("unknown case kind {other}"),
        };
        shooter.renderer.light = ap_render::environment::Light::Preset(case.state);
        shooter.renderer.pose = pose;
        let img = shooter.shoot(Some(model), case.camera, case.size).expect("frame");
        img.save_png(&out.join(&case.file)).expect("save");
        let (w, h, expected) = read_png(&oracle.join(&case.file));
        assert_eq!((w, h), (img.width, img.height), "{}", case.file);
        let mut max = 0u8;
        let mut sum = 0u64;
        let mut over = 0usize;
        let mut diff = vec![0u8; expected.len()];
        for (i, (a, b)) in img.rgba.iter().zip(&expected).enumerate() {
            let d = a.abs_diff(*b);
            if i % 4 == 3 {
                diff[i] = 255;
                continue;
            }
            max = max.max(d);
            sum += u64::from(d);
            if d > 2 {
                over += 1;
            }
            diff[i] = d.saturating_mul(8);
        }
        viewport::Image { width: w, height: h, rgba: diff }.save_png(&out.join(format!("diff-{}", case.file))).expect("save diff");
        let mean = sum as f64 / (u64::from(w) * u64::from(h) * 3) as f64;
        let line = format!("{:<60} max {max:>3}  mean {mean:.4}  channels > 2: {over}", case.file);
        eprintln!("{line}");
        report.push(line);
        if max > MAX_ERROR || mean > MEAN_ERROR {
            failures.push(case.file.clone());
        }
    }
    std::fs::write(out.join("report.txt"), report.join("\n")).expect("report");
    assert!(failures.is_empty(), "frames differ from the C# renderer: {failures:?}");
}

