//! The xmesh v39 cache (C# `XMeshData`): bones, surfaces with their vertices and four triangle orders, the bind pose.

use std::path::Path;

use super::error::{PayloadReader, Result};
use super::math::{Mat4, Quat, Vec2, Vec3};
use super::reader::ByteReader;

/// A bone of an xmesh cache (160 bytes on disk).
#[derive(Clone, Debug, PartialEq)]
pub struct XMeshBone {
    /// Bone name (`tag_origin`, `j_mainroot`).
    pub name: String,
    /// Parent index (-1 = root; for local bones -1 = child of the root).
    pub parent: i32,
    /// Quaternion; model space for `XMeshData::bones`, parent-relative for `local_bones`.
    pub rotation: Quat,
    /// Translation in the same space.
    pub translation: Vec3,
}

impl XMeshBone {
    pub fn new(name: &str, parent: i32, rotation: Quat, translation: Vec3) -> XMeshBone {
        XMeshBone { name: name.to_string(), parent, rotation, translation }
    }
}

/// Model-space bind pose of a bone (CoD `DObjAnimMat`, 32 bytes).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct XMeshBaseMat {
    /// Quaternion, not necessarily normalised.
    pub rotation: Quat,
    pub translation: Vec3,
    /// `2 / dot(q, q)` (about 2).
    pub trans_weight: f32,
}

impl XMeshBaseMat {
    pub fn new(rotation: Quat, translation: Vec3, trans_weight: f32) -> XMeshBaseMat {
        XMeshBaseMat { rotation, translation, trans_weight }
    }

    /// The bind-pose bone-to-model transform (row-vector convention, translation in row 3).
    pub fn to_matrix(&self) -> Mat4 {
        Mat4::from_quat(self.rotation.normalize()).with_translation(self.translation)
    }
}

/// Per-bone bounds (28 bytes; inferred meaning).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct XMeshBoneBounds {
    pub min: Vec3,
    pub max: Vec3,
    pub bone_index: u32,
}

/// A converted CPU vertex (104 bytes, the xmesh cache layout).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct XMeshVertex {
    pub source_index: u32,
    pub rigid_bone: i32,
    pub position: Vec3,
    pub normal: Vec3,
    pub color: [u8; 4],
    pub tex_coord: Vec2,
    pub tangent: Vec3,
    pub bitangent: Vec3,
    pub flag: u32,
    pub bones: [u32; 4],
    pub weights: [f32; 4],
}

impl XMeshVertex {
    /// Bytes per vertex in the cache.
    pub const SIZE: usize = 104;
}

/// A triangle of an xmesh surface: three vertex indices plus its rigid bone (0xFFFFFFFF when mixed).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct XMeshTriangle {
    pub i0: u32,
    pub i1: u32,
    pub i2: u32,
    pub bone: u32,
}

/// One surface (one material) of an xmesh.
#[derive(Clone, Debug)]
pub struct XMeshSurface {
    /// Material asset name (`mtl_barrel_rust_01_tan`).
    pub material: String,
    /// Bone index when every vertex is bound to one bone, else -1.
    pub rigid_bone: i32,
    /// 0 rigid / 1 weighted (inferred).
    pub is_skinned: u32,
    pub bounds_min: Vec3,
    pub bounds_max: Vec3,
    pub radius: f32,
    pub header_unknown0: u32,
    pub vertices: Vec<XMeshVertex>,
    /// Triangles in authored order.
    pub triangles: Vec<XMeshTriangle>,
    /// The same triangle set in three other orders (per-axis depth sorts, inferred).
    pub sorted_triangles: [Vec<XMeshTriangle>; 3],
    /// Unique edges as (vA, vB) pairs, flattened.
    pub edges: Vec<u32>,
}

/// A parsed xmesh v39 cache file (the converted CPU mesh; positions already scaled).
#[derive(Clone, Debug)]
pub struct XMeshData {
    pub bones: Vec<XMeshBone>,
    pub surfaces: Vec<XMeshSurface>,
    /// Bones minus the root, parent-relative.
    pub local_bones: Vec<XMeshBone>,
    /// Model-space bind pose per bone (same count as `bones`).
    pub base_mats: Vec<XMeshBaseMat>,
    pub unknown120: f32,
    pub unknown124: u32,
    pub bone_bounds: Vec<XMeshBoneBounds>,
    pub cache_path: String,
}

impl XMeshData {
    pub fn total_vertices(&self) -> usize {
        self.surfaces.iter().map(|s| s.vertices.len()).sum()
    }

    pub fn total_triangles(&self) -> usize {
        self.surfaces.iter().map(|s| s.triangles.len()).sum()
    }

