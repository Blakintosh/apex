//! Animation by construction: small skeletons and clips whose poses can be worked out by hand (the float-for-float
//! comparison with the C# code over bigger data is `scene_golden.rs`). Parity AP-PREV-22, AP-PREV-29, AP-PREV-38,
//! AP-RND-33.

#![allow(clippy::expect_used, clippy::unwrap_used, clippy::panic, reason = "a test fails by panicking")]

mod scene_support;

use std::sync::Arc;

use ap_render_data::animation::{
    AnimBlendClip, AnimBoneLayout, AnimClip, AnimClock, AnimMat, AnimMath, AnimPose, AnimRig, AnimRigMember, AnimSkeleton, WorldSpaceClip,
    WorldSpaceFrame, WorldSpaceRoot, XAnimClip, XAnimType, write_skin,
};
use ap_render_data::assets::math::{Quat, Vec3, Vec4};
use ap_render_data::assets::{XAnimBone, XAnimData, XMeshBaseMat, XMeshBone, XMeshBoneBounds};
use scene_support::*;

fn near(a: Vec3, b: Vec3) -> bool {
    a.distance(b) < 1e-4
}

/// tag_origin plus j_a (child of the root, bind offset (0,10,0)) and j_b (child of j_a, bind offset (0,0,5)).
fn arm() -> Arc<AnimSkeleton> {
    Arc::new(simple_skeleton(
        &["tag_origin", "j_a", "j_b"],
        &[("j_a", -1, Vec3::new(0.0, 10.0, 0.0)), ("j_b", 0, Vec3::new(0.0, 0.0, 5.0))],
        &[Vec3::ZERO, Vec3::new(0.0, 10.0, 0.0), Vec3::new(0.0, 10.0, 5.0)],
    ))
}

fn anim_bone(name: &str, translations: &[Vec3]) -> XAnimBone {
    XAnimBone {
        name: name.to_string(),
        rotations: vec![Quat::IDENTITY; translations.len()],
        translations: translations.to_vec(),
        extra: vec![0; translations.len() * 16],
    }
}

fn anim(bones: Vec<XAnimBone>, samples: usize, fps: f32, frames: u32) -> Arc<XAnimData> {
    Arc::new(XAnimData {
        framerate: fps,
        frame_count: frames,
        delta_rotations: vec![Quat::IDENTITY; samples],
        delta_translations: (0..samples).map(|i| Vec3::new(i as f32 * 4.0, 0.0, 0.0)).collect(),
        bones,
        notetracks: Vec::new(),
    })
}

fn bound(data: &Arc<XAnimData>, t: XAnimType, sk: &Arc<AnimSkeleton>) -> Box<dyn AnimPose> {
    (Arc::new(XAnimClip::new(Arc::clone(data), t)) as Arc<dyn AnimClip>).bind(Arc::clone(sk))
}

#[test]
fn ap_prev_anim_a_sampled_translation_is_an_offset_on_the_bind_translation() {
    let sk = arm();
    let data = anim(vec![anim_bone("j_a", &[Vec3::new(1.0, 0.0, 0.0), Vec3::new(3.0, 0.0, 0.0)])], 2, 30.0, 2);
    let mut pose = bound(&data, XAnimType::Relative, &sk);
    pose.evaluate_world(0.5);
    // j_a: bind (0,10,0) + lerp((1,0,0), (3,0,0), .5); j_b has no anim data: it follows j_a at its own bind offset.
    assert!(near(pose.world()[0].trans, Vec3::new(2.0, 10.0, 0.0)), "{:?}", pose.world()[0].trans);
    assert!(near(pose.world()[1].trans, Vec3::new(2.0, 10.0, 5.0)), "{:?}", pose.world()[1].trans);
    assert_eq!(pose.matched_bones(), 1);
    assert!(pose.drives(1) && !pose.drives(2) && !pose.drives(0), "root motion is off for a relative anim");

    // Without the bind offset (useBones = 0: the cache holds full local translations) the sample stands alone.
    let clip = Arc::new(XAnimClip::new(Arc::clone(&data), XAnimType::Relative).with_add_bind_translation(false));
    assert!(!clip.add_bind_translation());
    let mut pose = (clip as Arc<dyn AnimClip>).bind(Arc::clone(&sk));
    pose.evaluate_world(0.5);
    assert!(near(pose.world()[0].trans, Vec3::new(2.0, 0.0, 0.0)), "{:?}", pose.world()[0].trans);
    // An unanimated bone still takes its bind offset.
    assert!(near(pose.world()[1].trans, Vec3::new(2.0, 0.0, 5.0)), "{:?}", pose.world()[1].trans);
}

