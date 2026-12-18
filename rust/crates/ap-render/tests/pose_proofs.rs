//! The joints overlay's lines and the view tag a first-person camera looks from, on small hand-made skeletons (AP-PREV-36,
//! AP-PREV-37). No install and no device.

#![allow(clippy::expect_used, clippy::unwrap_used, clippy::panic)]
#![cfg(windows)]

use std::sync::Arc;

use ap_render::assets::pose::{find_view_tag, joint_overlay};
use ap_render_data::animation::{AnimClip, AnimPose, AnimSkeleton, XAnimClip, XAnimType};
use ap_render_data::assets::math::{Quat, Vec3};
use ap_render_data::assets::{XAnimData, XMeshBaseMat, XMeshBone};

fn skeleton(names: &[&str], children: &[(&str, i32, Vec3)], bind: &[Vec3]) -> Arc<AnimSkeleton> {
    Arc::new(AnimSkeleton::new(
        names.iter().map(|n| (*n).to_owned()).collect(),
        bind.iter().map(|t| XMeshBaseMat::new(Quat::IDENTITY, *t, 2.0)).collect(),
        children.iter().map(|(n, p, t)| XMeshBone::new(n, *p, Quat::IDENTITY, *t)).collect(),
        Vec::new(),
    ))
}

fn bound(sk: &Arc<AnimSkeleton>) -> Box<dyn AnimPose> {
    let data = Arc::new(XAnimData {
        framerate: 30.0,
        frame_count: 2,
        delta_rotations: vec![Quat::IDENTITY; 2],
        delta_translations: vec![Vec3::ZERO; 2],
        bones: Vec::new(),
        notetracks: Vec::new(),
    });
    (Arc::new(XAnimClip::new(data, XAnimType::Relative)) as Arc<dyn AnimClip>).bind(Arc::clone(sk))
}

#[test]
fn ap_prev_37_a_line_joins_every_bone_to_its_parent_and_joints_under_a_thousandth_of_an_inch_apart_are_skipped() {
    // tag_origin; j_a under the root 10 up; j_b 5 above j_a; j_c 0.0005 from j_b (too close for a line).
    let sk = skeleton(
        &["tag_origin", "j_a", "j_b", "j_c"],
        &[("j_a", -1, Vec3::new(0.0, 10.0, 0.0)), ("j_b", 0, Vec3::new(0.0, 0.0, 5.0)), ("j_c", 1, Vec3::new(0.0, 0.0, 0.0005))],
        &[Vec3::ZERO, Vec3::new(0.0, 10.0, 0.0), Vec3::new(0.0, 10.0, 5.0), Vec3::new(0.0, 10.0, 5.0005)],
    );
    let mut pose = bound(&sk);
    pose.evaluate_world(0.0);
    let overlay = joint_overlay(pose.as_ref());
    // A marker per joint, even the one whose line is skipped.
    assert_eq!(overlay.joints.len(), 4);
    assert_eq!(overlay.segments.len(), 4, "two lines of two points: j_c's is skipped");
    // Parent first, child second.
    assert_eq!(overlay.segments[0], [0.0, 0.0, 0.0]);
    assert_eq!(overlay.segments[1], [0.0, 10.0, 0.0]);
    assert_eq!(overlay.segments[2], [0.0, 10.0, 0.0]);
    assert_eq!(overlay.segments[3], [0.0, 10.0, 5.0]);
}

#[test]
fn ap_prev_37_a_line_of_exactly_a_thousandth_is_drawn() {
    // 0.001 in is the squared-distance threshold 1e-6: a hair over is a line.
    let sk = skeleton(&["tag_origin", "j"], &[("j", -1, Vec3::new(0.0, 0.0, 0.0011))], &[Vec3::ZERO, Vec3::new(0.0, 0.0, 0.0011)]);
    let mut pose = bound(&sk);
    pose.evaluate_world(0.0);
    assert_eq!(joint_overlay(pose.as_ref()).segments.len(), 2);
}

#[test]
fn ap_prev_36_the_view_tag_is_tag_camera_else_tag_view() {
    let sk = skeleton(&["tag_origin", "tag_view", "tag_camera"], &[], &[Vec3::ZERO; 3]);
    assert_eq!(find_view_tag(&sk), Some(2), "tag_camera wins");
    let sk = skeleton(&["tag_origin", "TAG_VIEW"], &[], &[Vec3::ZERO; 2]);
    assert_eq!(find_view_tag(&sk), Some(1), "case does not matter");
    let sk = skeleton(&["tag_origin", "j"], &[], &[Vec3::ZERO; 2]);
    assert_eq!(find_view_tag(&sk), None);
}
