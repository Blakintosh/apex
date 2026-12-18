//! Skinning a previewed model per frame (C# `PreviewPose`): the b11 bone buffer per LOD (xmesh bone order) at the
//! pose's normalised time. A LOD without bones draws its bind pose with `hasBones = 0`, as APE before an anim binds.
//!
//! [`ClipPose`] is APE's single-model anim preview; [`RigPose`] evaluates a clip once on a rig that merges several
//! models (hands, gun, attachments) and skins each from it by bone name.

use std::rc::Rc;
use std::sync::Arc;

use ap_render_data::animation::{AnimBoneLayout, AnimClip, AnimMath, AnimPose, AnimRig, AnimSkeleton};
use ap_render_data::assets::math::Vec3;

use super::gpu_model::LodBones;
use super::prepare::PreparedModel;
use crate::constants::{BONES_SIZE, M4};

/// Model-space lines (pairs of points) and joints drawn over the frame.
#[derive(Clone, Debug, Default)]
pub struct Overlay {
    pub segments: Vec<[f32; 3]>,
    pub joints: Vec<[f32; 3]>,
}

/// What the renderer asks a pose each frame. Member 0 is the model the pose was made for; 1.. its attached models.
pub trait PreviewPose {
    /// The model this pose skins: the renderer ignores the pose while it draws another one.
    fn model(&self) -> &Arc<PreparedModel>;

    /// Further models drawn with it on the same clock (a view gun and its attachments).
    fn attached(&self) -> &[Arc<PreparedModel>] {
        &[]
    }

    /// The bone buffer of `member`'s `lod` at the current time (`None` = bind pose).
    fn bones(&mut self, member: usize, lod: usize) -> Option<Rc<[u8]>>;

    /// The box the camera frames the posed model on (APE: the bone boxes at t = 0); `None` = the bind bounds.
    fn framing_bounds(&mut self) -> Option<(Vec3, Vec3)> {
        None
    }

    /// Joint lines over the frame at the current time.
    fn overlay(&mut self) -> Option<Overlay> {
        None
    }

    /// The transform a first-person camera looks from (rows X forward, Y left, Z up), at the current time.
    fn view_tag(&mut self) -> Option<M4> {
        None
    }

    /// Normalised clip time (APE's `clamp(time / duration)`).
    fn time(&self) -> f32;

    fn set_time(&mut self, t: f32);

    /// cb9 `siegeTime`: the clip's seconds.
    fn seconds(&self) -> f32;

    /// Called once per frame drawn, before anything else is asked, with the frame's time: a playing pose advances here
    /// (`crate::preview::playback`). True asks for another frame.
    fn tick(&mut self, _now: std::time::Duration) -> bool {
        false
    }

    /// Evaluate again at the same time: the clip changed underneath (a blend's weight, AP-PREV-61).
    fn refresh(&mut self) {}
}

/// `member` of a pose as [`LodBones`] for the model's selection.
pub struct MemberBones<'a> {
    pub pose: &'a mut dyn PreviewPose,
    pub member: usize,
}

impl LodBones for MemberBones<'_> {
    fn bones(&mut self, lod: usize) -> Option<Rc<[u8]>> {
        self.pose.bones(self.member, lod)
    }
}

fn to_bytes(floats: &[f32]) -> Rc<[u8]> {
    let mut bytes = Vec::with_capacity(BONES_SIZE);
    for f in floats {
        bytes.extend_from_slice(&f.to_le_bytes());
    }
    bytes.resize(BONES_SIZE, 0);
    bytes.into()
}

fn bone_matrix(pose: &dyn AnimPose, bone: usize) -> M4 {
    let sk = pose.skeleton();
    let w = if bone < sk.root_count() { pose.root() } else { pose.world()[bone - sk.root_count()] };
    let m = AnimMath::to_axis(&w);
    [[m.m00, m.m01, m.m02, 0.0], [m.m10, m.m11, m.m12, 0.0], [m.m20, m.m21, m.m22, 0.0], [w.trans.x, w.trans.y, w.trans.z, 1.0]]
}