#[test]
fn ap_prev_anim_root_motion_moves_the_root_only_for_delta_types() {
    let sk = arm();
    let data = anim(vec![anim_bone("j_a", &[Vec3::ZERO, Vec3::ZERO, Vec3::ZERO])], 3, 30.0, 3);
    for (t, moves) in [
        (XAnimType::Absolute, false),
        (XAnimType::Relative, false),
        (XAnimType::Delta, true),
        (XAnimType::Delta3d, true),
        (XAnimType::Additive, false),
        (XAnimType::MpTorso, false),
        (XAnimType::MpLegs, false),
        (XAnimType::MpFullbody, true),
    ] {
        assert_eq!(t.has_root_motion(), moves, "{t:?}");
        let mut pose = bound(&data, t, &sk);
        pose.evaluate_world(1.0);
        // Delta translations are 4 per sample: the last sample is (8, 0, 0).
        let expect = if moves { Vec3::new(8.0, 0.0, 0.0) } else { Vec3::ZERO };
        assert!(near(pose.root().trans, expect), "{t:?}: {:?}", pose.root().trans);
        assert!(near(pose.world()[0].trans, expect + Vec3::new(0.0, 10.0, 0.0)), "{t:?} carries onto the children");
        assert_eq!(pose.drives(0), moves, "{t:?}");
    }
    // The preview's root-motion switch turns it off for a delta anim, and back on.
    let clip = Arc::new(XAnimClip::new(Arc::clone(&data), XAnimType::Delta));
    let mut pose = (Arc::clone(&clip) as Arc<dyn AnimClip>).bind(Arc::clone(&sk));
    clip.set_apply_root_motion(false);
    pose.evaluate_world(1.0);
    assert_eq!(pose.root().trans, Vec3::ZERO);
    assert!(!pose.drives(0));
    clip.set_apply_root_motion(true);
    pose.evaluate_world(1.0);
    assert!(near(pose.root().trans, Vec3::new(8.0, 0.0, 0.0)));
}

#[test]
fn ap_prev_anim_xanim_types_round_trip_through_the_gdt_spelling() {
    for (i, name) in ["absolute", "relative", "delta", "delta3d", "additive", "mp_torso", "mp_legs", "mp_fullbody"].iter().enumerate() {
        let t = XAnimType::parse(Some(name)).unwrap();
        assert_eq!((t as usize, t.to_gdt()), (i, *name));
    }
    assert_eq!(XAnimType::parse(Some(" delta ")), Some(XAnimType::Delta), "surrounding white space is trimmed");
    for bad in [None, Some(""), Some("Delta"), Some("deltax")] {
        assert_eq!(XAnimType::parse(bad), None, "{bad:?}");
    }
}

#[test]
fn ap_prev_anim_duration_is_frames_over_rate() {
    let data = anim(vec![], 13, 30.0, 12);
    let clip = XAnimClip::new(Arc::clone(&data), XAnimType::Relative);
    assert_eq!((clip.frame_count(), clip.framerate()), (12, 30.0));
    assert_eq!(clip.duration(), 12.0 / 30.0);
    let still = XAnimClip::new(anim(vec![], 1, 0.0, 1), XAnimType::Relative);
    assert_eq!(still.duration(), 0.0, "a clip with no rate has no duration");
}

#[test]
fn ap_prev_29_the_clock_wraps_over_the_longest_anim_and_samples_by_normalised_time() {
    assert_eq!(AnimClock::normalized_time(0.5, 2.0), 0.25);
    assert_eq!(AnimClock::normalized_time(5.0, 2.0), 1.0, "clamped");
    assert_eq!(AnimClock::normalized_time(-1.0, 2.0), 0.0);
    assert_eq!(AnimClock::normalized_time(1.0, 0.0), 0.0, "no duration, no time");
    assert!((AnimClock::advance(1.9, 0.3, 2.0) - 0.2).abs() < 1e-6, "fmodf(time + elapsed, loop)");
    assert_eq!(AnimClock::advance(1.0, 1.0, 0.0), 0.0);
    // The overlay prints (int)(N * t): the last frame is only shown at t just below 1.
    assert_eq!(AnimClock::display_frame(30, 0.999), 29);
    assert_eq!(AnimClock::display_frame(30, 1.0), 30);
    assert_eq!(AnimClock::display_frame(12, 0.5), 6);
    assert!((AnimClock::STEP_SECONDS - 1.0 / 30.0).abs() < 1e-5);
}

