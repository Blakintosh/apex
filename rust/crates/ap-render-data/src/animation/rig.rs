//! Several models animated as one (C# `AnimRig`), the way the game's DObj composes a viewmodel (hands + view gun +
//! attachments): one merged skeleton in which bones of the same name are shared, driven once by a clip, and every member
//! model skinned from it by bone name. The merged skeleton starts as `primary` (the skeleton the anim was exported
//! against) and takes, in member order, each bone it does not have yet: under its parent of the same name, or, for a
//! member root that is not shared, under the member's `parent_tag` with an identity offset. Bones without anim data then
//! follow their parent with their own bind offset, so a gun's bolt or mag moves only if the anim has it.

use std::collections::HashMap;
use std::sync::Arc;

use ap_gdt::parse::fold_key;

use super::clip::{AnimPose, write_skin};
use super::mat::{AnimMat, AnimMath};
use super::skeleton::AnimSkeleton;
use crate::assets::math::{Quat, Vec3};
use crate::assets::xmesh::{XMeshBaseMat, XMeshBone};

/// A model joining an `AnimRig`: its skeleton and, for root bones the rig does not have, the rig bone they hang from
/// (e.g. a view gun's `tag_weapon` under the hands' `tag_weapon_right`).
#[derive(Clone, Debug)]
pub struct AnimRigMember {
    pub skeleton: Arc<AnimSkeleton>,
    pub parent_tag: Option<String>,
}

#[derive(Clone)]
pub struct AnimRig {
    skeleton: Arc<AnimSkeleton>,
    index: HashMap<String, usize>,
    added_bones: usize,
}

impl AnimRig {
    /// The merged skeleton (bind the clip to it).
    pub fn skeleton(&self) -> &Arc<AnimSkeleton> {
        &self.skeleton
    }

    /// Bones the members brought in beyond the primary skeleton.
    pub fn added_bones(&self) -> usize {
        self.added_bones
    }

    /// Index of a bone in the merged skeleton (case-insensitive).
    pub fn index_of(&self, name: &str) -> Option<usize> {
        self.index.get(fold_key(name).as_ref()).copied()
    }

    pub fn build(primary: &AnimSkeleton, members: &[AnimRigMember]) -> AnimRig {
        let mut names = primary.bone_names.clone();
        let mut base_mats = primary.base_mats.clone();
        let mut children = primary.child_bones.clone();
        let roots = primary.root_count();
        let mut index: HashMap<String, usize> = HashMap::new();
        for (i, n) in names.iter().enumerate() {
            index.entry(fold_key(n).into_owned()).or_insert(i);
        }
        let mut added = 0;

        for member in members {
            let sk = &member.skeleton;
            for b in 0..sk.bone_count() {
                let name = &sk.bone_names[b];
                if index.contains_key(fold_key(name).as_ref()) {
                    continue;
                }
                let (parent, rot, trans);
                if b < sk.root_count() {
                    // An unshared root hangs from the attach tag (or the rig root) with no offset.
                    parent = member.parent_tag.as_deref().and_then(|t| index.get(fold_key(t).as_ref()).copied()).unwrap_or(0);
                    rot = Quat::IDENTITY;
                    trans = Vec3::ZERO;
                } else {
                    let local = &sk.child_bones[b - sk.root_count()];
                    let parent_name = match usize::try_from(local.parent) {
                        Ok(p) => &sk.bone_names[sk.root_count() + p],
                        Err(_) => &sk.bone_names[0],
                    };
                    parent = index.get(fold_key(parent_name).as_ref()).copied().unwrap_or(0);
                    rot = local.rotation;
                    trans = local.translation;
                }
                let pb = base_mats[parent];
                let bm = Self::compose(&AnimMat::new(rot, trans, 2.0), &AnimMat::new(pb.rotation, pb.translation, pb.trans_weight));
                index.insert(fold_key(name).into_owned(), names.len());
                names.push(name.clone());
                base_mats.push(XMeshBaseMat::new(bm.quat, bm.trans, bm.trans_weight));
                children.push(XMeshBone::new(name, if parent < roots { -1 } else { (parent - roots) as i32 }, rot, trans));
                added += 1;
            }
        }

        let skeleton = AnimSkeleton::new(names, base_mats, children, primary.bone_bounds.clone());
        AnimRig { skeleton: Arc::new(skeleton), index, added_bones: added }
    }

    /// Per bone of `sk`, its bone in the merged skeleton (every bone of a member is there).
    pub fn map(&self, sk: &AnimSkeleton) -> Vec<Option<usize>> {
        sk.bone_names.iter().map(|n| self.index_of(n)).collect()
    }

