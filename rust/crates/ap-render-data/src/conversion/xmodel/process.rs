//! Per-surface processing and the skeleton (C# `XMeshConverter`, second half of `XModel_ConvertMesh` 0x14067AE20,
//! 0x14067BB20, 0x14067C040, 0x14067E110; AP-DATA-61): tangent space, rigid triangles, vertex order, bone-0 space,
//! triangle order, the three sorted copies, edges; then local bones, base matrices, bone bounds and the mean triangle
//! area.

// The arithmetic is written as APE's code evaluates it (operand order, `x * -1.0`, `!(a > b)` for NaN), so these
// lints' rewrites stay out.
#![allow(clippy::assign_op_pattern, clippy::neg_multiply, clippy::neg_cmp_op_on_partial_ord, clippy::needless_range_loop)]

use std::collections::HashSet;

use super::math;
use super::mesh::{Surface, Tri, Vertex};
use super::source::{Name, XModelSource, name_of};
use super::vcache;
use crate::conversion::{crt_math, msvc_sort};
use crate::io::{DataError, DataResult};

/// Runs every per-surface step on `s`. Surfaces only read the source and write themselves, so they run in parallel.
pub(crate) fn process_surface(src: &XModelSource, s: &mut Surface) -> DataResult<()> {
    // 1. Tangent space from the u16-truncated index list (tangentspace.cpp, 0x14031D8C0).
    let idx16: Vec<u16> = s.tris.iter().flat_map(|t| [t[0] as u16, t[1] as u16, t[2] as u16]).collect();
    tangent_space(&mut s.verts, &idx16)?;

    // 2. Rigid triangles (0x14067A9F0).
    let src_vert = |v: &Vertex| src.verts.get(v.source as usize).ok_or_else(|| DataError::Invalid("vertex out of range".into()));
    for i in 0..s.tris.len() {
        let t = s.tris[i];
        let s0 = src_vert(&s.verts[t[0] as usize])?;
        let s1 = src_vert(&s.verts[t[1] as usize])?;
        let s2 = src_vert(&s.verts[t[2] as usize])?;
        let bone = if s0.num_weights > 1
            || s1.num_weights > 1
            || s2.num_weights > 1
            || s0.bones[0] != s1.bones[0]
            || s0.bones[0] != s2.bones[0]
        {
            -1
        } else {
            s0.bones[0] as i32
        };
        s.tris[i][3] = bone as u32;
        if bone >= 0 {
            for k in 0..3 {
                s.verts[t[k] as usize].flag = 0;
            }
        }
    }

    // 3. Vertex order: (flag, source weight count, first source bone), std::sort (0x14067AB00).
    reorder_vertices(src, s)?;

    // 4. Into the space of bone 0.
    transform_to_root_bone(src, s)?;

    // 5. Triangle order (0x14021E2F0): only the index triplets move, each triangle's bone stays in place.
    let flat: Vec<u32> = s.tris.iter().flat_map(|t| [t[0], t[1], t[2]]).collect();
    let opt = vcache::optimize(&flat)?;
    for (t, o) in s.tris.iter_mut().zip(opt.as_chunks::<3>().0) {
        t[..3].copy_from_slice(o);
    }

    // 6. Three copies sorted by the minimum X / Y / Z of their vertices.
    for axis in 0..3 {
        let mut keyed: Vec<(f32, Tri)> = s.tris.iter().map(|t| (min_axis(&s.verts, t, axis), *t)).collect();
        msvc_sort::sort(&mut keyed, |a, b| !(b.0 <= a.0));
        s.sorted[axis] = keyed.into_iter().map(|(_, t)| t).collect();
    }

    // 7. Unique edges (std::set<u64> of a | b << 32; the reverse direction counts as present), ascending.
    let mut set: HashSet<u64> = HashSet::with_capacity(3 * s.tris.len());
    for t in &s.tris {
        for n in 0..3 {
            let (a, b) = (u64::from(t[n]), u64::from(t[(n + 1) % 3]));
            if !set.contains(&(b | (a << 32))) {
                set.insert(a | (b << 32));
            }
        }
    }
    s.edges = set.into_iter().collect();
    s.edges.sort_unstable();
    Ok(())
}