#[test]
fn ap_rnd_33_the_bone_buffer_is_64_bytes_a_bone_and_roots_take_the_root_transform() {
    assert_eq!((AnimBoneLayout::FLOATS_PER_BONE, AnimBoneLayout::MAX_BONES), (16, 1024));
    let sk = arm();
    let data = anim(vec![anim_bone("j_a", &[Vec3::new(1.0, 0.0, 0.0), Vec3::new(1.0, 0.0, 0.0)])], 2, 30.0, 2);
    let mut pose = bound(&data, XAnimType::Delta, &sk);
    let mut buf = vec![-1.0f32; 3 * 16];
    pose.evaluate(0.0, &mut buf);
    // Bone 0 (tag_origin): the root transform as a 3x4 (identity here), extra zeroed.
    assert_eq!(&buf[..16], [1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 0.0]);
    // Bone 1 (j_a) at its bind pose plus the (1,0,0) offset: inverse(base) * world is a pure translation of (1,0,0).
    assert!(buf[16..28].iter().zip([1.0, 0.0, 0.0, 1.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0]).all(|(a, b)| (a - b).abs() < 1e-5), "{:?}", &buf[16..28]);
    // Bone 2 (j_b) follows its parent: the same translation.
    assert!((buf[32 + 3] - 1.0).abs() < 1e-5, "{:?}", &buf[32..44]);
    // A buffer for fewer bones fills what fits and does not run over.
    let mut small = vec![-1.0f32; 16 + 5];
    pose.evaluate(0.0, &mut small);
    assert_eq!(small[0], 1.0);
    assert_eq!(&small[16..], [-1.0; 5], "a partial bone is left alone");
}

#[test]
fn ap_rnd_33_the_extra_channel_follows_the_clip_and_is_zero_for_roots_and_unanimated_bones() {
    let sk = arm();
    let mut bone = anim_bone("j_a", &[Vec3::ZERO, Vec3::ZERO]);
    bone.extra = [0.0f32, 2.0, 4.0, 6.0, 10.0, 12.0, 14.0, 16.0].iter().flat_map(|f| f.to_le_bytes()).chain([0u8; 0]).collect();
    // Two samples of 16 bytes: (0,2,4,6) then (10,12,14,16).
    bone.extra.truncate(32);
    let data = anim(vec![bone], 2, 30.0, 2);
    let mut pose = bound(&data, XAnimType::Relative, &sk);
    let mut buf = vec![0.0f32; 3 * 16];
    pose.evaluate(0.5, &mut buf);
    assert_eq!(&buf[12..16], [0.0; 4], "root");
    assert_eq!(&buf[28..32], [5.0, 7.0, 9.0, 11.0], "halfway between the samples");
    assert_eq!(&buf[44..48], [0.0; 4], "j_b has no anim data");
    assert_eq!(pose.extra()[0], Vec4::new(5.0, 7.0, 9.0, 11.0));
}

#[test]
fn ap_rnd_33_write_skin_takes_extra_only_when_given_and_caps_at_1024_bones() {
    let sk = arm();
    let mut buf = vec![9.0f32; 3 * 16];
    let world = [AnimMat::new(Quat::IDENTITY, Vec3::new(0.0, 10.0, 0.0), 2.0), AnimMat::new(Quat::IDENTITY, Vec3::new(0.0, 10.0, 5.0), 2.0)];
    write_skin(&sk, &AnimMat::IDENTITY, &world, &[], &mut buf);
    assert_eq!(&buf[28..32], [0.0; 4]);
    write_skin(&sk, &AnimMat::IDENTITY, &world, &[Vec4::new(1.0, 2.0, 3.0, 4.0), Vec4::ZERO], &mut buf);
    assert_eq!(&buf[28..32], [1.0, 2.0, 3.0, 4.0]);
    // At bind pose a bone's skin matrix is the identity.
    assert!(buf[16..28].iter().zip([1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0]).all(|(a, b)| (a - b).abs() < 1e-6), "{:?}", &buf[16..28]);

    let many = 1100;
    let names: Vec<String> = (0..many).map(|i| format!("b{i}")).collect();
    let big = AnimSkeleton::new(
        names,
        vec![XMeshBaseMat::new(Quat::IDENTITY, Vec3::ZERO, 2.0); many],
        (1..many).map(|i| XMeshBone::new(&format!("b{i}"), -1, Quat::IDENTITY, Vec3::ZERO)).collect(),
        Vec::new(),
    );
    let mut buf = vec![7.0f32; (many + 4) * 16];
    write_skin(&big, &AnimMat::IDENTITY, &vec![AnimMat::IDENTITY; many - 1], &[], &mut buf);
    assert_eq!(buf[1023 * 16], 1.0);
    assert_eq!(buf[1024 * 16], 7.0, "bone 1024 and above are not written");
}

