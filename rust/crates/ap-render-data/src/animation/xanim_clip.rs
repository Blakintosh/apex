//! An xanim v11 cache evaluated exactly like APE's preview (C# `XAnimClip`; `Anim_EvaluateLocalToWorld`, 0x140481070): per
//! model child bone, the anim bone of the same name is sampled (quaternion slerp, translation lerp, extra-channel lerp)
//! or, when the anim lacks it, the bind rotation with zero translation offset is used; the anim translation is an offset
//! added to the model's bind translation; the result is concatenated onto the parent (or the root transform), and the
//! root takes the delta channel for root-motion types.

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use super::clip::{AnimClip, AnimPose, frame_pair};
use super::mat::{AnimMat, AnimMath};
use super::skeleton::AnimSkeleton;
use crate::assets::math::{Vec3, Vec4};
use crate::assets::xanim::{XAnimData, XAnimNote};

/// GDT xanim `type`, in APE's table order (`XAnim_TypeFromString`, 0x1406341A0).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum XAnimType {
    Absolute = 0,
    Relative = 1,
    Delta = 2,
    Delta3d = 3,
    Additive = 4,
    MpTorso = 5,
    MpLegs = 6,
    MpFullbody = 7,
}

impl XAnimType {
    const NAMES: [&'static str; 8] = ["absolute", "relative", "delta", "delta3d", "additive", "mp_torso", "mp_legs", "mp_fullbody"];
    const ALL: [XAnimType; 8] = [
        XAnimType::Absolute,
        XAnimType::Relative,
        XAnimType::Delta,
        XAnimType::Delta3d,
        XAnimType::Additive,
        XAnimType::MpTorso,
        XAnimType::MpLegs,
        XAnimType::MpFullbody,
    ];

    /// The GDT spelling (`"delta"`, ...).
    pub fn to_gdt(self) -> &'static str {
        Self::NAMES[self as usize]
    }

    /// Parses a GDT `type` value (case-sensitive like APE); `None` for unknown values.
    pub fn parse(value: Option<&str>) -> Option<XAnimType> {
        let v = value.unwrap_or("").trim();
        Self::NAMES.iter().position(|n| *n == v).map(|i| Self::ALL[i])
    }

    /// Types whose root motion (the cache's delta channel) moves the root in the preview: delta, delta3d and
    /// mp_fullbody (`Anim_EvaluateLocalToWorld` tests the type number against a mask and excludes mp_legs).
    pub fn has_root_motion(self) -> bool {
        matches!(self, XAnimType::Delta | XAnimType::Delta3d | XAnimType::MpFullbody)
    }
}

pub struct XAnimClip {
    data: Arc<XAnimData>,
    type_: XAnimType,
    apply_root_motion: AtomicBool,
    add_bind_translation: bool,
}

impl XAnimClip {
    pub fn new(data: Arc<XAnimData>, type_: XAnimType) -> XAnimClip {
        XAnimClip { data, type_, apply_root_motion: AtomicBool::new(true), add_bind_translation: true }
    }

    /// Add the model's bind local translation to every anim translation, as APE does (animation.md 4) whatever the GDT
    /// `useBones` says, so a `useBones = 0` anim, whose cache holds full local translations, gets the bind offset twice.
    /// False takes the cache translations as the full local translation: right for `useBones = 0` only (with `useBones =
    /// 1` the converter subtracted the bind, conversion.md 3.9, and APE's sum is right). True by default.
    pub fn with_add_bind_translation(mut self, add: bool) -> XAnimClip {
        self.add_bind_translation = add;
        self
    }

    pub fn data(&self) -> &Arc<XAnimData> {
        &self.data
    }

    pub fn type_(&self) -> XAnimType {
        self.type_
    }

    /// Root motion on (APE's preview slot flag, set whenever the slot plays an anim).
    pub fn apply_root_motion(&self) -> bool {
        self.apply_root_motion.load(Ordering::Relaxed)
    }

    pub fn set_apply_root_motion(&self, on: bool) {
        self.apply_root_motion.store(on, Ordering::Relaxed);
    }

    pub fn add_bind_translation(&self) -> bool {
        self.add_bind_translation
    }
}

impl AnimClip for XAnimClip {
    fn framerate(&self) -> f32 {
        self.data.framerate
    }

    fn frame_count(&self) -> i32 {
        self.data.frame_count as i32
    }

    fn notetracks(&self) -> &[XAnimNote] {
        &self.data.notetracks
    }

    fn bind(self: Arc<Self>, skeleton: Arc<AnimSkeleton>) -> Box<dyn AnimPose> {
        Box::new(Pose::new(skeleton, self))
    }
}

struct Pose {
    skeleton: Arc<AnimSkeleton>,
    clip: Arc<XAnimClip>,
    /// Per child bone: the anim bone of the same name.
    map: Vec<Option<usize>>,
    extra: Vec<Option<Vec<Vec4>>>,
    world: Vec<AnimMat>,
    extra_out: Vec<Vec4>,
    root: AnimMat,
    matched: usize,
}

