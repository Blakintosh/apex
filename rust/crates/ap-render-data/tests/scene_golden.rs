//! The scene data against the C# 0.4.4 code, float for float: the animation, rig, mesh packing, sun and LED readers run
//! over the synthetic fixtures in `tests/fixtures/scene` and are compared to the golden `oracle-scene` printed from the
//! C# code over the same files (see `oracle-scene/Program.cs` to regenerate both).

#![allow(clippy::expect_used, clippy::unwrap_used, clippy::panic, reason = "a test fails by panicking")]

mod scene_support;

use std::sync::Arc;

use ap_render_data::animation::{
    AnimBlendClip, AnimClip, AnimClock, AnimRig, AnimRigMember, AnimSkeleton, WorldSpaceClip, WorldSpaceRoot, XAnimClip, XAnimType,
    frame_pair,
};
use ap_render_data::assets::gdt::parse_gdt;
use ap_render_data::assets::math::{Mat4, Quat, Vec3};
use ap_render_data::assets::{BoneBuffer, GpuMesh, XAnimData, XMeshBaseMat, XMeshBone, XMeshData};
use ap_render_data::lighting::{LedFile, SunParameters};
use scene_support::*;

const TIMES: [f32; 9] = [0.0, 0.1, 0.25, 0.5, 0.77, 0.999, 1.0, 1.5, -0.05];

fn mesh() -> XMeshData {
    XMeshData::parse(&fixture("rig.xmesh"), "rig").expect("rig parses")
}

fn walk() -> Arc<XAnimData> {
    Arc::new(XAnimData::parse(&fixture("walk.xanim"), "walk").expect("walk parses"))
}

fn ads() -> Arc<XAnimData> {
    Arc::new(XAnimData::parse(&fixture("ads.xanim"), "ads").expect("ads parses"))
}

fn skeleton() -> Arc<AnimSkeleton> {
    Arc::new(AnimSkeleton::from_xmesh(&mesh()).expect("a skeleton"))
}

fn dump_m4(m: &Mat4) -> String {
    m.m.iter().flatten().map(|f| hex(*f)).collect::<Vec<_>>().join(" ")
}

fn parse_floats(s: &str) -> Vec<f32> {
    s.split_whitespace().map(parse_hex).collect()
}

#[test]
fn ap_prev_numerics_quaternion_and_vector_ops_match_dotnet() {
    let (mut want, mut got) = (Vec::new(), Vec::new());
    for line in golden_lines("quat") {
        let q = parse_floats(&line["quat ".len()..line.find(" |").unwrap()]);
        let q = Quat::new(q[0], q[1], q[2], q[3]);
        let vs = line.split("| v=").nth(1).unwrap();
        let vv = parse_floats(&vs[..vs.find(" xf=").unwrap()]);
        let v = Vec3::new(vv[0], vv[1], vv[2]);
        let u = q.normalize();
        got.push(format!(
            "quat {} | lensq={} norm={} conj={} | v={} xf={} len={} cross={}",
            hexq(q),
            hex(q.length_squared()),
            hexq(u),
            hexq(q.conjugate()),
            hex3(v),
            hex3(v.transform(u)),
            hex(v.length()),
            hex3(v.cross(Vec3::new(u.x, u.y, u.z)))
        ));
        want.push(line);
    }
    // Everything but Transform is bit for bit; Transform differs in the last bits (.NET 10 fuses its multiply-adds).
    assert_lines_close("quat", &want, &got, 2e-5);
    let exact = |l: &String| l.split(" xf=").next().unwrap().to_string() + l.split(" len=").nth(1).unwrap();
    assert_eq!(want.iter().map(exact).collect::<Vec<_>>(), got.iter().map(exact).collect::<Vec<_>>());
}

