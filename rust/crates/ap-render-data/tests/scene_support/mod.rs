//! Shared by the scene tests: the fixtures (synthetic, made by `oracle-scene`), the text forms the C# oracle prints so a
//! Rust value compares to its golden line by line, and the cache files the tests write and read.

#![allow(dead_code)]
#![allow(clippy::expect_used, clippy::unwrap_used, clippy::panic, reason = "a test fails by panicking")]

use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use ap_render_data::animation::{AnimClip, AnimMat, AnimSkeleton, WorldSpaceFrame};
use ap_render_data::assets::math::{Quat, Vec3, Vec4};
use ap_render_data::assets::{XAnimNote, XMeshBaseMat, XMeshBone};
use ap_render_data::lighting::{LedFile, LedProbeState};

pub fn fixtures() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests").join("fixtures").join("scene")
}

pub fn fixture(name: &str) -> Vec<u8> {
    std::fs::read(fixtures().join(name)).expect("the fixture reads")
}

pub fn golden() -> Vec<String> {
    String::from_utf8(fixture("golden.txt")).expect("utf-8").lines().map(str::to_string).collect()
}

/// The golden lines that start with `prefix` followed by a space.
pub fn golden_lines(prefix: &str) -> Vec<String> {
    let p = format!("{prefix} ");
    golden().into_iter().filter(|l| l.starts_with(&p)).collect()
}

pub fn hex(f: f32) -> String {
    format!("{:08x}", f.to_bits())
}

pub fn hex3(v: Vec3) -> String {
    format!("{} {} {}", hex(v.x), hex(v.y), hex(v.z))
}

pub fn hex4(v: Vec4) -> String {
    format!("{} {} {} {}", hex(v.x), hex(v.y), hex(v.z), hex(v.w))
}

pub fn hexq(q: Quat) -> String {
    format!("{} {} {} {}", hex(q.x), hex(q.y), hex(q.z), hex(q.w))
}

pub fn hexm(m: &AnimMat) -> String {
    format!("{} | {} | {}", hexq(m.quat), hex3(m.trans), hex(m.trans_weight))
}

pub fn parse_hex(s: &str) -> f32 {
    f32::from_bits(u32::from_str_radix(s, 16).expect("hex float"))
}

/// Compares two line lists and fails with the first differences.
pub fn assert_lines(what: &str, expected: &[String], actual: &[String]) {
    let mut bad = Vec::new();
    for (i, (e, a)) in expected.iter().zip(actual).enumerate() {
        if e != a {
            bad.push(format!("line {i}:\n  C#:   {}\n  Rust: {}", clip(e), clip(a)));
        }
    }
    assert!(
        expected.len() == actual.len() && bad.is_empty(),
        "{what}: {} C# lines, {} Rust lines, {} differ\n{}",
        expected.len(),
        actual.len(),
        bad.len(),
        bad.iter().take(4).cloned().collect::<Vec<_>>().join("\n")
    );
}

