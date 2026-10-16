//! The mesh in the shape the renderer uploads (C# `GpuMesh`): 44-byte generic vertices and 16-bit indices, still plain
//! CPU data (no D3D here), plus the bone constant buffer's layout.

use super::Result;
use crate::io::DataError;
use super::math::{Mat4, Vec2, Vec3};
use super::xmesh::{XMeshBaseMat, XMeshBone, XMeshBoneBounds, XMeshData, XMeshTriangle, XMeshVertex};

/// The ToolsGfx `generic` vertex (vertex declaration 0), 44 bytes, stream 0 per-vertex (asset_caches.md 5.1). Packed
/// fields store their components in memory order x, y, z, w.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct GenericVertex {
    /// POSITION, R32G32B32_FLOAT @0.
    pub position: Vec3,
    /// COLOR, R8G8B8A8_UNORM @12 (RGBA bytes).
    pub color: u32,
    /// TEXCOORD0, R32G32_FLOAT @16.
    pub tex_coord: Vec2,
    /// NORMAL, R8G8B8A8_SNORM @24 (w = 0).
    pub normal: u32,
    /// TANGENT, R8G8B8A8_SNORM @28 (w = bitangent sign, +/-127).
    pub tangent: u32,
    /// BLENDINDICES, R16G16B16A16_UINT @32.
    pub bone_index: [u16; 4],
    /// BLENDWEIGHT, R8G8B8A8_UNORM @40; the four bytes sum to 255.
    pub bone_weights: u32,
}

impl GenericVertex {
    /// Byte size of one vertex (the VB stride).
    pub const STRIDE: usize = 44;

    /// The vertex as the 44 bytes the vertex buffer holds.
    pub fn write_to(&self, out: &mut Vec<u8>) {
        for f in [self.position.x, self.position.y, self.position.z] {
            out.extend_from_slice(&f.to_le_bytes());
        }
        out.extend_from_slice(&self.color.to_le_bytes());
        out.extend_from_slice(&self.tex_coord.x.to_le_bytes());
        out.extend_from_slice(&self.tex_coord.y.to_le_bytes());
        out.extend_from_slice(&self.normal.to_le_bytes());
        out.extend_from_slice(&self.tangent.to_le_bytes());
        for b in self.bone_index {
            out.extend_from_slice(&b.to_le_bytes());
        }
        out.extend_from_slice(&self.bone_weights.to_le_bytes());
    }
}

/// One element of the generic vertex declaration (numeric DXGI formats).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VertexElementDescription {
    pub semantic_name: &'static str,
    pub semantic_index: u32,
    pub dxgi_format: u32,
    pub input_slot: u32,
    pub aligned_byte_offset: u32,
    pub per_instance: bool,
}

/// A vertex shader's input (`ISGN`) as far as the declaration needs it. The shader reflection fills these in.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VertexInput {
    pub semantic_name: String,
    pub semantic_index: u32,
    /// Non-zero for system values (`SV_VertexID`).
    pub system_value: u32,
}

/// The `generic` vertex declaration table (`gVertDeclElems`). APE declares only the elements the vertex shader reads,
/// looked up from its input signature.
pub struct GenericVertexLayout;

impl GenericVertexLayout {
    /// Stream 1: per-instance `INSTANCEID` (R32_UINT, stride 4) indexing `gObjectInstanceData` (t30).
    pub const INSTANCE_STRIDE: u32 = 4;

    pub const ALL: [VertexElementDescription; 8] = [
        element("POSITION", 0, 6, 0, 0, false),
        element("COLOR", 0, 28, 0, 12, false),
        element("TEXCOORD", 0, 16, 0, 16, false),
        element("NORMAL", 0, 31, 0, 24, false),
        element("TANGENT", 0, 31, 0, 28, false),
        element("BLENDINDICES", 0, 12, 0, 32, false),
        element("BLENDWEIGHT", 0, 28, 0, 40, false),
        element("INSTANCEID", 0, 42, 1, 0, true),
    ];

    /// The elements a vertex shader reads, sorted by (slot, offset) as APE does.
    pub fn for_shader(inputs: &[VertexInput]) -> Result<Vec<VertexElementDescription>> {
        let mut list = Vec::new();
        for input in inputs {
            if input.system_value != 0 {
                continue; // SV_VertexID etc.
            }
            let e = Self::ALL
                .iter()
                .find(|x| x.semantic_name.eq_ignore_ascii_case(&input.semantic_name) && x.semantic_index == input.semantic_index)
                .ok_or_else(|| {
                    DataError::Invalid(format!(
                        "Vertex shader is trying to access '{}{}' which is not part of the vert decl 'generic'.",
                        input.semantic_name, input.semantic_index
                    ))
                })?;
            list.push(e.clone());
        }
        list.sort_by_key(|e| (e.input_slot, e.aligned_byte_offset));
        Ok(list)
    }
}