/// The first-person tag of a skeleton: `tag_camera`, else `tag_view`.
pub fn find_view_tag(sk: &AnimSkeleton) -> Option<usize> {
    sk.bone_names.iter().position(|n| n.eq_ignore_ascii_case("tag_camera")).or_else(|| sk.bone_names.iter().position(|n| n.eq_ignore_ascii_case("tag_view")))
}

/// A line from every bone to its parent (joints under 0.001 in apart skipped) and a marker per joint.
pub fn joint_overlay(pose: &dyn AnimPose) -> Overlay {
    let sk = pose.skeleton();
    let roots = sk.root_count();
    let joints: Vec<[f32; 3]> = (0..sk.bone_count())
        .map(|b| {
            let t = if b < roots { pose.root().trans } else { pose.world()[b - roots].trans };
            [t.x, t.y, t.z]
        })
        .collect();
    let mut segments = Vec::new();
    for (j, bone) in sk.child_bones.iter().enumerate() {
        let a = joints[roots + j];
        let b = if bone.parent < 0 { joints[0] } else { joints[roots + bone.parent as usize] };
        let d = (a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2) + (a[2] - b[2]).powi(2);
        if d < 1e-6 {
            continue;
        }
        segments.push(b);
        segments.push(a);
    }
    Overlay { segments, joints }
}

/// A clip on every LOD of one model: one binding per LOD skeleton (bones by name), evaluated lazily per time.
pub struct ClipPose {
    model: Arc<PreparedModel>,
    poses: Vec<Option<Box<dyn AnimPose>>>,
    cache: Vec<Option<Rc<[u8]>>>,
    has_geometry: bool,
    time: f32,
    clip: Arc<dyn AnimClip>,
    framing: Option<Option<(Vec3, Vec3)>>,
}

impl ClipPose {
    pub fn new(model: Arc<PreparedModel>, clip: Arc<dyn AnimClip>) -> ClipPose {
        let poses: Vec<Option<Box<dyn AnimPose>>> = model
            .lods
            .iter()
            .map(|m| AnimSkeleton::from_gpu_mesh(m).filter(AnimSkeleton::is_animatable).map(|sk| clip.clone().bind(Arc::new(sk))))
            .collect();
        let has_geometry = model.lods.iter().any(|l| !l.surfaces.is_empty());
        ClipPose { cache: vec![None; poses.len()], model, poses, has_geometry, time: 0.0, clip, framing: None }
    }

    /// Model bones the clip drives on LOD 0.
    pub fn matched_bones(&self) -> usize {
        self.poses.first().and_then(Option::as_ref).map_or(0, |p| p.matched_bones())
    }

    pub fn is_animated(&self) -> bool {
        self.poses.iter().any(Option::is_some)
    }
}

impl PreviewPose for ClipPose {
    fn model(&self) -> &Arc<PreparedModel> {
        &self.model
    }

    fn bones(&mut self, member: usize, lod: usize) -> Option<Rc<[u8]>> {
        if member != 0 {
            return None;
        }
        if let Some(Some(b)) = self.cache.get(lod) {
            return Some(b.clone());
        }
        let pose = self.poses.get_mut(lod)?.as_mut()?;
        let mut floats = vec![0f32; AnimBoneLayout::MAX_BONES * AnimBoneLayout::FLOATS_PER_BONE];
        pose.evaluate(self.time, &mut floats);
        let b = to_bytes(&floats);
        self.cache[lod] = Some(b.clone());
        Some(b)
    }

    fn framing_bounds(&mut self) -> Option<(Vec3, Vec3)> {
        if self.framing.is_none() {
            let f = self.poses.first_mut().and_then(Option::as_mut).and_then(|p| p.posed_bone_bounds(0.0));
            self.framing = Some(f);
        }
        self.framing.flatten()
    }