#[test]
fn ap_prev_anim_skeleton_from_a_mesh_needs_child_bones_and_matching_lists() {
    use ap_render_data::assets::GpuMesh;
    let mesh = ap_render_data::assets::XMeshData::parse(&fixture("rig.xmesh"), "rig").unwrap();
    let sk = AnimSkeleton::from_xmesh(&mesh).unwrap();
    assert_eq!((sk.bone_count(), sk.root_count(), sk.is_animatable()), (5, 1, true));
    assert_eq!(sk.bone_names, ["tag_origin", "j_a", "j_b", "j_c", "j_d"]);
    let gpu = GpuMesh::from_xmesh(&mesh).unwrap();
    assert_eq!(AnimSkeleton::from_gpu_mesh(&gpu).unwrap().bone_names, sk.bone_names);

    let mut none = mesh.clone();
    none.local_bones.clear();
    assert!(AnimSkeleton::from_xmesh(&none).is_none(), "no child bones");
    let mut mismatch = mesh.clone();
    mismatch.base_mats.pop();
    assert!(AnimSkeleton::from_xmesh(&mismatch).is_none(), "base mats and bones disagree");
    let mut flat = mesh.clone();
    flat.bones.truncate(4);
    flat.base_mats.truncate(4);
    assert!(AnimSkeleton::from_xmesh(&flat).is_none(), "not more bones than child bones");
    // The bind pose of child bone i is its parent-relative xmesh transform.
    let b = sk.bind_local(1);
    assert_eq!((b.quat, b.trans, b.trans_weight), (mesh.local_bones[1].rotation, mesh.local_bones[1].translation, 2.0));
}

#[test]
fn ap_prev_38_posed_bone_bounds_are_the_skinned_corners_of_the_bone_boxes() {
    let mut sk = AnimSkeleton::new(
        vec!["tag_origin".into(), "j_a".into()],
        vec![XMeshBaseMat::new(Quat::IDENTITY, Vec3::ZERO, 2.0), XMeshBaseMat::new(Quat::IDENTITY, Vec3::new(0.0, 10.0, 0.0), 2.0)],
        vec![XMeshBone::new("j_a", -1, Quat::IDENTITY, Vec3::new(0.0, 10.0, 0.0))],
        Vec::new(),
    );
    let data = anim(vec![anim_bone("j_a", &[Vec3::new(5.0, 0.0, 0.0), Vec3::new(5.0, 0.0, 0.0)])], 2, 30.0, 2);
    let mut pose = bound(&data, XAnimType::Relative, &Arc::new(AnimSkeleton::new(sk.bone_names.clone(), sk.base_mats.clone(), sk.child_bones.clone(), Vec::new())));
    assert!(pose.posed_bone_bounds(0.0).is_none(), "no boxes, no framing");

    sk.bone_bounds = vec![XMeshBoneBounds { min: Vec3::new(-1.0, -2.0, -3.0), max: Vec3::new(1.0, 2.0, 3.0), bone_index: 1 }];
    let sk = Arc::new(sk);
    let mut pose2 = bound(&data, XAnimType::Relative, &sk);
    let (min, max) = pose2.posed_bone_bounds(0.0).unwrap();
    // The box is in bind space and the bone moved 5 along X from its bind pose.
    assert!(near(min, Vec3::new(4.0, -2.0, -3.0)) && near(max, Vec3::new(6.0, 2.0, 3.0)), "{min:?} {max:?}");
    // A box naming a bone past the end uses the last slot of the 1024-bone buffer (zeros), as 0.4.4 did.
    let _ = &mut pose;
}