fn min_axis(v: &[Vertex], t: &Tri, axis: usize) -> f32 {
    let mut m = v[t[0] as usize].pos[axis];
    let p1 = v[t[1] as usize].pos[axis];
    if p1 - m < 0.0 {
        m = p1;
    }
    let p2 = v[t[2] as usize].pos[axis];
    if p2 - m < 0.0 {
        m = p2;
    }
    m
}

/// Per-vertex tangent frames: angle-weighted face tangents, Gram-Schmidt against the normal (0x14031D8C0).
fn tangent_space(v: &mut [Vertex], idx: &[u16]) -> DataResult<()> {
    let n = v.len();
    let mut tan = vec![[0.0f32; 3]; n];
    let mut bit = vec![[0.0f32; 3]; n];
    for tri in idx.as_chunks::<3>().0 {
        let (i0, i1, i2) = (usize::from(tri[0]), usize::from(tri[1]), usize::from(tri[2]));
        if i0.max(i1).max(i2) >= n {
            return Err(DataError::Invalid("triangle index out of range".into()));
        }
        let (p0, p1, p2) = (v[i0].pos, v[i1].pos, v[i2].pos);
        let (t, b) = math::face_tangents(p0, p1, p2, v[i0].uv, v[i1].uv, v[i2].uv);
        let w = math::corner_angles(p0, p1, p2);
        for (k, i) in [i0, i1, i2].into_iter().enumerate() {
            for c in 0..3 {
                tan[i][c] = t[c] * w[k] + tan[i][c];
                bit[i][c] = b[c] * w[k] + bit[i][c];
            }
        }
    }
    for (k, vx) in v.iter_mut().enumerate() {
        let mut nrm = vx.normal;
        let [nx, ny, nz] = nrm;
        let [mut tx, mut ty, mut tz] = tan[k];
        let b = bit[k];
        let d = -(tx * nx + ty * ny + nz * tz);
        tx = nx * d + tx;
        ty = d * ny + ty;
        tz = d * nz + tz;
        let mut t = [tx, ty, tz];
        if math::normalize(&mut t) < 0.001 {
            t = math::cross(b, nrm);
            if math::normalize(&mut t) < 0.001 {
                t = math::perpendicular(nrm);
            }
        }
        let mut c = [ny * t[2] - nz * t[1], nz * t[0] - nx * t[2], nx * t[1] - ny * t[0]];
        if c[0] * b[0] + c[1] * b[1] + c[2] * b[2] < 0.0 {
            c = [-c[0], -c[1], -c[2]];
        }
        math::normalize(&mut nrm);
        math::normalize(&mut t);
        math::normalize(&mut c);
        vx.normal = nrm;
        vx.tangent = t;
        vx.bitangent = c;
    }
    Ok(())
}

fn reorder_vertices(src: &XModelSource, s: &mut Surface) -> DataResult<()> {
    let n = s.verts.len();
    let old = s.verts.clone();
    let mut keys = Vec::with_capacity(n);
    for v in &old {
        let sv = src.verts.get(v.source as usize).ok_or_else(|| DataError::Invalid("vertex out of range".into()))?;
        keys.push((v.flag, sv.num_weights as u32, sv.bones[0]));
    }
    let mut perm: Vec<u32> = (0..n as u32).map(|i| u32::from(i as u16)).collect();
    msvc_sort::sort(&mut perm, |&a, &b| keys[a as usize] < keys[b as usize]);
    let mut remap = vec![0u32; n];
    for (i, &p) in perm.iter().enumerate() {
        s.verts[i] = old[p as usize];
        remap[p as usize] = u32::from(i as u16);
    }
    for t in &mut s.tris {
        for k in 0..3 {
            t[k] = remap[t[k] as usize];
        }
    }
    // The triangle std::sort that follows uses a comparator that always returns false: a no-op.
    Ok(())
}