    /// How far `member`'s bind joints sit from the joints of the same name in `reference` (e.g. the anim's skeleton), both
    /// measured in their own frame of the member's root bone: the largest distance and its bone, or `None` when the
    /// reference lacks the member's root or shares no other bone with it. A member built on another rig (a gun from
    /// another game with the same joint names in other places) is far off: the rig would move each of its parts to the
    /// reference's joint and pull the model apart.
    pub fn bind_mismatch(reference: &AnimSkeleton, member: &AnimSkeleton) -> Option<(f32, String)> {
        if member.bone_count() == 0 {
            return None;
        }
        let mut names: HashMap<String, usize> = HashMap::new();
        for (i, n) in reference.bone_names.iter().enumerate() {
            names.entry(fold_key(n).into_owned()).or_insert(i);
        }
        let ref_root = *names.get(fold_key(&member.bone_names[0]).as_ref())?;
        let mut worst: Option<(f32, String)> = None;
        for b in 1..member.bone_count() {
            let Some(&r) = names.get(fold_key(&member.bone_names[b]).as_ref()) else { continue };
            let d = (root_local(&member.base_mats, 0, b) - root_local(&reference.base_mats, ref_root, r)).length();
            if worst.as_ref().is_none_or(|w| d > w.0) {
                worst = Some((d, member.bone_names[b].clone()));
            }
        }
        worst
    }

    /// Compare viewhands by the offsets along shared joint chains. Different exports can place the
    /// torso, shoulders and attachment tags in different rest poses while the arms and fingers match.
    /// A tag or a chain anchored directly to one gives no evidence of hand compatibility.
    pub fn viewhands_mismatch(reference: &AnimSkeleton, hands: &AnimSkeleton) -> Option<(f32, String)> {
        fn joints(sk: &AnimSkeleton) -> impl Iterator<Item = ((String, String), &XMeshBone)> {
            sk.child_bones.iter().filter_map(|bone| {
                let parent = sk.child_bones.get(usize::try_from(bone.parent).ok()?)?;
                let name = fold_key(&bone.name);
                let parent_name = fold_key(&parent.name);
                if name.starts_with("TAG_") || parent_name.starts_with("TAG_") {
                    return None;
                }
                Some(((parent_name.into_owned(), name.into_owned()), bone))
            })
        }
        let offsets: HashMap<_, _> = joints(reference).collect();
        joints(hands)
            .filter_map(|(key, bone)| Some(((bone.translation - offsets.get(&key)?.translation).length(), &bone.name)))
            .max_by(|a, b| a.0.total_cmp(&b.0))
            .map(|(distance, name)| (distance, name.clone()))
    }

    /// Model-space transform of rig bone `bone` in an evaluated pose of the merged skeleton: the root for a missing bone
    /// or one of the leading root bones.
    pub fn world_of(&self, pose: &dyn AnimPose, bone: Option<usize>) -> AnimMat {
        match bone {
            Some(b) if b >= self.skeleton.root_count() => pose.world()[b - self.skeleton.root_count()],
            _ => pose.root(),
        }
    }

    /// The b11 bone buffer of member skeleton `sk` (`map` from `map`) for an evaluated pose of the rig: each bone takes
    /// the rig transform of its name, skinned against its own bind.
    pub fn write_skin(&self, pose: &dyn AnimPose, sk: &AnimSkeleton, map: &[Option<usize>], bones: &mut [f32]) {
        let roots = sk.root_count();
        let world: Vec<AnimMat> = (0..sk.child_bones.len()).map(|j| self.world_of(pose, map[roots + j])).collect();
        let root = self.world_of(pose, map[0]);
        write_skin(sk, &root, &world, &[], bones);
    }

    /// `child` then `parent` (row vectors), as the evaluation concatenates.
    pub fn compose(child: &AnimMat, parent: &AnimMat) -> AnimMat {
        let q = AnimMath::multiply_parent(parent.quat, child.quat);
        let len_sq = ((q.x * q.x + q.y * q.y) + q.z * q.z) + q.w * q.w;
        let m = AnimMath::to_axis(parent);
        let t = child.trans;
        AnimMat::new(
            q,
            Vec3::new(
                ((t.x * m.m00 + t.y * m.m10) + t.z * m.m20) + parent.trans.x,
                ((t.x * m.m01 + t.y * m.m11) + t.z * m.m21) + parent.trans.y,
                ((t.x * m.m02 + t.y * m.m12) + t.z * m.m22) + parent.trans.z,
            ),
            if len_sq > 0.001 { 2.0 / len_sq } else { 2.0 },
        )
    }
}

/// Bind position of bone `bone` in the frame of bone `root`.
fn root_local(base_mats: &[XMeshBaseMat], root: usize, bone: usize) -> Vec3 {
    let r = &base_mats[root];
    let q = r.rotation.unit_or_identity();
    (base_mats[bone].translation - r.translation).transform(q.conjugate())
}
