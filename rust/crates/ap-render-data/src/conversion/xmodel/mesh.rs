//! Surface construction (C# `XMeshConverter`, first half of `XModel_ConvertMesh` 0x14067AE20 with 0x140679C70 and
//! 0x14067A7F0; AP-DATA-59, AP-DATA-60): faces bucketed per (material, object), welded into surfaces split by rigid
//! bone, then merged per material.

// The arithmetic is written as APE's code evaluates it (operand order, `x * -1.0`, `!(a > b)` for NaN), so these
// lints' rewrites stay out.
#![allow(clippy::assign_op_pattern, clippy::neg_multiply, clippy::neg_cmp_op_on_partial_ord, clippy::needless_range_loop)]

use std::collections::HashMap;

use super::math;
use super::source::{Name, SrcCorner, SrcFace, XModelSource, name_of, name128};
use crate::conversion::bin_tokens::latin1;
use crate::conversion::msvc_sort;
use crate::io::{DataError, DataResult};

/// A surface vertex (104 bytes in the cache).
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct Vertex {
    pub source: u32,
    pub rigid_bone: i32,
    pub pos: [f32; 3],
    pub normal: [f32; 3],
    pub color: [u8; 4],
    pub uv: [f32; 2],
    pub tangent: [f32; 3],
    pub bitangent: [f32; 3],
    pub flag: u32,
    pub bones: [u32; 4],
    pub weights: [f32; 4],
}

impl Vertex {
    pub fn color_u32(&self) -> u32 {
        u32::from_le_bytes(self.color)
    }
}

/// A triangle: three vertex indices and its rigid bone (0xFFFFFFFF when mixed); 16 bytes in the cache.
pub(crate) type Tri = [u32; 4];

/// APE's in-memory `XModelSurface` during conversion (its first 168 bytes are the cache header).
#[derive(Debug, Clone)]
pub(crate) struct Surface {
    pub material_index: i32,
    pub material: Name,
    pub rigid_bone: i32,
    pub deformed: i32,
    pub min: [f32; 3],
    pub max: [f32; 3],
    pub radius: f32,
    pub verts: Vec<Vertex>,
    pub tris: Vec<Tri>,
    pub sorted: [Vec<Tri>; 3],
    pub edges: Vec<u64>,
    /// Weld chains: the previous vertex made from the same source vertex, -1 for none.
    next: Vec<i32>,
    /// The newest vertex per source vertex, -1 for none, over the window of source vertices this surface has seen.
    head: Vec<i32>,
    head_base: usize,
}

impl Surface {
    pub fn new(material_index: i32, material: Name, rigid_bone: i32) -> Self {
        Surface {
            material_index,
            material,
            rigid_bone,
            deformed: i32::from(rigid_bone < 0),
            min: [f32::MAX; 3],
            max: [-f32::MAX; 3],
            radius: 0.0,
            verts: Vec::new(),
            tris: Vec::new(),
            sorted: Default::default(),
            edges: Vec::new(),
            next: Vec::new(),
            head: Vec::new(),
            head_base: 0,
        }
    }

    fn head_slot(&mut self, v: usize) -> &mut i32 {
        if v < self.head_base || v - self.head_base >= self.head.len() {
            self.grow_head(v);
        }
        let i = v - self.head_base;
        &mut self.head[i]
    }

    fn grow_head(&mut self, v: usize) {
        let slack = 64.max(self.head.len() / 2);
        let (mut lo, mut hi) = (v, v + 1 + slack);
        if !self.head.is_empty() {
            if v < self.head_base {
                lo = v.saturating_sub(slack);
                hi = self.head_base + self.head.len();
            } else {
                lo = self.head_base;
            }
        }
        let mut grown = vec![-1; hi - lo];
        if !self.head.is_empty() {
            let at = self.head_base - lo;
            grown[at..at + self.head.len()].copy_from_slice(&self.head);
        }
        self.head = grown;
        self.head_base = lo;
    }

    fn name(&self) -> String {
        latin1(name_of(&self.material))
    }
}

/// Builds every surface: per material, per object, then merged (0x14067AE20 first half).
pub(crate) fn build_surfaces(src: &mut XModelSource) -> DataResult<Vec<Surface>> {
    let mut surfaces = Vec::new();
    if src.materials.is_empty() {
        return Ok(surfaces);
    }
    // The exe scans every face per (material, object) pair; the pairs' faces are bucketed once, in face order.
    let mut buckets: HashMap<(i32, i32), Vec<usize>> = HashMap::new();
    for (f, face) in src.faces.iter().enumerate() {
        buckets.entry((face.object, face.material)).or_default().push(f);
    }
    for mat in 0..src.materials.len() as i32 {
        let start = surfaces.len();
        let mut obj = 0;
        // The object list grows while this runs (an overflowing object moves faces to a new one).
        while (obj as usize) < src.objects.len() {
            if let Some(faces) = buckets.get(&(obj, mat)).cloned() {
                add_object_material(src, &mut surfaces, &mut buckets, &faces, obj, mat)?;
            }
            obj += 1;
        }
        merge_surfaces(src, &mut surfaces, start)?;
    }
    Ok(surfaces)
}