/// As `assert_lines`, but a hex float may differ from the C# one by rounding: .NET 10 fuses multiply-adds in its own
/// `Vector3.Transform`, `Matrix4x4` product and inverse, so the last bits there depend on the CPU. Everything else on the
/// line must be identical.
pub fn assert_lines_close(what: &str, expected: &[String], actual: &[String], tolerance: f32) {
    let mut bad = Vec::new();
    let mut worst = 0.0f32;
    for (i, (e, a)) in expected.iter().zip(actual).enumerate() {
        let (te, ta) = (tokens(e), tokens(a));
        let mut same = te.len() == ta.len();
        if same {
            for (x, y) in te.iter().zip(&ta) {
                if x == y {
                    continue;
                }
                match (as_float(x), as_float(y)) {
                    (Some(fx), Some(fy)) => {
                        let err = (fx - fy).abs() / fx.abs().max(fy.abs()).max(1.0);
                        worst = worst.max(err);
                        if err.is_nan() || err > tolerance {
                            same = false;
                        }
                    }
                    _ => same = false,
                }
            }
        }
        if !same {
            bad.push(format!("line {i}:
  C#:   {}
  Rust: {}", clip(e), clip(a)));
        }
    }
    assert!(
        expected.len() == actual.len() && bad.is_empty(),
        "{what}: {} C# lines, {} Rust lines, {} differ beyond {tolerance} (worst seen {worst})
{}",
        expected.len(),
        actual.len(),
        bad.len(),
        bad.iter().take(3).cloned().collect::<Vec<_>>().join("
")
    );
}

fn tokens(s: &str) -> Vec<String> {
    s.split(|c: char| c.is_whitespace() || matches!(c, '|' | ';' | '[' | ']' | '=' | ',' | '(' | ')' | ':')).filter(|t| !t.is_empty()).map(str::to_string).collect()
}

/// A token that is exactly 8 hex digits, read as a float's bits.
fn as_float(t: &str) -> Option<f32> {
    (t.len() == 8 && t.bytes().all(|b| b.is_ascii_hexdigit())).then(|| f32::from_bits(u32::from_str_radix(t, 16).unwrap_or(0)))
}

fn clip(s: &str) -> String {
    if s.len() > 600 { format!("{}...", &s[..600]) } else { s.to_string() }
}

/// The oracle's text for a bound clip at several times (`Pose` in the oracle).
pub fn pose_lines(label: &str, clip: Arc<dyn AnimClip>, skeleton: &Arc<AnimSkeleton>, times: &[f32]) -> Vec<String> {
    let dur = clip.duration();
    let mut pose = clip.bind(Arc::clone(skeleton));
    let mut out = Vec::new();
    let drives: String = (0..skeleton.bone_count()).map(|b| if pose.drives(b) { '1' } else { '0' }).collect();
    out.push(format!("bind {label} matched={} drives={drives} dur={}", pose.matched_bones(), hex(dur)));
    let mut buf = vec![0.0f32; 1024 * 16];
    for &t in times {
        pose.evaluate(t, &mut buf);
        let world: Vec<String> = pose.world().iter().map(hexm).collect();
        let extra: Vec<String> = pose.extra().iter().map(|v| hex4(*v)).collect();
        let bones: Vec<String> = buf[..skeleton.bone_count() * 16].iter().map(|f| hex(*f)).collect();
        out.push(format!(
            "pose {label} t={} root={} world=[{}] extra=[{}] bones={}",
            hex(t),
            hexm(&pose.root()),
            world.join(" ; "),
            extra.join(" ; "),
            bones.join(" ")
        ));
    }
    let b = pose.posed_bone_bounds(0.0);
    out.push(match b {
        Some((min, max)) => format!("bounds {label} {} | {}", hex3(min), hex3(max)),
        None => format!("bounds {label} none"),
    });
    out
}

/// A skeleton of identity base mats and the given local bones (names, parent, bind translation).
pub fn simple_skeleton(names: &[&str], children: &[(&str, i32, Vec3)], base_translations: &[Vec3]) -> AnimSkeleton {
    AnimSkeleton::new(
        names.iter().map(|n| n.to_string()).collect(),
        base_translations.iter().map(|t| XMeshBaseMat::new(Quat::IDENTITY, *t, 2.0)).collect(),
        children.iter().map(|(n, p, t)| XMeshBone::new(n, *p, Quat::IDENTITY, *t)).collect(),
        Vec::new(),
    )
}

/// `worldclip.txt`: the framerate, then per frame a line per part (`name qx qy qz qw px py pz`, floats as hex bits).
pub fn read_world_clip() -> (Vec<String>, f32, Vec<WorldSpaceFrame>) {
    let text = String::from_utf8(fixture("worldclip.txt")).expect("utf-8");
    let mut lines = text.lines();
    let fps: f32 = lines.next().expect("fps").parse().expect("fps parses");
    let mut parts: Vec<String> = Vec::new();
    let mut frames = Vec::new();
    let (mut rs, mut ps) = (Vec::new(), Vec::new());
    for line in lines {
        if line == "frame" {
            if !rs.is_empty() {
                frames.push(WorldSpaceFrame { rotations: std::mem::take(&mut rs), positions: std::mem::take(&mut ps) });
            }
            continue;
        }
        let f: Vec<&str> = line.split(' ').collect();
        if frames.is_empty() && rs.len() == parts.len() {
            parts.push(f[0].to_string());
        }
        rs.push(Quat::new(parse_hex(f[1]), parse_hex(f[2]), parse_hex(f[3]), parse_hex(f[4])));
        ps.push(Vec3::new(parse_hex(f[5]), parse_hex(f[6]), parse_hex(f[7])));
    }
    frames.push(WorldSpaceFrame { rotations: rs, positions: ps });
    (parts, fps, frames)
}

pub fn no_notes() -> Vec<XAnimNote> {
    Vec::new()
}

// ── the LED summary ───────────────────────────────────────────────────────────────────────────────────────────────

fn sum_bytes(b: &[u8]) -> i64 {
    b.iter().fold(0i64, |s, &x| (s.wrapping_mul(31).wrapping_add(i64::from(x))) & 0xFFFF_FFFF_FFFF)
}

fn sum_u32(b: &[u32]) -> i64 {
    b.iter().fold(0i64, |s, &x| (s.wrapping_mul(31).wrapping_add(i64::from(x))) & 0xFFFF_FFFF_FFFF)
}

fn mip_sum(m: &[Vec<u32>]) -> String {
    m.iter().map(|m| format!("{}:{}", m.len(), sum_u32(m))).collect::<Vec<_>>().join(",")
}

/// The oracle's `LedSummary.Summarize`.
pub fn led_summary(led: &LedFile) -> Vec<String> {
    let mut out = Vec::new();
    let mut lumps: Vec<_> = led.lumps.iter().collect();
    lumps.sort_by(|a, b| a.0.cmp(b.0));
    let lump_text: Vec<String> = lumps.iter().map(|(k, v)| format!("{k}:{}:{}", v.version, v.data.len())).collect();
    out.push(format!(
        "led version={} sub={} info={} lumps={} volumes={}",
        led.version,
        led.sub_version,
        led.export_info,
        lump_text.join(","),
        led.volumes.len()
    ));
    for (v, vol) in led.volumes.iter().enumerate() {
        let infos: Vec<String> = vol.light_state_info.iter().map(|(s, b)| format!("{s}:{b}")).collect();
        out.push(format!(
            "vol {v} flags={} mask={} split={} bias={} trans={} stream={} clip={} vista={} blend={} infos={}",
            vol.light_export_flags,
            vol.light_state_mask,
            hex(vol.shadow_split_distance),
            hex(vol.shadow_bias_scale),
            hex(vol.transition_time),
            if vol.stream_lighting { "True" } else { "False" },
            vol.world_clip_planes.len(),
            vol.world_vista_clip_planes.len(),
            vol.probe_blend_count,
            infos.join(",")
        ));
        for (s, ls) in vol.light_states.iter().enumerate() {
            let Some(ls) = ls else {
                out.push(format!("  state {s} none"));
                continue;
            };
            let t = &ls.sun_shadow_tree;
            let xf: Vec<u32> = t.world_to_sst_transform.iter().map(|f| f.to_bits()).collect();
            out.push(format!(
                "  state {s} ssi={} xf={} dim={},{} ipt={} span={} yaw={} pitch={} mips={} tile={}:{} mm={}x{} mins={}:{} maxs={}:{}",
                ls.ssi,
                sum_u32(&xf),
                hex(t.dimension_in_tiles.x),
                hex(t.dimension_in_tiles.y),
                hex(t.inches_per_texel),
                hex(t.span_inches),
                hex(t.yaw),
                hex(t.pitch),
                mip_sum(&t.mips),
                t.tile_info.len(),
                sum_bytes(&t.tile_info),
                t.min_max_width,
                t.min_max_height,
                t.min_max_mins.len(),
                sum_u32(&t.min_max_mins),
                t.min_max_maxs.len(),
                sum_u32(&t.min_max_maxs)
            ));
        }
        for (p, pr) in vol.probes.iter().enumerate() {
            let c = &pr.config;
            let axes: Vec<String> = c.axes.iter().map(|a| hex3(*a)).collect();
            out.push(format!(
                "  probe {p} origin={} axes={} ext={} centre={} radius={} face={} blend={} vox=({}, {}, {}) raw={}",
                hex3(c.origin),
                axes.join(";"),
                hex3(c.extents),
                hex3(c.center),
                hex(c.radius),
                c.reflection_face_size,
                c.probe_blend_count,
                c.voxel_dimensions.0,
                c.voxel_dimensions.1,
                c.voxel_dimensions.2,
                sum_bytes(&c.raw)
            ));
            for (s, ps) in pr.states.iter().enumerate() {
                match ps {
                    None => out.push(format!("    pstate {s} none")),
                    Some(ps) => out.push(probe_state_line(s, ps)),
                }
            }
        }
    }
    out
}

fn probe_state_line(s: usize, ps: &LedProbeState) -> String {
    let arr = |a: &[Vec<u8>; 3]| a.iter().map(|x| format!("{}:{}", x.len(), sum_bytes(x))).collect::<Vec<_>>().join(",");
    let refl: Vec<String> = ps
        .reflection_mips
        .iter()
        .map(|m| m.iter().map(|f| format!("{}:{}", f.len(), sum_bytes(f))).collect::<Vec<_>>().join("/"))
        .collect();
    let dims: Vec<String> = ps.exposure_dimensions.iter().map(u32::to_string).collect();
    format!(
        "    pstate {s} irrA={} irrT={} exp={} dims={} refl={} e={} avg={}",
        arr(&ps.irradiance_arrays),
        arr(&ps.irradiance_textures),
        arr(&ps.exposure_arrays),
        dims.join(","),
        refl.join(","),
        hex(ps.exposure),
        hex3(ps.average_cube_color)
    )
}

// ── cache files ──────────────────────────────

#[allow(unused_imports)]
pub use ap_render_data::assets::Lz4Files;

/// Writes `payload` as a ToolsGfx cache file (`u32 size` + an LZ4 block), making the folder.
pub fn write_lz4_literal(path: &Path, payload: &[u8]) {
    std::fs::create_dir_all(path.parent().expect("parent")).expect("mkdir");
    ap_render_data::io::lz4_write_file(path, payload).expect("write");
}

pub fn temp_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("ap-render-data-scene-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("temp dir");
    dir
}

pub fn fmt_list<T: std::fmt::Display>(items: impl IntoIterator<Item = T>, sep: &str) -> String {
    let mut s = String::new();
    for (i, x) in items.into_iter().enumerate() {
        if i > 0 {
            s.push_str(sep);
        }
        let _ = write!(s, "{x}");
    }
    s
}