#[test]
fn ap_prev_anim_blend_weight_is_clamped_and_zero_is_exactly_the_from_pose() {
    let sk = arm();
    let a = anim(vec![anim_bone("j_a", &[Vec3::new(1.0, 0.0, 0.0), Vec3::new(1.0, 0.0, 0.0)])], 2, 30.0, 2);
    let b = anim(vec![anim_bone("j_a", &[Vec3::new(9.0, 0.0, 0.0), Vec3::new(9.0, 0.0, 0.0)])], 2, 24.0, 5);
    let from = Arc::new(XAnimClip::new(a, XAnimType::Relative)) as Arc<dyn AnimClip>;
    let to = Arc::new(XAnimClip::new(b, XAnimType::Relative)) as Arc<dyn AnimClip>;
    let blend = Arc::new(AnimBlendClip::new(Arc::clone(&from), Arc::clone(&to), 1.0));
    // The blend is the from clip's length, rate and notes.
    assert_eq!((blend.framerate(), blend.frame_count(), blend.duration()), (30.0, 2, 2.0 / 30.0));
    assert_eq!(blend.weight(), 0.0);
    let mut pose = (Arc::clone(&blend) as Arc<dyn AnimClip>).bind(Arc::clone(&sk));
    assert_eq!(pose.matched_bones(), 1);
    assert!(pose.drives(1) && !pose.drives(2));

    for (w, x) in [(-3.0f32, 1.0), (0.0, 1.0), (0.5, 5.0), (1.0, 9.0), (8.0, 9.0)] {
        blend.set_weight(w);
        pose.evaluate_world(0.0);
        assert!((pose.world()[0].trans.x - x).abs() < 1e-4, "weight {w}: {:?}", pose.world()[0].trans);
        // j_b is keyed by neither clip: it follows j_a at its bind offset whatever the weight.
        assert!((pose.world()[1].trans.x - x).abs() < 1e-4);
    }
    // Weight 0 returns the from pose's own arrays, bit for bit.
    blend.set_weight(0.0);
    pose.evaluate_world(0.0);
    let mut alone = from.bind(Arc::clone(&sk));
    alone.evaluate_world(0.0);
    assert!(pose.world().iter().zip(alone.world()).all(|(x, y)| x == y) && pose.root() == alone.root());
}

#[test]
fn ap_prev_22_a_rig_shares_bones_by_name_and_hangs_the_rest() {
    let primary = arm();
    // A gun: its own root, one bone the rig has (j_a, in another case), one it doesn't.
    let gun = Arc::new(simple_skeleton(
        &["tag_weapon", "J_A", "j_slide"],
        &[("J_A", -1, Vec3::new(9.0, 9.0, 9.0)), ("j_slide", 0, Vec3::new(0.0, 1.0, 0.0))],
        &[Vec3::ZERO, Vec3::new(9.0, 9.0, 9.0), Vec3::new(9.0, 10.0, 9.0)],
    ));
    let rig = AnimRig::build(&primary, &[AnimRigMember { skeleton: Arc::clone(&gun), parent_tag: Some("J_B".into()) }]);
    let sk = rig.skeleton();
    assert_eq!(sk.bone_names, ["tag_origin", "j_a", "j_b", "tag_weapon", "j_slide"]);
    assert_eq!(rig.added_bones(), 2, "J_A is the rig's j_a");
    assert_eq!((rig.index_of("TAG_WEAPON"), rig.index_of("J_SLIDE"), rig.index_of("nope")), (Some(3), Some(4), None));
    // tag_weapon hangs from j_b (rig bone 2 = child index 1) with no offset: its base mat is j_b's.
    assert_eq!(sk.child_bones[2].parent, 1);
    assert_eq!((sk.child_bones[2].rotation, sk.child_bones[2].translation), (Quat::IDENTITY, Vec3::ZERO));
    assert!(near(sk.base_mats[3].translation, primary.base_mats[2].translation));
    // j_slide's parent was the gun's J_A, which is the rig's j_a (child 0): its base is j_a's plus its own offset.
    assert_eq!(sk.child_bones[3].parent, 0);
    assert!(near(sk.base_mats[4].translation, primary.base_mats[1].translation + Vec3::new(0.0, 1.0, 0.0)));
    // Every bone of a member maps into the rig.
    assert_eq!(rig.map(&gun), [Some(3), Some(1), Some(4)]);

    // With no tag the member root goes under the rig root; the primary's own data is untouched.
    let rig2 = AnimRig::build(&primary, &[AnimRigMember { skeleton: Arc::clone(&gun), parent_tag: None }]);
    assert_eq!(rig2.skeleton().child_bones[2].parent, -1);
    let none = AnimRig::build(&primary, &[]);
    assert_eq!((none.added_bones(), none.skeleton().bone_names.len()), (0, 3));
    // An unknown tag is the root too.
    let rig3 = AnimRig::build(&primary, &[AnimRigMember { skeleton: gun, parent_tag: Some("tag_none".into()) }]);
    assert_eq!(rig3.skeleton().child_bones[2].parent, -1);
}