#[test]
fn ap_prev_numerics_matrix_from_quat_invert_and_multiply_match_dotnet() {
    let (mut want, mut got) = (Vec::new(), Vec::new());
    for line in golden_lines("mat") {
        let parts: Vec<&str> = line.split(" | ").collect();
        let q = parse_floats(&parts[0]["mat ".len()..]);
        let t = parse_floats(parts[1]);
        let u = Quat::new(q[0], q[1], q[2], q[3]).normalize();
        let m = Mat4::from_quat(u).with_translation(Vec3::new(t[0], t[1], t[2]));
        let inv = m.invert().expect("invertible");
        let prod = m.mul(&inv);
        got.push(format!("mat {} | {} | m={} | inv={} | prod={}", hexq(Quat::new(q[0], q[1], q[2], q[3])), hex3(Vec3::new(t[0], t[1], t[2])), dump_m4(&m), dump_m4(&inv), dump_m4(&prod)));
        want.push(line);
    }
    // CreateFromQuaternion is bit for bit; the inverse and the product differ in the last bits (.NET 10 fuses them).
    assert_lines_close("mat", &want, &got, 5e-5);
    let from_quat = |l: &String| l.split(" | ").take(3).collect::<Vec<_>>().join(" | ");
    assert_eq!(want.iter().map(from_quat).collect::<Vec<_>>(), got.iter().map(from_quat).collect::<Vec<_>>());
}

#[test]
fn ap_data_64_xmesh_and_ap_data_72_xanim_parse_like_csharp() {
    let m = mesh();
    let line = format!(
        "xmesh bones={} surfaces={} verts={} tris={} local={} base={} bounds={} u120={} u124={}",
        m.bones.len(),
        m.surfaces.len(),
        m.total_vertices(),
        m.total_triangles(),
        m.local_bones.len(),
        m.base_mats.len(),
        m.bone_bounds.len(),
        hex(m.unknown120),
        m.unknown124
    );
    assert_eq!(golden_lines("xmesh"), vec![line]);
    let w = walk();
    let notes = fmt_list(w.notetracks.iter().map(|n| format!("{}:{}", n.frame, n.name)), ",");
    let line = format!(
        "xanim walk fps={} frames={} samples={} bones={} notes={notes}",
        hex(w.framerate),
        w.frame_count,
        w.sample_count(),
        w.bones.len()
    );
    assert_eq!(golden_lines("xanim"), vec![line]);
    let sk = skeleton();
    assert_eq!(golden_lines("skeleton"), vec![format!("skeleton bones={} roots={} anim={}", sk.bone_count(), sk.root_count(), if sk.is_animatable() { "True" } else { "False" })]);
}

#[test]
fn ap_data_68_gpu_mesh_packs_vertices_and_indices_like_csharp() {
    let gpu = GpuMesh::from_xmesh(&mesh()).expect("packs");
    let mut got = Vec::new();
    for s in &gpu.surfaces {
        got.push(format!(
            "gpu {} tris={} rigid={} bmin={} bmax={} indices={}",
            s.material,
            s.triangle_count,
            s.rigid_bone,
            hex3(s.bounds_min),
            hex3(s.bounds_max),
            fmt_list(s.indices.iter(), ",")
        ));
        for v in &s.vertices {
            got.push(format!(
                "  vtx {} {:08x} {} {} {:08x} {:08x} {} {} {} {} {:08x}",
                hex3(v.position),
                v.color,
                hex(v.tex_coord.x),
                hex(v.tex_coord.y),
                v.normal,
                v.tangent,
                v.bone_index[0],
                v.bone_index[1],
                v.bone_index[2],
                v.bone_index[3],
                v.bone_weights
            ));
        }
        got.push(format!("  bytes {}", s.vertex_bytes().iter().map(|b| format!("{b:02x}")).collect::<String>()));
    }
    got.push(format!("gpu bounds {} {}", hex3(gpu.bounds_min), hex3(gpu.bounds_max)));
    for b in &gpu.bind_pose {
        got.push(format!("bindpose {}", dump_m4(b)));
    }
    let want: Vec<String> =
        golden().into_iter().filter(|l| l.starts_with("gpu ") || l.starts_with("  vtx ") || l.starts_with("  bytes ") || l.starts_with("bindpose ")).collect();
    assert_lines("gpu mesh", &want, &got);
}