    /// A model without surfaces (a bones-only skeleton) shows its joints instead.
    fn overlay(&mut self) -> Option<Overlay> {
        if self.has_geometry {
            return None;
        }
        let pose = self.poses.first_mut()?.as_mut()?;
        pose.evaluate_world(self.time);
        Some(joint_overlay(pose.as_ref()))
    }

    fn view_tag(&mut self) -> Option<M4> {
        let pose = self.poses.first_mut()?.as_mut()?;
        let tag = find_view_tag(pose.skeleton())?;
        pose.evaluate_world(self.time);
        Some(bone_matrix(pose.as_ref(), tag))
    }

    fn time(&self) -> f32 {
        self.time
    }

    fn set_time(&mut self, t: f32) {
        let t = t.clamp(0.0, 1.0);
        if t != self.time {
            self.time = t;
            self.cache.iter_mut().for_each(|c| *c = None);
        }
    }

    fn seconds(&self) -> f32 {
        self.time * self.clip.duration()
    }
}

/// One model of a rig: its LOD skeletons mapped onto the rig.
/// A member LOD's skeleton and its bones' rig indices.
type MappedSkeleton = (Arc<AnimSkeleton>, Vec<Option<usize>>);

struct Member {
    skeletons: Vec<Option<MappedSkeleton>>,
    cache: Vec<Option<Rc<[u8]>>>,
}

/// A clip driving several models as one: evaluated once per time on the merged skeleton.
pub struct RigPose {
    model: Arc<PreparedModel>,
    attached: Vec<Arc<PreparedModel>>,
    rig: AnimRig,
    pose: Box<dyn AnimPose>,
    members: Vec<Member>,
    view_tag: Option<usize>,
    has_geometry: bool,
    /// Draw the rig's joints over the frame (always when nothing has geometry).
    pub show_joints: bool,
    time: f32,
    evaluated: bool,
    clip: Arc<dyn AnimClip>,
    framing: Option<Option<(Vec3, Vec3)>>,
}

impl RigPose {
    pub fn new(model: Arc<PreparedModel>, attached: Vec<Arc<PreparedModel>>, rig: AnimRig, clip: Arc<dyn AnimClip>) -> RigPose {
        let pose = clip.clone().bind(rig.skeleton().clone());
        let member = |m: &PreparedModel| Member {
            skeletons: m
                .lods
                .iter()
                .map(|l| {
                    let sk = AnimSkeleton::from_gpu_mesh(l)?;
                    let map = rig.map(&sk);
                    map.iter().any(Option::is_some).then(|| (Arc::new(sk), map))
                })
                .collect(),
            cache: vec![None; m.lods.len()],
        };
        let members = std::iter::once(&model).chain(&attached).map(|m| member(m)).collect();
        let view_tag = find_view_tag(rig.skeleton());
        let has_geometry = std::iter::once(&model).chain(&attached).any(|m| m.lods.iter().any(|l| !l.surfaces.is_empty()));
        RigPose { model, attached, rig, pose, members, view_tag, has_geometry, show_joints: false, time: 0.0, evaluated: false, clip, framing: None }
    }

    pub fn rig(&self) -> &AnimRig {
        &self.rig
    }

    pub fn matched_bones(&self) -> usize {
        self.pose.matched_bones()
    }

    fn evaluated(&mut self) -> &dyn AnimPose {
        if !self.evaluated {
            self.pose.evaluate_world(self.time);
            self.evaluated = true;
        }
        self.pose.as_ref()
    }