#[test]
fn ap_prev_22_a_rig_skins_each_member_from_the_shared_pose_by_name() {
    let primary = arm();
    let gun = Arc::new(simple_skeleton(
        &["tag_weapon", "j_a", "j_slide"],
        &[("j_a", -1, Vec3::new(0.0, 10.0, 0.0)), ("j_slide", 0, Vec3::new(0.0, 0.0, 1.0))],
        &[Vec3::new(0.0, 10.0, 5.0), Vec3::new(0.0, 10.0, 0.0), Vec3::new(0.0, 10.0, 1.0)],
    ));
    let rig = AnimRig::build(&primary, &[AnimRigMember { skeleton: Arc::clone(&gun), parent_tag: Some("j_b".into()) }]);
    let data = anim(vec![anim_bone("j_a", &[Vec3::new(2.0, 0.0, 0.0), Vec3::new(2.0, 0.0, 0.0)])], 2, 30.0, 2);
    let mut pose = bound(&data, XAnimType::Relative, rig.skeleton());
    pose.evaluate_world(0.0);
    let map = rig.map(&gun);
    let mut bones = vec![0.0f32; 3 * 16];
    rig.write_skin(pose.as_ref(), &gun, &map, &mut bones);
    // The gun's j_a took the rig's j_a: moved 2 along X from its bind pose; its slide (under j_a) moved with it. The
    // gun is bound where the rig has it, so their skin is the pure +2 translation.
    // A member's root bone is written as the rig transform of its name, as is: tag_weapon sits where j_b is, 2 along X.
    let m = &bones[..12];
    assert!((m[3] - 2.0).abs() < 1e-5 && (m[7] - 10.0).abs() < 1e-5 && (m[11] - 5.0).abs() < 1e-5, "root: {m:?}");
    for bone in 1..3 {
        let m = &bones[bone * 16..bone * 16 + 12];
        assert!((m[3] - 2.0).abs() < 1e-5 && m[7].abs() < 1e-5 && m[11].abs() < 1e-5, "bone {bone}: {m:?}");
    }
    assert_eq!(rig.world_of(pose.as_ref(), None).trans, pose.root().trans);
    assert_eq!(rig.world_of(pose.as_ref(), Some(0)).trans, pose.root().trans);
    assert_eq!(rig.world_of(pose.as_ref(), Some(1)).trans, pose.world()[0].trans);
}

#[test]
fn viewhands_fit_checks_joint_offsets_independently_of_placement_and_sockets() {
    let rig = |socket, shoulder, wrist| {
        let x = |v| Vec3::new(v, 0.0, 0.0);
        simple_skeleton(
            &["tag_origin", "tag_torso", "TAG_weapon_left", "j_shoulder", "j_wrist"],
            &[
                ("tag_torso", -1, Vec3::ZERO),
                ("TAG_weapon_left", 0, x(socket)),
                ("j_shoulder", 0, x(shoulder)),
                ("j_wrist", 2, x(wrist)),
            ],
            &[Vec3::ZERO, Vec3::ZERO, x(socket), x(shoulder), x(shoulder + wrist)],
        )
    };
    let anim = rig(0.0, 0.0, 10.0);
    let hands = rig(47.3, 5.3, 10.0);
    assert_eq!(AnimRig::bind_mismatch(&anim, &hands), Some((47.3, "TAG_weapon_left".into())));
    assert_eq!(AnimRig::viewhands_mismatch(&anim, &hands), Some((0.0, "j_wrist".into())));
    let wrong = rig(47.3, 5.3, 12.0);
    assert_eq!(AnimRig::viewhands_mismatch(&anim, &wrong), Some((2.0, "j_wrist".into())));
    let mut unrelated = hands;
    unrelated.child_bones[3].parent = 0;
    assert_eq!(AnimRig::viewhands_mismatch(&anim, &unrelated), None);
}