fn add_object_material(
    src: &mut XModelSource,
    surfaces: &mut Vec<Surface>,
    buckets: &mut HashMap<(i32, i32), Vec<usize>>,
    faces: &[usize],
    obj: i32,
    mat: i32,
) -> DataResult<()> {
    let first_surface = surfaces.len();
    let material = src.materials[mat as usize];
    let mut temp = Surface::new(mat, material, 0);
    let mut load_indices = vec![0usize; faces.len()];
    let object_count = src.objects.len() as i32;
    let mut moved: Vec<usize> = Vec::new();
    for (i, &f) in faces.iter().enumerate() {
        if temp.verts.len() + 3 > 0xFFFE || temp.tris.len() + 1 > 0x8000 {
            // Overflow goes to a new object, which this material's object loop reaches later.
            src.faces[f].object = object_count;
            moved.push(f);
        } else {
            let face = src.faces[f];
            load_indices[i] = add_face(&mut temp, src, &face, face.tangent, face.bitangent)?;
        }
    }
    if !moved.is_empty() {
        let mut name = name_of(&src.objects[obj as usize]).to_vec();
        name.extend_from_slice(format!(":{object_count}").as_bytes());
        src.objects.push(name128(&name));
        let bucket = buckets.entry((object_count, mat)).or_default();
        let existed = !bucket.is_empty();
        bucket.extend(moved);
        if existed {
            bucket.sort_unstable();
        }
    }

    // A triangle whose vertices disagree on their rigid bone makes all three skinned; repeat to a fixpoint.
    loop {
        let mut changed = false;
        for t in &temp.tris {
            let [a, b, c] = [t[0] as usize, t[1] as usize, t[2] as usize];
            let ra = temp.verts[a].rigid_bone;
            if ra != temp.verts[b].rigid_bone || ra != temp.verts[c].rigid_bone {
                temp.verts[a].rigid_bone = -1;
                temp.verts[b].rigid_bone = -1;
                temp.verts[c].rigid_bone = -1;
                changed = true;
            }
        }
        if !changed {
            break;
        }
    }

    for (i, &f) in faces.iter().enumerate() {
        let face = src.faces[f];
        if face.object != obj {
            continue;
        }
        let rb = temp.verts[temp.tris[load_indices[i]][0] as usize].rigid_bone;
        let si = match surfaces[first_surface..].iter().position(|s| s.rigid_bone == rb) {
            Some(k) => first_surface + k,
            None => {
                surfaces.push(Surface::new(mat, material, rb));
                surfaces.len() - 1
            }
        };
        add_face(&mut surfaces[si], src, &face, face.tangent, face.bitangent)?;
    }

    for s in &surfaces[first_surface..] {
        let name = s.name();
        if s.verts.len() < 3 {
            return Err(DataError::Invalid(format!("Surface '{name}' doesn't have enough vertices.")));
        }
        if s.verts.len() > 0xFFFE {
            return Err(DataError::Invalid(format!(
                "Surface '{name}' has {} vertices, which exceeds the maximum allowed of 65534.",
                s.verts.len()
            )));
        }
        if 3 * s.tris.len() < 3 {
            return Err(DataError::Invalid(format!("Surface '{name}' doesn't have enough indices.")));
        }
        if 3 * s.tris.len() > 0x18000 {
            return Err(DataError::Invalid(format!(
                "Surface '{name}' has {} indices, which exceeds the maximum allowed of 98304.",
                3 * s.tris.len()
            )));
        }
    }
    Ok(())
}

/// Adds a face (0x140679AD0): three welded vertices, triangle bone -1. Returns the triangle's index.
fn add_face(s: &mut Surface, src: &XModelSource, face: &SrcFace, t: [f32; 3], b: [f32; 3]) -> DataResult<usize> {
    let ti = s.tris.len();
    let i0 = add_vertex(s, src, &face.c[0], t, b)?;
    let i1 = add_vertex(s, src, &face.c[1], t, b)?;
    let i2 = add_vertex(s, src, &face.c[2], t, b)?;
    s.tris.push([i0, i1, i2, u32::MAX]);
    Ok(ti)
}