fn transform_to_root_bone(src: &XModelSource, s: &mut Surface) -> DataResult<()> {
    let root = src.bones.first().ok_or_else(|| DataError::Invalid("model has no bones".into()))?;
    let t = math::transpose(&root.m);
    let o = root.offset;
    let rot = |v: [f32; 3]| {
        [
            t[0] * v[0] + v[1] * t[3] + t[6] * v[2],
            t[1] * v[0] + v[1] * t[4] + t[7] * v[2],
            t[2] * v[0] + v[1] * t[5] + t[8] * v[2],
        ]
    };
    for v in &mut s.verts {
        let (dx, dy, dz) = (v.pos[0] - o[0], v.pos[1] - o[1], v.pos[2] - o[2]);
        let p = [t[3] * dy + t[0] * dx + t[6] * dz, t[4] * dy + t[1] * dx + t[7] * dz, t[5] * dy + t[2] * dx + t[8] * dz];
        v.pos = p;
        v.normal = rot(v.normal);
        v.bitangent = rot(v.bitangent);
        v.tangent = rot(v.tangent);
        for a in 0..3 {
            if p[a] <= s.min[a] {
                s.min[a] = p[a];
            }
            if s.max[a] <= p[a] {
                s.max[a] = p[a];
            }
        }
        let len = (p[0] * p[0] + p[1] * p[1] + p[2] * p[2]).sqrt();
        if s.radius - len < 0.0 {
            s.radius = len;
        }
    }
    Ok(())
}

/// The model's skeleton relative to parents (0x14067BB20).
pub(crate) struct LocalBones {
    pub names: Vec<Name>,
    pub parents: Vec<i32>,
    pub quats: Vec<[f32; 4]>,
    pub trans: Vec<[f32; 3]>,
    /// Per bone: quaternion xyzw, translation xyz, transWeight (DObjAnimMat).
    pub base_mats: Vec<[f32; 8]>,
}

pub(crate) fn build_local_bones(src: &XModelSource) -> DataResult<LocalBones> {
    let nb = src.bones.len();
    let roots = src.bones.iter().take_while(|b| b.parent == -1).count();
    let mut out = LocalBones {
        names: Vec::with_capacity(nb - roots),
        parents: Vec::with_capacity(nb - roots),
        quats: Vec::with_capacity(nb - roots),
        trans: Vec::with_capacity(nb - roots),
        base_mats: vec![[0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 2.0]; nb],
    };
    for j in roots..nb {
        let b = &src.bones[j];
        let mut nm = [0u8; 128];
        let name = name_of(&b.name);
        nm[..name.len()].copy_from_slice(name);
        out.names.push(nm);
        let p = b.parent;
        if p < 0 || p as usize >= j {
            return Err(DataError::Invalid(format!("Bone {j}: parent {p} does not precede it.")));
        }
        let p = p as usize;
        // C#'s `p - roots` is int arithmetic: a child of a root bone gets a negative parent, as APE writes it.
        out.parents.push(p as i32 - roots as i32);
        let pb = &src.bones[p];

        let pt = math::transpose(&pb.m);
        let mut inv = [0.0f32; 12];
        inv[..9].copy_from_slice(&pt);
        let (nx, ny, nz) = (pb.offset[0] * -1.0, pb.offset[1] * -1.0, pb.offset[2] * -1.0);
        inv[9] = inv[3] * ny + inv[0] * nx + inv[6] * nz;
        inv[10] = inv[4] * ny + inv[1] * nx + inv[7] * nz;
        inv[11] = inv[5] * ny + inv[2] * nx + inv[8] * nz;

        let local = math::mul33(&b.m, &pt);
        let q = math::axis_to_quat_positive_w(&local);
        out.quats.push(q);
        let l = math::transform_point43(b.offset, &inv);
        out.trans.push(l);

        let pm = out.base_mats[p];
        let qm = math::quat_mul(&q, &pm);
        let mut bm = [qm[0], qm[1], qm[2], qm[3], 0.0, 0.0, 0.0, 0.0];
        let sq = bm[0] * bm[0] + bm[1] * bm[1] + bm[2] * bm[2] + bm[3] * bm[3];
        if sq <= 0.001 {
            bm[3] = 1.0;
            bm[7] = 2.0;
        } else {
            bm[7] = 2.0 / sq;
        }
        let axis = math::anim_mat_to_axis(&pm);
        bm[4] = axis[0] * l[0] + axis[3] * l[1] + axis[6] * l[2] + pm[4];
        bm[5] = axis[1] * l[0] + axis[4] * l[1] + axis[7] * l[2] + pm[5];
        bm[6] = axis[2] * l[0] + axis[5] * l[1] + axis[8] * l[2] + pm[6];
        out.base_mats[j] = bm;
    }
    Ok(out)
}