#[test]
fn ap_prev_22_bind_mismatch_is_the_worst_joint_distance_in_the_members_root_frame() {
    let primary = arm();
    assert_eq!(AnimRig::bind_mismatch(&primary, &primary).map(|m| m.0), Some(0.0));
    let moved = AnimSkeleton::new(
        primary.bone_names.clone(),
        vec![
            primary.base_mats[0],
            XMeshBaseMat::new(Quat::IDENTITY, Vec3::new(0.0, 13.0, 4.0), 2.0),
            XMeshBaseMat::new(Quat::IDENTITY, Vec3::new(0.0, 10.0, 5.5), 2.0),
        ],
        primary.child_bones.clone(),
        Vec::new(),
    );
    let (d, bone) = AnimRig::bind_mismatch(&primary, &moved).unwrap();
    assert_eq!(bone, "j_a");
    assert!((d - 5.0).abs() < 1e-5, "(0,3,4) away: {d}");
    // A different root name, or no shared bone besides the root, is no verdict.
    let foreign = simple_skeleton(&["tag_weapon", "k_a"], &[("k_a", -1, Vec3::ZERO)], &[Vec3::ZERO, Vec3::ZERO]);
    assert!(AnimRig::bind_mismatch(&primary, &foreign).is_none());
    let lonely = simple_skeleton(&["tag_origin", "k_a"], &[("k_a", -1, Vec3::ZERO)], &[Vec3::ZERO, Vec3::ZERO]);
    assert!(AnimRig::bind_mismatch(&primary, &lonely).is_none());
    // The rotation of the member's root is taken out: a model turned 90 degrees about Z reads as the same.
    let q = Quat::new(0.0, 0.0, std::f32::consts::FRAC_1_SQRT_2, std::f32::consts::FRAC_1_SQRT_2);
    let turned = AnimSkeleton::new(
        primary.bone_names.clone(),
        vec![XMeshBaseMat::new(q, Vec3::ZERO, 2.0), XMeshBaseMat::new(Quat::IDENTITY, Vec3::new(0.0, 10.0, 0.0), 2.0), primary.base_mats[2]],
        primary.child_bones.clone(),
        Vec::new(),
    );
    assert!(AnimRig::bind_mismatch(&primary, &turned).is_some_and(|m| m.0 > 1.0), "the turned root moves its joints in its own frame");
}

#[test]
fn ap_prev_anim_world_space_clips_default_to_30_fps_and_follow_the_part_names() {
    let frames = vec![
        WorldSpaceFrame { rotations: vec![Quat::IDENTITY; 2], positions: vec![Vec3::ZERO, Vec3::new(0.0, 20.0, 0.0)] },
        WorldSpaceFrame { rotations: vec![Quat::IDENTITY; 2], positions: vec![Vec3::ZERO, Vec3::new(0.0, 30.0, 0.0)] },
    ];
    let sk = arm();
    let clip = Arc::new(WorldSpaceClip::new(vec!["TAG_ORIGIN".into(), "J_A".into()], 0.0, frames, no_notes()));
    assert_eq!((clip.framerate(), clip.frame_count(), clip.root_mode()), (30.0, 2, WorldSpaceRoot::Absolute));
    assert_eq!(clip.part_names().len(), 2);
    let mut pose = (Arc::clone(&clip) as Arc<dyn AnimClip>).bind(Arc::clone(&sk));
    assert_eq!(pose.matched_bones(), 1, "the root part does not count as a matched bone");
    assert!(pose.drives(0) && pose.drives(1) && !pose.drives(2));
    pose.evaluate_world(0.5);
    assert!(near(pose.world()[0].trans, Vec3::new(0.0, 25.0, 0.0)), "part names match ignoring case: {:?}", pose.world()[0].trans);
    // j_b has no part: it rides j_a at its bind offset.
    assert!(near(pose.world()[1].trans, Vec3::new(0.0, 25.0, 5.0)));

    // No frames: nothing is driven and everything sits at its bind pose.
    let empty = Arc::new(WorldSpaceClip::new(vec!["j_a".into()], 30.0, Vec::new(), no_notes()));
    let mut pose = (empty as Arc<dyn AnimClip>).bind(sk);
    assert!(!pose.drives(1));
    pose.evaluate_world(0.3);
    assert!(near(pose.world()[0].trans, Vec3::new(0.0, 10.0, 0.0)));
}

