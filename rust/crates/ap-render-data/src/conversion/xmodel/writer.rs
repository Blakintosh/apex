//! Serialises a converted mesh as the xmesh v39 payload (C# `XMeshWriter`; APE's writer lambda 0x14067DD60,
//! AP-DATA-64).
//!
//! Bones: `u32 n` × 160 B (`char[128]`, `i32 parent`, quat xyzw, vec3). Surfaces: `u32 n` × a 168 B header (matIdx,
//! `char[128]` material, rigidBone, deformed, min, max, radius), `u32 vcount` × 104 B vertices, `u32 tcount` × 4 lists
//! of 16 B triangles, `u32 ecount` × 8 B edges. Then local bones (160 B each), `u32 n` × 32 B base matrices,
//! `f32 avgTriArea`, `u32 siege`, `u32 n` × 28 B bone bounds.

use super::mesh::{Surface, Tri, Vertex};
use super::process::LocalBones;
use super::source::Name;

/// The model-space bones of a converted mesh.
pub(crate) struct Bones {
    pub names: Vec<Name>,
    pub parents: Vec<i32>,
    pub quats: Vec<[f32; 4]>,
    pub trans: Vec<[f32; 3]>,
}

pub(crate) struct BuiltMesh {
    pub bones: Bones,
    pub surfaces: Vec<Surface>,
    pub local: LocalBones,
    pub avg_tri_area: f32,
    pub siege: bool,
    pub bone_bounds: Vec<super::process::BoneBounds>,
}

struct W(Vec<u8>);

impl W {
    fn u32(&mut self, v: u32) {
        self.0.extend_from_slice(&v.to_le_bytes());
    }
    fn i32(&mut self, v: i32) {
        self.0.extend_from_slice(&v.to_le_bytes());
    }
    fn f32s(&mut self, v: &[f32]) {
        for f in v {
            self.0.extend_from_slice(&f.to_le_bytes());
        }
    }
    fn bone(&mut self, name: &Name, parent: i32, q: &[f32; 4], t: &[f32; 3]) {
        self.0.extend_from_slice(name);
        self.i32(parent);
        self.f32s(q);
        self.f32s(t);
    }
    fn tris(&mut self, tris: &[Tri]) {
        for t in tris {
            for i in t {
                self.u32(*i);
            }
        }
    }
    fn vertex(&mut self, v: &Vertex) {
        self.u32(v.source);
        self.i32(v.rigid_bone);
        self.f32s(&v.pos);
        self.f32s(&v.normal);
        self.0.extend_from_slice(&v.color);
        self.f32s(&v.uv);
        self.f32s(&v.tangent);
        self.f32s(&v.bitangent);
        self.u32(v.flag);
        for k in 0..4 {
            self.u32(v.bones[k]);
            self.f32s(&[v.weights[k]]);
        }
    }
}

pub(crate) fn write(m: &BuiltMesh) -> Vec<u8> {
    const BONE: usize = 128 + 4 + 16 + 12;
    let mut size = 4 + BONE * m.bones.names.len() + 4;
    for s in &m.surfaces {
        size += 168 + 4 + 104 * s.verts.len() + 4 + 64 * s.tris.len() + 4 + 8 * s.edges.len();
    }
    size += 4 + BONE * m.local.names.len() + 4 + 32 * m.local.base_mats.len() + 4 + 4 + 4 + 28 * m.bone_bounds.len();
    let mut w = W(Vec::with_capacity(size));

    w.u32(m.bones.names.len() as u32);
    for i in 0..m.bones.names.len() {
        w.bone(&m.bones.names[i], m.bones.parents[i], &m.bones.quats[i], &m.bones.trans[i]);
    }
    w.u32(m.surfaces.len() as u32);
    for s in &m.surfaces {
        w.i32(s.material_index);
        w.0.extend_from_slice(&s.material);
        w.i32(s.rigid_bone);
        w.i32(s.deformed);
        w.f32s(&s.min);
        w.f32s(&s.max);
        w.f32s(&[s.radius]);
        w.u32(s.verts.len() as u32);
        for v in &s.verts {
            w.vertex(v);
        }
        w.u32(s.tris.len() as u32);
        w.tris(&s.tris);
        for sorted in &s.sorted {
            w.tris(sorted);
        }
        w.u32(s.edges.len() as u32);
        for e in &s.edges {
            w.0.extend_from_slice(&e.to_le_bytes());
        }
    }
    w.u32(m.local.names.len() as u32);
    for i in 0..m.local.names.len() {
        w.bone(&m.local.names[i], m.local.parents[i], &m.local.quats[i], &m.local.trans[i]);
    }
    w.u32(m.local.base_mats.len() as u32);
    for b in &m.local.base_mats {
        w.f32s(b);
    }
    w.f32s(&[m.avg_tri_area]);
    w.u32(u32::from(m.siege));
    w.u32(m.bone_bounds.len() as u32);
    for (mn, mx, bone) in &m.bone_bounds {
        w.f32s(mn);
        w.f32s(mx);
        w.u32(*bone);
    }
    w.0
}