impl Pose {
    fn new(skeleton: Arc<AnimSkeleton>, clip: Arc<XAnimClip>) -> Pose {
        // Anim_ModelInstBindAnim: name -> anim bone index (std::map, exact names), none when absent.
        let mut by_name: HashMap<&str, usize> = HashMap::new();
        for (i, b) in clip.data.bones.iter().enumerate() {
            by_name.entry(b.name.as_str()).or_insert(i);
        }
        let n = skeleton.child_bones.len();
        let mut map = vec![None; n];
        let mut extra = vec![None; n];
        let mut matched = 0;
        for i in 0..n {
            let Some(&ab) = by_name.get(skeleton.child_bones[i].name.as_str()) else { continue };
            map[i] = Some(ab);
            matched += 1;
            let bytes = &clip.data.bones[ab].extra;
            if bytes.iter().any(|&b| b != 0) {
                extra[i] = Some(
                    bytes
                        .as_chunks::<16>()
                        .0
                        .iter()
                        .map(|c| {
                            let f = |o: usize| f32::from_le_bytes([c[o], c[o + 1], c[o + 2], c[o + 3]]);
                            Vec4::new(f(0), f(4), f(8), f(12))
                        })
                        .collect(),
                );
            }
        }
        Pose { world: vec![AnimMat::default(); n], extra_out: vec![Vec4::ZERO; n], skeleton, clip, map, extra, root: AnimMat::IDENTITY, matched }
    }

    fn animated(&self, i: usize) -> Option<usize> {
        self.map[i].filter(|&ab| !self.clip.data.bones[ab].rotations.is_empty())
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
        let roots = self.skeleton.root_count();
        if bone < roots {
            self.clip.apply_root_motion() && self.clip.type_.has_root_motion() && !self.clip.data.delta_rotations.is_empty()
        } else {
            self.animated(bone - roots).is_some()
        }
    }

    fn world(&self) -> &[AnimMat] {
        &self.world
    }

    fn extra(&self) -> &[Vec4] {
        &self.extra_out
    }

    fn root(&self) -> AnimMat {
        self.root
    }

    fn evaluate_world(&mut self, t: f32) {
        let data = Arc::clone(&self.clip.data);
        let (fi, lerp_to, frac) = frame_pair(self.clip.frame_count(), t);
        let (fi, lerp_to) = (fi as usize, lerp_to as usize);

        let mut root = AnimMat::IDENTITY;
        let dq = &data.delta_rotations;
        if self.clip.apply_root_motion() && self.clip.type_.has_root_motion() && !dq.is_empty() {
            let a = fi.min(dq.len() - 1);
            let b = lerp_to.min(dq.len() - 1);
            root.quat = AnimMath::slerp(dq[a], dq[b], frac);
            root.trans = AnimMath::lerp3(data.delta_translations[a], data.delta_translations[b], frac);
        }
        root.trans_weight = 2.0;

        let add_bind = self.clip.add_bind_translation;
        for i in 0..self.skeleton.child_bones.len() {
            let bone = &self.skeleton.child_bones[i];
            let mut cur = AnimMat::default();
            let animated = self.animated(i);
            if let Some(ab) = animated.map(|ab| &data.bones[ab]) {
                let a = fi.min(ab.rotations.len() - 1);
                let b = lerp_to.min(ab.rotations.len() - 1);
                cur.quat = AnimMath::slerp(ab.rotations[a], ab.rotations[b], frac);
                cur.trans = AnimMath::lerp3(ab.translations[a], ab.translations[b], frac);
                self.extra_out[i] = match &self.extra[i] {
                    Some(ex) => AnimMath::lerp4(ex[a], ex[b], frac),
                    None => Vec4::ZERO,
                };
            } else {
                cur.quat = bone.rotation;
                cur.trans = Vec3::ZERO;
                self.extra_out[i] = Vec4::ZERO;
            }
            cur.trans_weight = 2.0;

            let parent = match usize::try_from(bone.parent).ok().and_then(|p| self.world.get(p)) {
                Some(p) => *p,
                None => root,
            };
            cur.quat = AnimMath::multiply_parent(parent.quat, cur.quat);
            let q = cur.quat;
            let len_sq = ((q.x * q.x + q.y * q.y) + q.z * q.z) + q.w * q.w;
            if len_sq <= 0.001 {
                cur.quat.w = 1.0;
                cur.trans_weight = 2.0;
            } else {
                cur.trans_weight = 2.0 / len_sq;
            }
            if add_bind || animated.is_none() {
                cur.trans = Vec3::new(bone.translation.x + cur.trans.x, bone.translation.y + cur.trans.y, bone.translation.z + cur.trans.z);
            }
            let m = AnimMath::to_axis(&parent);
            let (x, y, z) = (cur.trans.x, cur.trans.y, cur.trans.z);
            cur.trans = Vec3::new(
                ((x * m.m00 + y * m.m10) + z * m.m20) + parent.trans.x,
                ((x * m.m01 + y * m.m11) + z * m.m21) + parent.trans.y,
                ((x * m.m02 + y * m.m12) + z * m.m22) + parent.trans.z,
            );
            self.world[i] = cur;
        }
        self.root = root;
    }
}