/// A bone's (min, max, bone index).
pub(crate) type BoneBounds = ([f32; 3], [f32; 3], u32);

/// Per bone that any vertex weights: the bounds of those vertices (0x14067C040).
pub(crate) fn build_bone_bounds(count: usize, surfaces: &[Surface]) -> DataResult<Vec<BoneBounds>> {
    let mut mins = vec![[131_072.0f32; 3]; count];
    let mut maxs = vec![[-131_072.0f32; 3]; count];
    let mut ids = vec![u32::MAX; count];
    for s in surfaces {
        for v in &s.verts {
            for k in 0..4 {
                if v.weights[k] == 0.0 {
                    continue;
                }
                let bone = v.bones[k] as usize;
                // C# indexed out of range here (a siege weight naming a missing bone) and failed with an exception.
                if bone >= count {
                    return Err(DataError::Invalid(format!("A vertex is weighted to bone {bone} of {count}.")));
                }
                ids[bone] = v.bones[k];
                let (mn, mx) = (&mut mins[bone], &mut maxs[bone]);
                for a in 0..3 {
                    let p = v.pos[a];
                    mn[a] = if mn[a] <= p { mn[a] } else { p };
                    mx[a] = if p <= mx[a] { mx[a] } else { p };
                }
            }
        }
    }
    Ok((0..count).filter(|&i| ids[i] != u32::MAX).map(|i| (mins[i], maxs[i], ids[i])).collect())
}

/// The geometric mean triangle area, floored at 1e-4 per triangle (0x14067E110), via msvcr110's `log` and `exp`.
pub(crate) fn average_triangle_area(surfaces: &[Surface]) -> f32 {
    let mut sum = 0.0f64;
    let mut count = 0i64;
    for s in surfaces {
        for t in &s.tris {
            let (a, b, c) = (s.verts[t[0] as usize].pos, s.verts[t[1] as usize].pos, s.verts[t[2] as usize].pos);
            let (e2y, e2z, e2x) = (c[1] - a[1], c[2] - a[2], c[0] - a[0]);
            let (e1y, e1z, e1x) = (b[1] - a[1], b[2] - a[2], b[0] - a[0]);
            let cx = e2x * e1z - e2z * e1x;
            let cy = e2z * e1y - e2y * e1z;
            let cz = e2y * e1x - e2x * e1y;
            let area = (cx * cx + cy * cy + cz * cz).sqrt() * 0.5;
            let x = if area >= 1e-4 { area } else { 1e-4 }; // 0.000099999997f in the exe: the same float
            sum += crt_math::log(f64::from(x));
            count += 1;
        }
    }
    crt_math::exp(sum / count as f64) as f32
}