const fn element(
    semantic_name: &'static str,
    semantic_index: u32,
    dxgi_format: u32,
    input_slot: u32,
    aligned_byte_offset: u32,
    per_instance: bool,
) -> VertexElementDescription {
    VertexElementDescription { semantic_name, semantic_index, dxgi_format, input_slot, aligned_byte_offset, per_instance }
}

/// A GPU-ready surface: 44-byte vertices and 16-bit indices.
#[derive(Clone, Debug)]
pub struct GpuSurface {
    pub material: String,
    pub vertices: Vec<GenericVertex>,
    /// Seven concatenated triangle lists of `triangle_count * 3` indices each: authored order, then sorted order k and
    /// its reverse for k = 0..2. Draw list 0 for opaque surfaces.
    pub indices: Vec<u16>,
    pub triangle_count: usize,
    pub rigid_bone: i32,
    pub bounds_min: Vec3,
    pub bounds_max: Vec3,
}

impl GpuSurface {
    /// Index count of one list (`3 * triangle_count`).
    pub fn indices_per_list(&self) -> usize {
        self.triangle_count * 3
    }

    /// First index of list `list` (0..6).
    pub fn list_start(&self, list: usize) -> usize {
        list * self.indices_per_list()
    }

    /// The vertices as raw bytes (for buffer upload).
    pub fn vertex_bytes(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(self.vertices.len() * GenericVertex::STRIDE);
        for v in &self.vertices {
            v.write_to(&mut out);
        }
        out
    }

    /// The indices as raw bytes (`DXGI_FORMAT_R16_UINT`).
    pub fn index_bytes(&self) -> Vec<u8> {
        self.indices.iter().flat_map(|i| i.to_le_bytes()).collect()
    }
}

/// A GPU-ready mesh: surfaces plus the skeleton.
#[derive(Clone, Debug)]
pub struct GpuMesh {
    pub surfaces: Vec<GpuSurface>,
    pub bones: Vec<XMeshBone>,
    /// Model-space bind pose per bone (bone-to-model matrices).
    pub bind_pose: Vec<Mat4>,
    /// The xmesh's parent-relative bones (all bones minus the root); empty for meshes not from a cache.
    pub local_bones: Vec<XMeshBone>,
    /// The xmesh's model-space bind pose in `DObjAnimMat` form (quaternion, translation, transWeight).
    pub base_mats: Vec<XMeshBaseMat>,
    /// The xmesh's per-bone bind-space boxes (APE frames an animated model on them, posed).
    pub bone_bounds: Vec<XMeshBoneBounds>,
    pub bounds_min: Vec3,
    pub bounds_max: Vec3,
}

impl GpuMesh {
    pub fn has_bones(&self) -> bool {
        self.bones.len() > 1
    }

    /// Builds the GPU form of an xmesh exactly as `ToolsGfx_XMesh_LoadOrConvert` does after reading the cache
    /// (asset_caches.md 6.2): positions, colours and uvs copied, normal and tangent packed to SNORM8 (tangent.w = bitangent
    /// sign), weights quantised to UNORM8 summing to 255, and the u16 index buffer with 7 triangle lists.
    pub fn from_xmesh(mesh: &XMeshData) -> Result<GpuMesh> {
        let mut surfaces = Vec::with_capacity(mesh.surfaces.len());
        let mut bmin = Vec3::splat(f32::MAX);
        let mut bmax = Vec3::splat(f32::MIN);
        for s in &mesh.surfaces {
            if s.vertices.len() > 65534 {
                return Err(DataError::Invalid(format!(
                    "Surface '{}' has {} vertices; 16-bit indices allow 65534.",
                    s.material,
                    s.vertices.len()
                )));
            }
            let mut vertices = Vec::with_capacity(s.vertices.len());
            for v in &s.vertices {
                vertices.push(pack_vertex(v));
                bmin = bmin.min(v.position);
                bmax = bmax.max(v.position);
            }

            let n = s.triangles.len();
            let mut indices: Vec<u16> = Vec::with_capacity(n * 3 * 7);
            append(&mut indices, &s.triangles, false);
            for k in 0..3 {
                append(&mut indices, &s.sorted_triangles[k], false);
                append(&mut indices, &s.sorted_triangles[k], true);
            }
            surfaces.push(GpuSurface {
                material: s.material.clone(),
                vertices,
                indices,
                triangle_count: n,
                rigid_bone: s.rigid_bone,
                bounds_min: s.bounds_min,
                bounds_max: s.bounds_max,
            });
        }
        if surfaces.is_empty() {
            bmin = Vec3::ZERO;
            bmax = Vec3::ZERO;
        }
        Ok(GpuMesh {
            surfaces,
            bones: mesh.bones.clone(),
            bind_pose: mesh.base_mats.iter().map(XMeshBaseMat::to_matrix).collect(),
            local_bones: mesh.local_bones.clone(),
            base_mats: mesh.base_mats.clone(),
            bone_bounds: mesh.bone_bounds.clone(),
            bounds_min: bmin,
            bounds_max: bmax,
        })
    }
}