#[test]
fn ap_data_68_snorm_and_weight_packing_match_csharp() {
    use ap_render_data::assets::gpu_mesh::{pack_weights, snorm8};
    let got: Vec<String> = golden_lines("snorm")
        .iter()
        .map(|l| {
            let x = parse_hex(l.split(' ').nth(1).unwrap());
            format!("snorm {} {}", hex(x), snorm8(x))
        })
        .collect();
    assert_lines("snorm", &golden_lines("snorm"), &got);
    let got: Vec<String> = golden_lines("weights")
        .iter()
        .map(|l| {
            let f: Vec<f32> = l.split(' ').skip(1).take(4).map(parse_hex).collect();
            format!("weights {} {} {} {} {:08x}", hex(f[0]), hex(f[1]), hex(f[2]), hex(f[3]), pack_weights(f[0], f[1], f[2], f[3]))
        })
        .collect();
    assert_lines("weights", &golden_lines("weights"), &got);
}

#[test]
fn ap_data_69_skinning_matrices_pack_like_csharp() {
    let gpu = GpuMesh::from_xmesh(&mesh()).expect("packs");
    let poses: Vec<Mat4> = gpu
        .bind_pose
        .iter()
        .enumerate()
        .map(|(i, m)| {
            let mut t = Mat4::IDENTITY;
            t.m[3] = [i as f32, 1.0, 2.0, 1.0];
            m.mul(&t)
        })
        .collect();
    let skin = BoneBuffer::skinning_matrices(&gpu.bind_pose, &poses);
    let packed = BoneBuffer::pack(&skin).expect("fits");
    let line = format!("skinpack {}", fmt_list(packed[..5 * 16].iter().map(|f| hex(*f)), " "));
    assert_lines_close("skinpack", &golden_lines("skinpack"), &[line], 1e-4);
}

fn xclip(data: &Arc<XAnimData>, t: XAnimType) -> XAnimClip {
    XAnimClip::new(Arc::clone(data), t)
}

fn arc(c: XAnimClip) -> Arc<dyn AnimClip> {
    Arc::new(c)
}

fn lines_for(prefixes: &[&str]) -> Vec<String> {
    golden().into_iter().filter(|l| prefixes.iter().any(|p| l.starts_with(&format!("{p} ")))).collect()
}

fn pose_golden(label: &str) -> Vec<String> {
    golden().into_iter().filter(|l| {
        ["bind", "pose", "bounds"].iter().any(|p| l.starts_with(&format!("{p} {label} ")))
    }).collect()
}

#[test]
fn ap_prev_anim_xanim_clip_evaluates_like_csharp() {
    let (w, a, sk) = (walk(), ads(), skeleton());
    assert_lines("walk.delta", &pose_golden("walk.delta"), &pose_lines("walk.delta", arc(xclip(&w, XAnimType::Delta)), &sk, &TIMES));
    let nobind = xclip(&w, XAnimType::Relative).with_add_bind_translation(false);
    assert_lines("walk.relative.nobind", &pose_golden("walk.relative.nobind"), &pose_lines("walk.relative.nobind", arc(nobind), &sk, &TIMES));
    let noroot = xclip(&w, XAnimType::Delta3d);
    noroot.set_apply_root_motion(false);
    assert_lines("walk.delta3d.noroot", &pose_golden("walk.delta3d.noroot"), &pose_lines("walk.delta3d.noroot", arc(noroot), &sk, &[0.0, 0.4, 1.0]));
    assert_lines("ads.mpfullbody", &pose_golden("ads.mpfullbody"), &pose_lines("ads.mpfullbody", arc(xclip(&a, XAnimType::MpFullbody)), &sk, &[0.0, 0.5, 1.0]));
}

