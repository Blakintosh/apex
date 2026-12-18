//! An animation given as model-space part transforms per frame (C# `WorldSpaceClip`): what raw `.xanim_export` /
//! `.xanim_bin` files hold, for previews without an xanim cache. Bound to a skeleton by part name: matched bones take
//! the interpolated part transform (slerp/lerp at APE's frame pair); unmatched bones follow their parent with their bind
//! offset; the root bone stays at the origin unless a part of that name exists. Skinning then matches the cache path
//! (`inverse(base) . world`). The xmodel's GDT `scale` is not applied to part positions.

use std::collections::HashMap;
use std::sync::Arc;

use ap_gdt::parse::fold_key;

use super::clip::{AnimClip, AnimPose, frame_pair};
use super::mat::{AnimMat, AnimMath};
use super::skeleton::AnimSkeleton;
use crate::assets::math::{Quat, Vec3};
use crate::assets::xanim::XAnimNote;

/// One frame of a model-space animation: rotation and position per part.
#[derive(Clone, Debug)]
pub struct WorldSpaceFrame {
    pub rotations: Vec<Quat>,
    pub positions: Vec<Vec3>,
}

/// How a `WorldSpaceClip` places the parts when the export has a part for the model's root bone (usually `tag_origin`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum WorldSpaceRoot {
    /// Parts as exported; the root bone follows its part.
    #[default]
    Absolute,
    /// Parts relative to the root part of the same frame, root at the origin (relative anims: the converter drops the
    /// root).
    Relative,
    /// Parts relative to the root part of frame 0; the root carries the motion since then (delta anims).
    Delta,
}

pub struct WorldSpaceClip {
    part_names: Vec<String>,
    framerate: f32,
    frames: Vec<WorldSpaceFrame>,
    notetracks: Vec<XAnimNote>,
    root: WorldSpaceRoot,
}

impl WorldSpaceClip {
    pub fn new(part_names: Vec<String>, framerate: f32, frames: Vec<WorldSpaceFrame>, notetracks: Vec<XAnimNote>) -> WorldSpaceClip {
        WorldSpaceClip {
            part_names,
            framerate: if framerate > 0.0 { framerate } else { 30.0 },
            frames,
            notetracks,
            root: WorldSpaceRoot::Absolute,
        }
    }

    /// Root-part handling (default: parts as exported).
    pub fn with_root(mut self, root: WorldSpaceRoot) -> WorldSpaceClip {
        self.root = root;
        self
    }

    pub fn part_names(&self) -> &[String] {
        &self.part_names
    }

    pub fn frames(&self) -> &[WorldSpaceFrame] {
        &self.frames
    }

    pub fn root_mode(&self) -> WorldSpaceRoot {
        self.root
    }
}

impl AnimClip for WorldSpaceClip {
    fn framerate(&self) -> f32 {
        self.framerate
    }

    fn frame_count(&self) -> i32 {
        self.frames.len() as i32
    }

    fn notetracks(&self) -> &[XAnimNote] {
        &self.notetracks
    }

    fn bind(self: Arc<Self>, skeleton: Arc<AnimSkeleton>) -> Box<dyn AnimPose> {
        Box::new(Pose::new(skeleton, self))
    }
}

struct Pose {
    skeleton: Arc<AnimSkeleton>,
    clip: Arc<WorldSpaceClip>,
    /// Per bone (xmesh order): part index or none.
    part: Vec<Option<usize>>,
    world: Vec<AnimMat>,
    bind_local: Vec<AnimMat>,
    root: AnimMat,
    matched: usize,
}

impl Pose {
    fn new(skeleton: Arc<AnimSkeleton>, clip: Arc<WorldSpaceClip>) -> Pose {
        let mut by_name: HashMap<String, usize> = HashMap::new();
        for (i, name) in clip.part_names.iter().enumerate() {
            by_name.entry(fold_key(name).into_owned()).or_insert(i);
        }
        let roots = skeleton.root_count();
        let mut matched = 0;
        let part: Vec<Option<usize>> = skeleton
            .bone_names
            .iter()
            .enumerate()
            .map(|(i, name)| {
                let p = by_name.get(fold_key(name).as_ref()).copied();
                if p.is_some() && i >= roots {
                    matched += 1;
                }
                p
            })
            .collect();
        let n = skeleton.child_bones.len();
        let bind_local = (0..n).map(|i| skeleton.bind_local(i)).collect();
        Pose { world: vec![AnimMat::default(); n], bind_local, skeleton, clip, part, root: AnimMat::IDENTITY, matched }
    }