fn append(indices: &mut Vec<u16>, tris: &[XMeshTriangle], reversed: bool) {
    for t in 0..tris.len() {
        let tri = tris[if reversed { tris.len() - 1 - t } else { t }];
        indices.push(tri.i0 as u16);
        indices.push(tri.i1 as u16);
        indices.push(tri.i2 as u16);
    }
}

/// Packs one cache vertex into the generic layout.
pub fn pack_vertex(v: &XMeshVertex) -> GenericVertex {
    let sign = v.normal.cross(v.tangent).dot(v.bitangent) >= 0.0;
    GenericVertex {
        position: v.position,
        color: u32::from_le_bytes(v.color),
        tex_coord: v.tex_coord,
        normal: pack4(snorm8(v.normal.x), snorm8(v.normal.y), snorm8(v.normal.z), 0),
        tangent: pack4(snorm8(v.tangent.x), snorm8(v.tangent.y), snorm8(v.tangent.z), if sign { 127 } else { -127 }),
        bone_index: [v.bones[0] as u16, v.bones[1] as u16, v.bones[2] as u16, v.bones[3] as u16],
        bone_weights: pack_weights(v.weights[0], v.weights[1], v.weights[2], v.weights[3]),
    }
}

/// `Gfx_PackNormalSnorm8` rounding: half away from zero.
pub fn snorm8(x: f32) -> i8 {
    if x < 0.0 { (-((0.5 - x * 127.0) as i32)) as i8 } else { ((x * 127.0 + 0.5) as i32) as i8 }
}

fn pack4(x: i8, y: i8, z: i8, w: i8) -> u32 {
    u32::from_le_bytes([x as u8, y as u8, z as u8, w as u8])
}

/// `Gfx_PackBlendIndicesWeights`: round each to UNORM8, then force the sum to 255 via the first byte.
pub fn pack_weights(w0: f32, w1: f32, w2: f32, w3: f32) -> u32 {
    let mut a = (w0 * 255.0 + 0.5) as i32;
    let b = (w1 * 255.0 + 0.5) as i32;
    let c = (w2 * 255.0 + 0.5) as i32;
    let d = (w3 * 255.0 + 0.5) as i32;
    a += 255 - (a + b + c + d);
    u32::from_le_bytes([a as u8, b as u8, c as u8, d as u8])
}

/// Layout helpers for `CodeObjectBonesConstBuffer` (b11): 1024 x { row_major float3x4 objMatrixT; float4 extra; } = 64
/// KiB. The VS computes `mul(M, float4(pos, 1))` with `M = sum(w_i * objMatrixT[idx_i])`.
pub struct BoneBuffer;

impl BoneBuffer {
    pub const MAX_BONES: usize = 1024;
    pub const BYTES_PER_BONE: usize = 64;
    pub const SIZE_IN_BYTES: usize = Self::MAX_BONES * Self::BYTES_PER_BONE;

    /// Packs skinning matrices (row-vector: `vertex' = vertex * M`, i.e. `inverse(bindPose) * animatedPose`) into the b11
    /// layout. Row r of the float3x4 is column r of M (`M1r, M2r, M3r, M4r`); `extra` is zero. Unused bones stay zero.
    pub fn pack(skin: &[Mat4]) -> Result<Vec<f32>> {
        if skin.len() > Self::MAX_BONES {
            return Err(DataError::Invalid(format!("At most {} bones fit the bone constant buffer.", Self::MAX_BONES)));
        }
        let mut f = vec![0.0f32; Self::MAX_BONES * 16];
        for (i, m) in skin.iter().enumerate() {
            let o = i * 16;
            for c in 0..3 {
                for r in 0..4 {
                    f[o + c * 4 + r] = m.m[r][c];
                }
            }
        }
        Ok(f)
    }

    /// Identity skinning for `bone_count` bones (renders the bind pose).
    pub fn identity(bone_count: usize) -> Vec<f32> {
        let ids = vec![Mat4::IDENTITY; bone_count.min(Self::MAX_BONES)];
        // At most MAX_BONES matrices, so packing cannot fail.
        Self::pack(&ids).unwrap_or_default()
    }

    /// Skinning matrices `inverse(bind) * pose` for model-space poses (row-vector convention). A bind matrix that does
    /// not invert gives the zero matrix, as `Matrix4x4.Invert` leaves its out value.
    pub fn skinning_matrices(bind_pose: &[Mat4], model_space_pose: &[Mat4]) -> Vec<Mat4> {
        bind_pose
            .iter()
            .zip(model_space_pose)
            .map(|(b, p)| {
                let inv = b.invert().unwrap_or(Mat4 { m: [[f32::NAN; 4]; 4] });
                inv.mul(p)
            })
            .collect()
    }
}