#[test]
fn ap_prev_anim_unmatched_skeleton_follows_the_bind_pose_like_csharp() {
    let other = Arc::new(simple_skeleton(
        &["tag_origin", "k_a", "k_b"],
        &[("k_a", -1, Vec3::new(1.0, 2.0, 3.0)), ("k_b", 0, Vec3::new(0.0, 3.0, 0.0))],
        &[Vec3::ZERO, Vec3::new(1.0, 2.0, 3.0), Vec3::new(1.0, 5.0, 3.0)],
    ));
    let got = pose_lines("walk.unmatched", arc(xclip(&walk(), XAnimType::Delta)), &other, &[0.5]);
    assert_lines("walk.unmatched", &pose_golden("walk.unmatched"), &got);
}

#[test]
fn ap_prev_anim_blend_clip_matches_csharp_at_every_weight() {
    let (w, a, sk) = (walk(), ads(), skeleton());
    for (name, to_time) in [("a", 1.0f32), ("b", 0.5)] {
        let blend = Arc::new(AnimBlendClip::new(arc(xclip(&w, XAnimType::Delta)), arc(xclip(&a, XAnimType::Delta)), to_time));
        for wgt in [0.0f32, 0.3, 1.0, 2.0, -1.0] {
            blend.set_weight(wgt);
            let label = format!("blend.{name}.w{wgt}");
            let got = pose_lines(&label, Arc::clone(&blend) as Arc<dyn AnimClip>, &sk, &[0.4, 0.0]);
            assert_lines(&label, &pose_golden(&label), &got);
        }
    }
}

#[test]
fn ap_prev_anim_world_space_clip_matches_csharp_in_every_root_mode() {
    let (parts, fps, frames) = read_world_clip();
    let sk = skeleton();
    for (mode, name) in [(WorldSpaceRoot::Absolute, "Absolute"), (WorldSpaceRoot::Relative, "Relative"), (WorldSpaceRoot::Delta, "Delta")] {
        let clip = Arc::new(WorldSpaceClip::new(parts.clone(), fps, frames.clone(), no_notes()).with_root(mode));
        let label = format!("world.{name}");
        let got = pose_lines(&label, clip, &sk, &[0.0, 0.3, 0.8, 1.0]);
        if mode == WorldSpaceRoot::Absolute {
            assert_lines(&label, &pose_golden(&label), &got);
        } else {
            // The rebase inverts the root with Vector3.Transform, whose last bits .NET 10 leaves to the CPU.
            assert_lines_close(&label, &pose_golden(&label), &got, 1e-4);
        }
    }
}

fn gun() -> Arc<AnimSkeleton> {
    Arc::new(simple_skeleton(
        &["tag_weapon", "j_slide", "j_mag", "j_a"],
        &[("j_slide", -1, Vec3::new(0.0, 2.0, 0.0)), ("j_mag", -1, Vec3::new(1.0, 0.0, -3.0)), ("j_a", 0, Vec3::new(5.0, 5.0, 5.0))],
        &[Vec3::ZERO, Vec3::new(0.0, 2.0, 0.0), Vec3::new(1.0, 0.0, -3.0), Vec3::new(5.0, 5.0, 5.0)],
    ))
}