#[test]
fn ap_prev_anim_slerp_takes_the_short_way_and_lerps_near_parallel_quaternions() {
    let a = Quat::IDENTITY;
    let b = Quat::new(0.0, 0.0, std::f32::consts::FRAC_1_SQRT_2, std::f32::consts::FRAC_1_SQRT_2); // 90 degrees about Z
    let mid = AnimMath::slerp(a, b, 0.5);
    assert!((mid.z - (std::f32::consts::FRAC_PI_8).sin()).abs() < 1e-6 && (mid.w - (std::f32::consts::FRAC_PI_8).cos()).abs() < 1e-6);
    // -b is the same rotation: the result must be the same one, not the long way round.
    let nb = Quat::new(-b.x, -b.y, -b.z, -b.w);
    let mid2 = AnimMath::slerp(a, nb, 0.5);
    assert!((mid2.z - mid.z).abs() < 1e-6 && (mid2.w - mid.w).abs() < 1e-6, "{mid2:?}");
    // Above |dot| 0.95 it is a plain lerp (not renormalised): 0.5 * (a + c) exactly.
    let c = Quat::new(0.0, 0.0, 0.1, 0.99);
    let l = AnimMath::slerp(a, c, 0.5);
    assert_eq!((l.z, l.w), (0.05, 0.995));
    assert_eq!(AnimMath::slerp(a, b, 0.0), a);
    assert_eq!(AnimMath::lerp(2.0, 6.0, 0.25), 3.0);
}

#[test]
fn ap_prev_anim_matrix_helpers_invert_and_compose_rigid_transforms() {
    // A quarter turn about Z with a translation: M * inverse(M) is the identity.
    let q = Quat::new(0.0, 0.0, std::f32::consts::FRAC_1_SQRT_2, std::f32::consts::FRAC_1_SQRT_2);
    let m = AnimMat::new(q, Vec3::new(3.0, 4.0, 5.0), 2.0 / q.length_squared());
    let inv = AnimMath::to_inverse_matrix(&m);
    let mut w = AnimMath::to_axis(&m);
    (w.t0, w.t1, w.t2) = (3.0, 4.0, 5.0);
    let id = AnimMath::multiply(&w, &inv);
    for (got, want) in [(id.m00, 1.0), (id.m11, 1.0), (id.m22, 1.0), (id.m01, 0.0), (id.m10, 0.0), (id.t0, 0.0), (id.t1, 0.0), (id.t2, 0.0)] {
        assert!((got - want).abs() < 1e-5, "{id:?}");
    }
    // Compose: child then parent. A child offset (1,0,0) under a parent turned 90 degrees about Z lands on +Y.
    let parent = AnimMat::new(q, Vec3::new(10.0, 0.0, 0.0), 2.0 / q.length_squared());
    let child = AnimMat::new(Quat::IDENTITY, Vec3::new(1.0, 0.0, 0.0), 2.0);
    let c = AnimRig::compose(&child, &parent);
    assert!(near(c.trans, Vec3::new(10.0, 1.0, 0.0)), "{:?}", c.trans);
    assert!((c.quat.z - q.z).abs() < 1e-6);
    // A degenerate (zero) product keeps the default weight.
    let zero = AnimMat::new(Quat::new(0.0, 0.0, 0.0, 0.0), Vec3::ZERO, 2.0);
    assert_eq!(AnimRig::compose(&zero, &zero).trans_weight, 2.0);
}

#[test]
fn ap_prev_anim_poses_hold_their_clip_and_skeleton() {
    let sk = arm();
    let data = anim(vec![], 1, 30.0, 1);
    let clip = Arc::new(XAnimClip::new(data, XAnimType::Relative)) as Arc<dyn AnimClip>;
    let pose = Arc::clone(&clip).bind(Arc::clone(&sk));
    assert!(Arc::ptr_eq(pose.skeleton(), &sk));
    assert_eq!(pose.clip().frame_count(), clip.frame_count());
    assert_eq!(pose.matched_bones(), 0);
    assert!(clip.notetracks().is_empty());
}