    /// APE's rule on the whole composition: every model's posed bone boxes at t = 0; the joints (padded) when no model
    /// has bone boxes.
    fn compute_framing(&mut self) -> Option<(Vec3, Vec3)> {
        self.pose.evaluate_world(0.0);
        let mut min = Vec3::splat(f32::MAX);
        let mut max = Vec3::splat(f32::MIN);
        let mut bones = vec![0f32; AnimBoneLayout::MAX_BONES * AnimBoneLayout::FLOATS_PER_BONE];
        for m in &self.members {
            let Some(Some((sk, map))) = m.skeletons.first() else { continue };
            if sk.bone_bounds.is_empty() {
                continue;
            }
            self.rig.write_skin(self.pose.as_ref(), sk, map, &mut bones);
            for b in &sk.bone_bounds {
                let o = (b.bone_index as usize).min(AnimBoneLayout::MAX_BONES - 1) * AnimBoneLayout::FLOATS_PER_BONE;
                for k in 0..8 {
                    let p = Vec3::new(if k & 1 != 0 { b.max.x } else { b.min.x }, if k & 2 != 0 { b.max.y } else { b.min.y }, if k & 4 != 0 { b.max.z } else { b.min.z });
                    let q = Vec3::new(
                        bones[o] * p.x + bones[o + 1] * p.y + bones[o + 2] * p.z + bones[o + 3],
                        bones[o + 4] * p.x + bones[o + 5] * p.y + bones[o + 6] * p.z + bones[o + 7],
                        bones[o + 8] * p.x + bones[o + 9] * p.y + bones[o + 10] * p.z + bones[o + 11],
                    );
                    min = min.min(q);
                    max = max.max(q);
                }
            }
        }
        if min.x > max.x {
            for b in 0..self.rig.skeleton().bone_count() {
                let t = self.rig.world_of(self.pose.as_ref(), Some(b)).trans;
                min = min.min(t);
                max = max.max(t);
            }
            if min.x > max.x {
                self.evaluated = false;
                return None;
            }
            let pad = Vec3::splat(((max - min).length() * 0.05).max(1.0));
            min = min - pad;
            max = max + pad;
        }
        self.evaluated = false;
        Some((min, max))
    }
}

impl PreviewPose for RigPose {
    fn model(&self) -> &Arc<PreparedModel> {
        &self.model
    }

    fn attached(&self) -> &[Arc<PreparedModel>] {
        &self.attached
    }

    fn bones(&mut self, member: usize, lod: usize) -> Option<Rc<[u8]>> {
        if let Some(Some(b)) = self.members.get(member)?.cache.get(lod) {
            return Some(b.clone());
        }
        let (sk, map) = self.members.get(member)?.skeletons.get(lod)?.clone()?;
        let mut floats = vec![0f32; AnimBoneLayout::MAX_BONES * AnimBoneLayout::FLOATS_PER_BONE];
        self.evaluated();
        self.rig.write_skin(self.pose.as_ref(), &sk, &map, &mut floats);
        let b = to_bytes(&floats);
        self.members[member].cache[lod] = Some(b.clone());
        Some(b)
    }

    fn framing_bounds(&mut self) -> Option<(Vec3, Vec3)> {
        if self.framing.is_none() {
            let f = self.compute_framing();
            self.framing = Some(f);
        }
        self.framing.flatten()
    }

    fn overlay(&mut self) -> Option<Overlay> {
        if !self.show_joints && self.has_geometry {
            return None;
        }
        Some(joint_overlay(self.evaluated()))
    }

    fn view_tag(&mut self) -> Option<M4> {
        let tag = self.view_tag?;
        Some(bone_matrix(self.evaluated(), tag))
    }

    fn time(&self) -> f32 {
        self.time
    }

    fn refresh(&mut self) {
        self.evaluated = false;
        for m in &mut self.members {
            m.cache.iter_mut().for_each(|c| *c = None);
        }
    }

    fn set_time(&mut self, t: f32) {
        let t = t.clamp(0.0, 1.0);
        if t != self.time {
            self.time = t;
            self.evaluated = false;
            for m in &mut self.members {
                m.cache.iter_mut().for_each(|c| *c = None);
            }
        }
    }

    fn seconds(&self) -> f32 {
        self.time * self.clip.duration()
    }
}