#[test]
fn ap_prev_anim_rig_merges_skeletons_and_skins_members_like_csharp() {
    let (sk, gun, w) = (skeleton(), gun(), walk());
    let rig = AnimRig::build(&sk, &[AnimRigMember { skeleton: Arc::clone(&gun), parent_tag: Some("j_c".into()) }]);
    let rs = rig.skeleton();
    let mut got = vec![format!(
        "rig bones={} added={} roots={} idx={},{},{}",
        rs.bone_names.join(","),
        rig.added_bones(),
        rs.root_count(),
        rig.index_of("J_SLIDE").map_or(-1, |i| i as i32),
        rig.index_of("nope").map_or(-1, |i| i as i32),
        rig.index_of("TAG_WEAPON").map_or(-1, |i| i as i32)
    )];
    for (i, b) in rs.base_mats.iter().enumerate() {
        let child = if i >= rs.root_count() { rs.child_bones[i - rs.root_count()].parent.to_string() } else { "-".to_string() };
        got.push(format!("rig base {i} {} | {} | {} child={child}", hexq(b.rotation), hex3(b.translation), hex(b.trans_weight)));
    }
    assert_lines("rig", &lines_for(&["rig"]).into_iter().filter(|l| !l.starts_with("rig map")).collect::<Vec<_>>(), &got);

    assert_lines("rig.walk", &pose_golden("rig.walk"), &pose_lines("rig.walk", arc(xclip(&w, XAnimType::Delta)), rs, &[0.0, 0.5]));

    let mut pose = arc(xclip(&w, XAnimType::Delta)).bind(Arc::clone(rs));
    pose.evaluate_world(0.5);
    let map = rig.map(&gun);
    let mut bones = vec![0.0f32; 1024 * 16];
    rig.write_skin(pose.as_ref(), &gun, &map, &mut bones);
    let line = format!(
        "rig map={} gunskin={}",
        fmt_list(map.iter().map(|m| m.map_or(-1, |i| i as i32)), ","),
        fmt_list(bones[..gun.bone_count() * 16].iter().map(|f| hex(*f)), " ")
    );
    assert_eq!(golden_lines("rig").into_iter().find(|l| l.starts_with("rig map")), Some(line));
}

#[test]
fn ap_prev_anim_bind_mismatch_matches_csharp() {
    let (sk, gun) = (skeleton(), gun());
    let other = simple_skeleton(
        &["tag_origin", "k_a", "k_b"],
        &[("k_a", -1, Vec3::new(1.0, 2.0, 3.0)), ("k_b", 0, Vec3::new(0.0, 3.0, 0.0))],
        &[Vec3::ZERO, Vec3::new(1.0, 2.0, 3.0), Vec3::new(1.0, 5.0, 3.0)],
    );
    let shifted = AnimSkeleton::new(
        sk.bone_names.clone(),
        sk.base_mats
            .iter()
            .enumerate()
            .map(|(i, b)| XMeshBaseMat::new(b.rotation, b.translation + Vec3::new(0.5 * i as f32, -0.25 * (i * i) as f32, 1.0), b.trans_weight))
            .collect(),
        sk.child_bones.clone(),
        Vec::new(),
    );
    let show = |label: &str, r: Option<(f32, String)>| match r {
        Some((d, b)) => format!("{label} {} {b}", hex(d)),
        None => format!("{label} none"),
    };
    let got = vec![
        show("mismatch", AnimRig::bind_mismatch(&sk, &gun)),
        show("mismatch2", AnimRig::bind_mismatch(&gun, &sk)),
        show("mismatch4", AnimRig::bind_mismatch(&sk, &shifted)),
        show("mismatch3", AnimRig::bind_mismatch(&sk, &other)),
    ];
    assert_lines("mismatch", &lines_for(&["mismatch", "mismatch2", "mismatch4", "mismatch3"]), &got);
}

#[test]
fn ap_prev_anim_frame_pairs_and_clock_match_csharp() {
    let mut got = Vec::new();
    let mut want = Vec::new();
    for l in golden_lines("framepair") {
        // "framepair n=5 t=3f000000 -> 2 3 3f000000"
        let f: Vec<&str> = l.split(' ').collect();
        let n: i32 = f[1].strip_prefix("n=").unwrap().parse().unwrap();
        let t = parse_hex(f[2].strip_prefix("t=").unwrap());
        let (fr, lt, fc) = frame_pair(n, t);
        // 0.4.4 indexed a frame array out of range for a time far below 0 (a negative lerp-to); fixed, see
        // ap_prev_fix_frame_pair_negative_time.
        let csharp_lt: i32 = f[5].parse().unwrap();
        want.push(format!("framepair {} {} -> {} {} {}", f[1], f[2], f[4], csharp_lt.max(0), f[6]));
        got.push(format!("framepair n={n} t={} -> {fr} {lt} {}", hex(t), hex(fc)));
    }
    assert_lines("frame pairs", &want, &got);
    let clock = format!(
        "clock {} {} {} {} {} {} {}",
        hex(AnimClock::normalized_time(0.7, 2.0)),
        hex(AnimClock::normalized_time(5.0, 2.0)),
        hex(AnimClock::normalized_time(1.0, 0.0)),
        hex(AnimClock::advance(1.9, 0.3, 2.0)),
        hex(AnimClock::advance(1.0, 1.0, 0.0)),
        AnimClock::display_frame(12, 0.5),
        AnimClock::display_frame(30, 0.999)
    );
    assert_eq!(golden_lines("clock"), vec![clock]);
}

