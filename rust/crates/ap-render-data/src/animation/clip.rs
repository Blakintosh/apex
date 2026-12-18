//! Clips and poses (C# `AnimClip`, `AnimPose`): a clip is frames, a rate and notetracks that can bind to a skeleton by
//! bone name; a pose is a clip bound to one skeleton, evaluated at a normalised time into the b11 bone buffer.

use std::sync::Arc;

use super::mat::{AnimMat, AnimMath};
use super::skeleton::{AnimBoneLayout, AnimSkeleton};
use crate::assets::math::{Vec3, Vec4};
use crate::assets::xanim::XAnimNote;

/// An animation that can drive a model skeleton in APE's preview: frame count and rate (duration = frames / fps),
/// notetracks, and `bind` to a skeleton, which matches bones by name.
pub trait AnimClip: Send + Sync {
    /// Frames per second.
    fn framerate(&self) -> f32;

    /// Frame count N as APE holds it (`XAnim+0x4C`): looping anims exclude the closing copy of frame 0.
    fn frame_count(&self) -> i32;

    fn notetracks(&self) -> &[XAnimNote];

    /// `XAnim_GetDuration`: `(float)N / fps` seconds.
    fn duration(&self) -> f32 {
        if self.framerate() > 0.0 { self.frame_count() as f32 / self.framerate() } else { 0.0 }
    }

    /// Binds the clip to a skeleton (bone matching by name).
    fn bind(self: Arc<Self>, skeleton: Arc<AnimSkeleton>) -> Box<dyn AnimPose>;
}

/// A clip bound to one skeleton: evaluates the b11 bone buffer (xmesh bone order) at a normalised time.
pub trait AnimPose {
    fn skeleton(&self) -> &Arc<AnimSkeleton>;

    fn clip(&self) -> Arc<dyn AnimClip>;

    /// Model bones the clip drives (matched by name).
    fn matched_bones(&self) -> usize;

    /// True when the clip has data for skeleton bone `bone` (bones below `root_count` are the root); a bone it lacks only
    /// follows its parent. The game layers anims per bone this way: an anim that lacks a bone leaves it to the others (an
    /// ADS-up anim that keys only tag_torso moves the arms, not their pose).
    fn drives(&self, _bone: usize) -> bool {
        true
    }

    /// Evaluates the model-space pose at normalised time `t` into `root` and `world` (`Anim_EvaluateLocalToWorld`)
    /// without building skinning matrices.
    fn evaluate_world(&mut self, t: f32);

    /// The root transform (bones below `root_count`) of the last `evaluate_world`.
    fn root(&self) -> AnimMat;

    /// Model-space transform per child bone (`child_bones` order) of the last `evaluate_world`.
    fn world(&self) -> &[AnimMat];

    /// The extra channel per child bone of the last `evaluate_world` (empty = zeros).
    fn extra(&self) -> &[Vec4] {
        &[]
    }

    /// Writes `bone_count` (at most 1024) bones of 16 floats, `objMatrixT` rows then `extra`, for normalised time `t`
    /// (0..1 over the clip; see `AnimClock`). `bones` holds `bone_count * 16` floats.
    fn evaluate(&mut self, t: f32, bones: &mut [f32]) {
        self.evaluate_world(t);
        let sk = Arc::clone(self.skeleton());
        write_skin(&sk, &self.root(), self.world(), self.extra(), bones);
    }

    /// The model-space box APE frames an animated preview on: every corner of every xmesh bone box, skinned by the pose at
    /// `t` (APE uses t = 0, the pose when the anim is bound; this reproduces the captured cameras, animation.md 7).
    /// `None` when the mesh has no bone boxes.
    fn posed_bone_bounds(&mut self, t: f32) -> Option<(Vec3, Vec3)> {
        let sk = Arc::clone(self.skeleton());
        let boxes = &sk.bone_bounds;
        if boxes.is_empty() {
            return None;
        }
        let mut bones = vec![0.0f32; AnimBoneLayout::MAX_BONES * AnimBoneLayout::FLOATS_PER_BONE];
        self.evaluate(t, &mut bones);
        let mut min = Vec3::splat(f32::MAX);
        let mut max = Vec3::splat(f32::MIN);
        for b in boxes {
            let o = (b.bone_index as usize).min(AnimBoneLayout::MAX_BONES - 1) * AnimBoneLayout::FLOATS_PER_BONE;
            for k in 0..8 {
                let p = Vec3::new(
                    if k & 1 != 0 { b.max.x } else { b.min.x },
                    if k & 2 != 0 { b.max.y } else { b.min.y },
                    if k & 4 != 0 { b.max.z } else { b.min.z },
                );
                let q = Vec3::new(
                    bones[o] * p.x + bones[o + 1] * p.y + bones[o + 2] * p.z + bones[o + 3],
                    bones[o + 4] * p.x + bones[o + 5] * p.y + bones[o + 6] * p.z + bones[o + 7],
                    bones[o + 8] * p.x + bones[o + 9] * p.y + bones[o + 10] * p.z + bones[o + 11],
                );
                min = min.min(q);
                max = max.max(q);
            }
        }
        Some((min, max))
    }
}

/// `Anim_BuildSkinMatrices` (0x140481700): bones below `root_count` take the root transform as is; every other bone i
/// gets `inverse(base[i]) . world[i - rootCount]` and its extra channel. `bones` holds `bone_count * 16` floats.
pub fn write_skin(sk: &AnimSkeleton, root: &AnimMat, world: &[AnimMat], extra: &[Vec4], bones: &mut [f32]) {
    let count = sk.bone_count().min(AnimBoneLayout::MAX_BONES);
    let roots = sk.root_count();
    let inverse_base = sk.inverse_base_mats();
    for (i, dst) in bones.as_chunks_mut::<{ AnimBoneLayout::FLOATS_PER_BONE }>().0.iter_mut().take(count).enumerate() {
        if i < roots {
            let axis = AnimMath::to_axis(root);
            AnimMath::store_transposed(&axis, root.trans.x, root.trans.y, root.trans.z, dst);
            dst[12..16].fill(0.0);
            continue;
        }
        let j = i - roots;
        let inv = &inverse_base[i];
        let mut w = AnimMath::to_axis(&world[j]);
        w.t0 = world[j].trans.x;
        w.t1 = world[j].trans.y;
        w.t2 = world[j].trans.z;
        let skin = AnimMath::multiply(inv, &w);
        AnimMath::store_transposed(&skin, skin.t0, skin.t1, skin.t2, dst);
        let e = if extra.is_empty() { Vec4::ZERO } else { extra[j] };
        dst[12] = e.x;
        dst[13] = e.y;
        dst[14] = e.z;
        dst[15] = e.w;
    }
}

/// APE's frame pair for a normalised time: `f = (N-1) * t`, `lerpTo = min(floor(f) + 1, N-1)`; the frame number, the
/// frame to lerp to and the fraction between them.
///
/// Fixed from 0.4.4: a time far below 0 (`f <= -2`) gave a negative `lerpTo` that indexed a frame array out of range;
/// it is clamped to the first frame.
pub fn frame_pair(frame_count: i32, t: f32) -> (i32, i32, f32) {
    if frame_count <= 1 {
        return (0, 0, 0.0);
    }
    let last = frame_count - 1;
    let f = last as f32 * t;
    let frame = f as i32;
    let lerp_to = if last >= frame.saturating_add(1) { frame + 1 } else { last };
    let frac = f - frame as f32;
    (frame.clamp(0, last), lerp_to.clamp(0, last), frac)
}