    /// Parses an xmesh v39 payload: bones, surfaces (168-byte header, 104-byte vertices, 4 triangle lists, edges),
    /// local bones, base mats, two unknown words, bone bounds.
    pub fn parse(data: &[u8], label: &str) -> Result<XMeshData> {
        let mut r = ByteReader::new(data, label);
        let bones = read_bones(&mut r)?;

        let surface_count = r.count(168)?;
        let mut surfaces = Vec::with_capacity(surface_count.min(1024));
        for _ in 0..surface_count {
            let header_unknown0 = r.u32()?;
            let material = r.fixed_string(128)?;
            let rigid_bone = r.i32()?;
            let is_skinned = r.u32()?;
            let bounds_min = r.vec3()?;
            let bounds_max = r.vec3()?;
            let radius = r.f32()?;

            let vcount = r.count(XMeshVertex::SIZE)?;
            let mut vertices = Vec::with_capacity(vcount);
            for _ in 0..vcount {
                vertices.push(read_vertex(&mut r)?);
            }
            let tcount = r.count(16 * 4)?;
            let triangles = read_triangles(&mut r, tcount)?;
            let sorted_triangles = [read_triangles(&mut r, tcount)?, read_triangles(&mut r, tcount)?, read_triangles(&mut r, tcount)?];
            let ecount = r.count(8)?;
            let mut edges = Vec::with_capacity(ecount * 2);
            for _ in 0..ecount * 2 {
                edges.push(r.u32()?);
            }
            surfaces.push(XMeshSurface {
                material,
                rigid_bone,
                is_skinned,
                bounds_min,
                bounds_max,
                radius,
                header_unknown0,
                vertices,
                triangles,
                sorted_triangles,
                edges,
            });
        }

        let local_bones = read_bones(&mut r)?;
        let base_count = r.count(32)?;
        let mut base_mats = Vec::with_capacity(base_count);
        for _ in 0..base_count {
            let q = r.quat()?;
            let t = r.vec3()?;
            base_mats.push(XMeshBaseMat::new(q, t, r.f32()?));
        }
        let unknown120 = r.f32()?;
        let unknown124 = r.u32()?;
        let bounds_count = r.count(28)?;
        let mut bone_bounds = Vec::with_capacity(bounds_count);
        for _ in 0..bounds_count {
            let min = r.vec3()?;
            let max = r.vec3()?;
            bone_bounds.push(XMeshBoneBounds { min, max, bone_index: r.u32()? });
        }
        r.expect_end()?;

        Ok(XMeshData { bones, surfaces, local_bones, base_mats, unknown120, unknown124, bone_bounds, cache_path: label.to_string() })
    }

    /// Loads and parses an xmesh cache file.
    pub fn load(path: &Path, reader: &dyn PayloadReader) -> Result<XMeshData> {
        let payload = reader.read_payload(path)?;
        XMeshData::parse(&payload, &path.to_string_lossy())
    }
}

fn read_bones(r: &mut ByteReader<'_>) -> Result<Vec<XMeshBone>> {
    let n = r.count(160)?;
    let mut list = Vec::with_capacity(n);
    for _ in 0..n {
        let name = r.fixed_string(128)?;
        let parent = r.i32()?;
        let q = r.quat()?;
        let t = r.vec3()?;
        list.push(XMeshBone { name, parent, rotation: q, translation: t });
    }
    Ok(list)
}

fn read_vertex(r: &mut ByteReader<'_>) -> Result<XMeshVertex> {
    let source_index = r.u32()?;
    let rigid_bone = r.i32()?;
    let position = r.vec3()?;
    let normal = r.vec3()?;
    let c = r.u32()?.to_le_bytes();
    let tex_coord = Vec2::new(r.f32()?, r.f32()?);
    let tangent = r.vec3()?;
    let bitangent = r.vec3()?;
    let flag = r.u32()?;
    let mut bones = [0u32; 4];
    let mut weights = [0f32; 4];
    for k in 0..4 {
        bones[k] = r.u32()?;
        weights[k] = r.f32()?;
    }
    Ok(XMeshVertex { source_index, rigid_bone, position, normal, color: c, tex_coord, tangent, bitangent, flag, bones, weights })
}

fn read_triangles(r: &mut ByteReader<'_>, n: usize) -> Result<Vec<XMeshTriangle>> {
    let mut v = Vec::with_capacity(n);
    for _ in 0..n {
        v.push(XMeshTriangle { i0: r.u32()?, i1: r.u32()?, i2: r.u32()?, bone: r.u32()? });
    }
    Ok(v)
}