/// Finds or makes the surface vertex for a face corner (0x140679470). Candidates are the vertices made from the same
/// source vertex, newest first; a match needs the exact UV, normal dot ≥ 0.996, the exact colour, non-negative
/// tangent and bitangent dots and the same rigid bone.
fn add_vertex(s: &mut Surface, src: &XModelSource, c: &SrcCorner, t: [f32; 3], b: [f32; 3]) -> DataResult<u32> {
    let sv = src.verts.get(c.vert as usize).ok_or_else(|| DataError::Invalid("vertex index out of range.".into()))?;
    let rigid = if sv.num_weights == 1 { sv.bones[0] as i32 } else { -1 };
    let mut k = *s.head_slot(c.vert as usize);
    while k >= 0 {
        let v = &s.verts[k as usize];
        let du = c.uv[0] - v.uv[0];
        let dv = c.uv[1] - v.uv[1];
        // Each test is `comiss; ja reject` in the exe: a NaN (e.g. from -inf UVs) never rejects. 0.996 and 0.01 are the
        // floats the exe stores as 0.99599999 and 0.0099999998.
        if !(dv * dv + du * du > 0.0)
            && !(0.996 > v.normal[1] * c.normal[1] + c.normal[0] * v.normal[0] + v.normal[2] * c.normal[2])
            && v.color_u32() == c.color
            && !(0.0 > v.tangent[1] * t[1] + v.tangent[0] * t[0] + v.tangent[2] * t[2])
            && !(0.0 > v.bitangent[1] * b[1] + v.bitangent[0] * b[0] + v.bitangent[2] * b[2])
            && v.rigid_bone == rigid
        {
            return Ok(k as u32);
        }
        k = s.next[k as usize];
    }

    let index = s.verts.len();
    let mut normal = c.normal;
    math::normalize(&mut normal);
    let mut nv = Vertex {
        source: c.vert,
        rigid_bone: rigid,
        pos: sv.pos,
        normal,
        color: c.color.to_le_bytes(),
        uv: c.uv,
        tangent: t,
        bitangent: b,
        flag: 1,
        ..Vertex::default()
    };
    let mut n = 0;
    let mut sum = 0.0f32;
    for i in 0..sv.num_weights {
        let w = sv.weights[i];
        if w >= 0.01 {
            nv.bones[n] = sv.bones[i];
            sum += w;
            nv.weights[n] = w;
            n += 1;
            if n == 4 {
                break;
            }
        }
    }
    for w in &mut nv.weights {
        *w /= sum;
    }
    let slot = s.head_slot(c.vert as usize);
    let previous = *slot;
    *slot = index as i32;
    s.verts.push(nv);
    s.next.push(previous);
    Ok(index as u32)
}

/// Per material: sort its surfaces by rigid bone (`std::sort`), then fold later surfaces into earlier ones where
/// [`try_merge`] allows (0x14067A7F0).
fn merge_surfaces(src: &XModelSource, surfaces: &mut Vec<Surface>, start: usize) -> DataResult<()> {
    if surfaces.len() - start < 2 {
        return Ok(());
    }
    let mut order: Vec<(i32, usize)> = surfaces[start..].iter().enumerate().map(|(i, s)| (s.rigid_bone, start + i)).collect();
    msvc_sort::sort(&mut order, |a, b| a.0 < b.0);
    let mut tail: Vec<Option<Surface>> = surfaces.drain(start..).map(Some).collect();
    for &(_, i) in &order {
        if let Some(s) = tail[i - start].take() {
            surfaces.push(s);
        }
    }
    let mut i = start;
    while i < surfaces.len() {
        let mut j = i + 1;
        while j < surfaces.len() {
            let (left, right) = surfaces.split_at_mut(j);
            if try_merge(src, &mut left[i], &mut right[0])? {
                surfaces.remove(j);
            } else {
                j += 1;
            }
        }
        i += 1;
    }
    Ok(())
}

/// Appends surface `b` to `a` when compatible (0x14067A430).
fn try_merge(src: &XModelSource, a: &mut Surface, b: &mut Surface) -> DataResult<bool> {
    if a.material_index != b.material_index {
        return Ok(false);
    }
    let (ta, tb) = (a.tris.len(), b.tris.len());
    if 3 * (ta + tb) > 0x18000 || b.verts.len() + a.verts.len() > 0xFFFE {
        return Ok(false);
    }
    if a.rigid_bone != b.rigid_bone {
        if (a.deformed != 0 && tb > 0x100) || (b.deformed != 0 && ta > 0x100) {
            return Ok(false);
        }
        a.rigid_bone = -1;
        b.rigid_bone = -1;
    }
    for t in &b.tris {
        let v = [b.verts[t[0] as usize], b.verts[t[1] as usize], b.verts[t[2] as usize]];
        let (tan, bit) = math::face_tangents(v[0].pos, v[1].pos, v[2].pos, v[0].uv, v[1].uv, v[2].uv);
        let corner = |v: &Vertex| SrcCorner { vert: v.source, normal: v.normal, color: v.color_u32(), uv: v.uv };
        let face = SrcFace { c: [corner(&v[0]), corner(&v[1]), corner(&v[2])], ..SrcFace::default() };
        add_face(a, src, &face, tan, bit)?;
    }
    Ok(true)
}