fn sun_line(name: &str, sun: &SunParameters, exposures: &str) -> String {
    format!(
        "ssi {name} pitch={} yaw={} srgb={} stops={} spec={} pen={} sky={} sun={} dyn={} evcmp={} ev={},{} bounce={} intensity={} linear={} color={} specscale={} dir={} skyrot={} {} exposure={exposures}",
        hex(sun.pitch),
        hex(sun.yaw),
        hex3(sun.color_srgb),
        hex(sun.stops),
        hex(sun.spec_compensation),
        hex(sun.penumbra_inches),
        sun.skybox_model,
        if sun.enable_sun { "True" } else { "False" },
        if sun.dynamic_shadow { "True" } else { "False" },
        hex(sun.ev_compensation),
        hex(sun.ev_min),
        hex(sun.ev_max),
        sun.bounce_count,
        hex(sun.intensity()),
        hex3(sun.linear_color()),
        hex3(sun.color()),
        hex(sun.spec_scale()),
        hex3(sun.world_direction()),
        hex(sun.sky_rotation().x),
        hex(sun.sky_rotation().y)
    )
}

#[test]
fn ap_prev_lighting_sun_parameters_match_csharp() {
    let text = String::from_utf8(fixture("ssi.gdt")).unwrap();
    let want = golden_lines("ssi");
    let entries = parse_gdt(&text, "ssi.gdt");
    assert_eq!(entries.len(), want.len());
    for (e, want) in entries.iter().zip(&want) {
        let sun = SunParameters::from_gdt(&e.name, &e.fields);
        let exposures: String = [0.5f32, 1.0, 3.7, 1e-3].iter().map(|p| format!("{},", hex(sun.exposure_for(*p)))).collect();
        let got = sun_line(&e.name, &sun, &exposures);
        // 0.4.4 threw (`Math.Clamp`) on an SSI whose evmin is above its evmax; see ap_prev_fix_exposure_with_inverted_ev_range.
        let (want_head, want_exposure) = want.split_once(" exposure=").unwrap();
        let (got_head, _) = got.split_once(" exposure=").unwrap();
        assert_eq!(want_head, got_head);
        if !want_exposure.contains("throws") {
            assert_eq!(format!("exposure={want_exposure}"), format!("exposure={}", got.split_once(" exposure=").unwrap().1));
        }
    }
    let got: Vec<String> = golden_lines("sundir")
        .iter()
        .map(|l| {
            let f: Vec<f32> = l.split(' ').skip(1).take(2).map(parse_hex).collect();
            format!("sundir {} {} {}", hex(f[0]), hex(f[1]), hex3(SunParameters::world_direction_for(f[0], f[1])))
        })
        .collect();
    assert_lines("sundir", &golden_lines("sundir"), &got);
}

#[test]
fn ap_data_led_reader_matches_csharp_on_a_synthetic_led() {
    let led = LedFile::parse(&fixture("scene.led"), "scene.led").expect("parses");
    let want: Vec<String> = golden()
        .into_iter()
        .filter(|l| l.starts_with("led ") || l.starts_with("vol ") || l.starts_with("  state ") || l.starts_with("  probe ") || l.starts_with("    pstate "))
        .collect();
    assert_lines("led", &want, &led_summary(&led));
}

#[allow(dead_code)]
fn unused(_: XMeshBone) {}