    fn sample(&self, part: usize, a: usize, b: usize, frac: f32) -> AnimMat {
        let fa = &self.clip.frames[a];
        let fb = &self.clip.frames[b];
        let q = AnimMath::slerp(fa.rotations[part], fb.rotations[part], frac);
        let len_sq = ((q.x * q.x + q.y * q.y) + q.z * q.z) + q.w * q.w;
        AnimMat::new(q, AnimMath::lerp3(fa.positions[part], fb.positions[part], frac), if len_sq > 0.001 { 2.0 / len_sq } else { 2.0 })
    }
}

impl AnimPose for Pose {
    fn skeleton(&self) -> &Arc<AnimSkeleton> {
        &self.skeleton
    }

    fn clip(&self) -> Arc<dyn AnimClip> {
        Arc::clone(&self.clip) as Arc<dyn AnimClip>
    }

    fn matched_bones(&self) -> usize {
        self.matched
    }

    fn drives(&self, bone: usize) -> bool {
        !self.clip.frames.is_empty() && self.part.get(bone).is_some_and(Option::is_some)
    }

    fn world(&self) -> &[AnimMat] {
        &self.world
    }

    fn root(&self) -> AnimMat {
        self.root
    }

    fn evaluate_world(&mut self, t: f32) {
        let (fi, lerp_to, frac) = frame_pair(self.clip.frame_count(), t);
        let (fi, lerp_to) = (fi as usize, lerp_to as usize);
        let roots = self.skeleton.root_count();
        let has_frames = !self.clip.frames.is_empty();
        let root_part = self.part.first().copied().flatten();
        let mut root = match root_part {
            Some(p) if has_frames => self.sample(p, fi, lerp_to, frac),
            _ => AnimMat::IDENTITY,
        };

        // Relative / delta anims: parts re-expressed against the root part (this frame's, or frame 0's for root motion).
        let rebase_part = if self.clip.root != WorldSpaceRoot::Absolute && has_frames { root_part } else { None };
        let mut to_root = AnimMat::IDENTITY;
        if let Some(p) = rebase_part {
            to_root = inverse(&if self.clip.root == WorldSpaceRoot::Relative { root } else { self.sample(p, 0, 0, 0.0) });
            root = if self.clip.root == WorldSpaceRoot::Relative { AnimMat::IDENTITY } else { concat(&root, &to_root) };
        }
        let rebase = rebase_part.is_some();

        for i in 0..self.world.len() {
            if let Some(part) = self.part.get(i + roots).copied().flatten().filter(|_| has_frames) {
                let w = self.sample(part, fi, lerp_to, frac);
                self.world[i] = if rebase { concat(&w, &to_root) } else { w };
                continue;
            }
            let parent = match usize::try_from(self.skeleton.child_bones[i].parent).ok().and_then(|p| self.world.get(p)) {
                Some(p) => *p,
                None => root,
            };
            let local = self.bind_local[i];
            let q = AnimMath::multiply_parent(parent.quat, local.quat);
            let len_sq = ((q.x * q.x + q.y * q.y) + q.z * q.z) + q.w * q.w;
            let m = AnimMath::to_axis(&parent);
            let lt = local.trans;
            self.world[i] = AnimMat::new(
                q,
                Vec3::new(
                    ((lt.x * m.m00 + lt.y * m.m10) + lt.z * m.m20) + parent.trans.x,
                    ((lt.x * m.m01 + lt.y * m.m11) + lt.z * m.m21) + parent.trans.y,
                    ((lt.x * m.m02 + lt.y * m.m12) + lt.z * m.m22) + parent.trans.z,
                ),
                if len_sq > 0.001 { 2.0 / len_sq } else { 2.0 },
            );
        }
        self.root = root;
    }
}

/// `child` then `parent` (row vectors: child . parent).
fn concat(child: &AnimMat, parent: &AnimMat) -> AnimMat {
    let q = AnimMath::multiply_parent(parent.quat, child.quat);
    let len_sq = ((q.x * q.x + q.y * q.y) + q.z * q.z) + q.w * q.w;
    let m = AnimMath::to_axis(parent);
    let lt = child.trans;
    AnimMat::new(
        q,
        Vec3::new(
            ((lt.x * m.m00 + lt.y * m.m10) + lt.z * m.m20) + parent.trans.x,
            ((lt.x * m.m01 + lt.y * m.m11) + lt.z * m.m21) + parent.trans.y,
            ((lt.x * m.m02 + lt.y * m.m12) + lt.z * m.m22) + parent.trans.z,
        ),
        if len_sq > 0.001 { 2.0 / len_sq } else { 2.0 },
    )
}

fn inverse(a: &AnimMat) -> AnimMat {
    let q = a.quat.normalize().conjugate();
    AnimMat::new(q, (-a.trans).transform(q), 2.0)
}
