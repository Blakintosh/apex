//! Two clips on one skeleton, mixed by a weight (C# `AnimBlendClip`): `from` plays on the clock, `to` is held at
//! `to_time`. The weapon recoil preview uses it for hip (the idle anim) to ADS (the ADS-up anim's last frame). As the
//! game layers anims, per bone and relative to the parent: a bone `to` keys is mixed from `from`'s towards `to`'s, a bone
//! it lacks keeps `from`'s (an ADS-up anim that keys only tag_torso carries the idle arms to the eye). Weight 0 is
//! exactly `from`'s pose.

use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};

use super::clip::{AnimClip, AnimPose};
use super::mat::{AnimMat, AnimMath};
use super::rig::AnimRig;
use super::skeleton::AnimSkeleton;
use crate::assets::math::{Vec3, Vec4};
use crate::assets::xanim::XAnimNote;

pub struct AnimBlendClip {
    from: Arc<dyn AnimClip>,
    to: Arc<dyn AnimClip>,
    to_time: f32,
    weight: AtomicU32,
}

impl AnimBlendClip {
    pub fn new(from: Arc<dyn AnimClip>, to: Arc<dyn AnimClip>, to_time: f32) -> AnimBlendClip {
        AnimBlendClip { from, to, to_time, weight: AtomicU32::new(0f32.to_bits()) }
    }

    pub fn from(&self) -> &Arc<dyn AnimClip> {
        &self.from
    }

    pub fn to(&self) -> &Arc<dyn AnimClip> {
        &self.to
    }

    pub fn to_time(&self) -> f32 {
        self.to_time
    }

    /// 0 = `from`, 1 = `to` layered on it. A pose reads it when it is next evaluated: whoever changes it re-evaluates the
    /// pose.
    pub fn weight(&self) -> f32 {
        f32::from_bits(self.weight.load(Ordering::Relaxed))
    }

    pub fn set_weight(&self, weight: f32) {
        self.weight.store(weight.to_bits(), Ordering::Relaxed);
    }
}

impl AnimClip for AnimBlendClip {
    fn framerate(&self) -> f32 {
        self.from.framerate()
    }

    fn frame_count(&self) -> i32 {
        self.from.frame_count()
    }

    fn notetracks(&self) -> &[XAnimNote] {
        self.from.notetracks()
    }

    fn bind(self: Arc<Self>, skeleton: Arc<AnimSkeleton>) -> Box<dyn AnimPose> {
        let from = Arc::clone(&self.from).bind(Arc::clone(&skeleton));
        let to = Arc::clone(&self.to).bind(Arc::clone(&skeleton));
        let n = skeleton.child_bones.len();
        Box::new(Pose { skeleton, clip: self, from, to, world: vec![AnimMat::default(); n], weight: 0.0, root: AnimMat::IDENTITY })
    }
}

struct Pose {
    skeleton: Arc<AnimSkeleton>,
    clip: Arc<AnimBlendClip>,
    from: Box<dyn AnimPose>,
    to: Box<dyn AnimPose>,
    world: Vec<AnimMat>,
    weight: f32,
    root: AnimMat,
}

impl AnimPose for Pose {
    fn skeleton(&self) -> &Arc<AnimSkeleton> {
        &self.skeleton
    }

    fn clip(&self) -> Arc<dyn AnimClip> {
        Arc::clone(&self.clip) as Arc<dyn AnimClip>
    }

    fn matched_bones(&self) -> usize {
        self.from.matched_bones()
    }

    fn drives(&self, bone: usize) -> bool {
        self.from.drives(bone) || self.to.drives(bone)
    }

    fn world(&self) -> &[AnimMat] {
        if self.weight <= 0.0 { self.from.world() } else { &self.world }
    }

    fn extra(&self) -> &[Vec4] {
        self.from.extra()
    }

    fn root(&self) -> AnimMat {
        self.root
    }

    fn evaluate_world(&mut self, t: f32) {
        self.weight = self.clip.weight().clamp(0.0, 1.0);
        self.from.evaluate_world(t);
        if self.weight <= 0.0 {
            self.root = self.from.root();
            return;
        }
        self.to.evaluate_world(self.clip.to_time);
        let roots = self.skeleton.root_count();
        let a = self.from.world();
        let b = self.to.world();
        let from_root = self.from.root();
        let to_root = self.to.root();
        let root = if self.to.drives(0) { mix(&from_root, &to_root, self.weight) } else { from_root };
        self.root = root;
        for i in 0..self.world.len() {
            let p = self.skeleton.child_bones[i].parent;
            let pidx = usize::try_from(p).ok();
            let mut local = local_of(&a[i], &pidx.map_or(from_root, |p| a[p]));
            if self.to.drives(i + roots) {
                local = mix(&local, &local_of(&b[i], &pidx.map_or(to_root, |p| b[p])), self.weight);
            }
            let parent = pidx.map_or(root, |p| self.world[p]);
            self.world[i] = AnimRig::compose(&local, &parent);
        }
    }
}

/// `world` relative to `parent`: what `AnimRig::compose` undoes.
fn local_of(world: &AnimMat, parent: &AnimMat) -> AnimMat {
    let q = AnimMath::multiply_parent(parent.quat.unit_or_identity().conjugate(), world.quat.unit_or_identity());
    let m = AnimMath::to_axis(parent);
    let d = world.trans - parent.trans;
    let t = Vec3::new(
        d.x * m.m00 + d.y * m.m01 + d.z * m.m02,
        d.x * m.m10 + d.y * m.m11 + d.z * m.m12,
        d.x * m.m20 + d.y * m.m21 + d.z * m.m22,
    );
    AnimMat::new(q, t, 2.0)
}

fn mix(a: &AnimMat, b: &AnimMat, w: f32) -> AnimMat {
    let q = AnimMath::slerp(a.quat.unit_or_identity(), b.quat.unit_or_identity(), w);
    let len_sq = ((q.x * q.x + q.y * q.y) + q.z * q.z) + q.w * q.w;
    AnimMat::new(q, AnimMath::lerp3(a.trans, b.trans, w), if len_sq > 0.001 { 2.0 / len_sq } else { 2.0 })
}
