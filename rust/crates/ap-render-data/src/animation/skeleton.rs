//! A model skeleton as APE's model instance holds it (C# `AnimSkeleton`; animation.md 3): every bone in xmesh order
//! (the order the vertices' blend indices and the b11 bone buffer use), the model-space bind pose (base mats) per bone,
//! and the parent-relative "child" bones: all bones minus the leading root bone(s) (`tag_origin`), whose parent index
//! is into the child list with -1 meaning "child of the root".

use std::sync::OnceLock;

use super::mat::{AnimMat, AnimMath, AnimMatrix43};
use crate::assets::gpu_mesh::GpuMesh;
use crate::assets::xmesh::{XMeshBaseMat, XMeshBone, XMeshBoneBounds, XMeshData};

#[derive(Debug)]
pub struct AnimSkeleton {
    /// Bone names in xmesh order.
    pub bone_names: Vec<String>,
    /// Model-space bind pose per bone (xmesh order).
    pub base_mats: Vec<XMeshBaseMat>,
    /// Parent-relative child bones (xmesh `localBones`): bone `root_count() + i` of the model.
    pub child_bones: Vec<XMeshBone>,
    /// Per-bone bind-space boxes (xmesh `boneBounds`; may be empty).
    pub bone_bounds: Vec<XMeshBoneBounds>,
    inverse_base_mats: OnceLock<Vec<AnimMatrix43>>,
}

impl AnimSkeleton {
    pub fn new(
        bone_names: Vec<String>,
        base_mats: Vec<XMeshBaseMat>,
        child_bones: Vec<XMeshBone>,
        bone_bounds: Vec<XMeshBoneBounds>,
    ) -> AnimSkeleton {
        AnimSkeleton { bone_names, base_mats, child_bones, bone_bounds, inverse_base_mats: OnceLock::new() }
    }

    /// Number of bones in the b11 buffer (= `bone_names.len()`).
    pub fn bone_count(&self) -> usize {
        self.bone_names.len()
    }

    /// Leading bones not in `child_bones` (1: `tag_origin`), driven by the root transform.
    pub fn root_count(&self) -> usize {
        self.bone_names.len().saturating_sub(self.child_bones.len())
    }

    /// True when the model has anything to animate (more than the root bone).
    pub fn is_animatable(&self) -> bool {
        !self.child_bones.is_empty() && self.root_count() >= 1
    }

    /// The skeleton of an xmesh cache (`None` when it has no child bones or the lists disagree).
    pub fn from_xmesh(mesh: &XMeshData) -> Option<AnimSkeleton> {
        Self::create(&mesh.bones, &mesh.local_bones, &mesh.base_mats, &mesh.bone_bounds)
    }

    /// The skeleton of a GPU mesh built from an xmesh cache (`None` when it has none).
    pub fn from_gpu_mesh(mesh: &GpuMesh) -> Option<AnimSkeleton> {
        Self::create(&mesh.bones, &mesh.local_bones, &mesh.base_mats, &mesh.bone_bounds)
    }

    fn create(
        bones: &[XMeshBone],
        local: &[XMeshBone],
        base_mats: &[XMeshBaseMat],
        bone_bounds: &[XMeshBoneBounds],
    ) -> Option<AnimSkeleton> {
        if local.is_empty() || bones.len() <= local.len() || base_mats.len() != bones.len() {
            return None;
        }
        Some(AnimSkeleton::new(bones.iter().map(|b| b.name.clone()).collect(), base_mats.to_vec(), local.to_vec(), bone_bounds.to_vec()))
    }

    /// The bind pose of child bone `i` as a parent-relative `AnimMat`.
    pub fn bind_local(&self, i: usize) -> AnimMat {
        AnimMat::new(self.child_bones[i].rotation, self.child_bones[i].translation, 2.0)
    }

    /// `MatToInverseMatrix43` of every base mat, which skinning applies every frame; computed once.
    pub fn inverse_base_mats(&self) -> &[AnimMatrix43] {
        self.inverse_base_mats.get_or_init(|| {
            self.base_mats
                .iter()
                .map(|b| AnimMath::to_inverse_matrix(&AnimMat::new(b.rotation, b.translation, b.trans_weight)))
                .collect()
        })
    }
}

/// Floats per bone in the b11 layout (`float3x4 objMatrixT` + `float4 extra`).
pub struct AnimBoneLayout;

impl AnimBoneLayout {
    pub const FLOATS_PER_BONE: usize = 16;
    pub const MAX_BONES: usize = 1024;
}
