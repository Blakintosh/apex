//! APE's matrix helpers with the binary's float operation order (C# `SunShadowCascades` helpers). Row-vector
//! convention: `m[row][col]`, translation in row 3.

use crate::constants::{IDENTITY, M4};

pub type V3 = [f32; 3];

/// `sub_1402B11E0`: `a · b`, row i = b3·a.w + ((b0·a.x + b1·a.y) + b2·a.z).
pub fn mul(a: &M4, b: &M4) -> M4 {
    let row = |r: [f32; 4]| -> [f32; 4] {
        let (x, y, z, w) = (r[0], r[1], r[2], r[3]);
        [
            b[3][0] * w + (b[0][0] * x + b[1][0] * y + b[2][0] * z),
            b[3][1] * w + (b[0][1] * x + b[1][1] * y + b[2][1] * z),
            b[3][2] * w + (b[0][2] * x + b[1][2] * y + b[2][2] * z),
            b[3][3] * w + (b[0][3] * x + b[1][3] * y + b[2][3] * z),
        ]
    };
    [row(a[0]), row(a[1]), row(a[2]), row(a[3])]
}

pub fn translation(t: V3) -> M4 {
    let mut m = IDENTITY;
    m[3] = [t[0], t[1], t[2], 1.0];
    m
}

/// `sub_1402B1F60` with w = 1: ((m0·x + m2·z) + (m3·w + m1·y)).
pub fn transform_point(p: V3, m: &M4) -> V3 {
    let c = |j: usize| (m[0][j] * p[0] + 0.0 + m[2][j] * p[2]) + (m[3][j] * 1.0 + (m[1][j] * p[1] + 0.0));
    [c(0), c(1), c(2)]
}

/// com_vector.h cross (`sub_140264DB0`).
pub fn cross(a: V3, b: V3) -> V3 {
    [b[2] * a[1] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - b[0] * a[1]]
}

pub fn normalize(v: V3) -> V3 {
    let l2 = v[0] * v[0] + v[1] * v[1] + v[2] * v[2];
    let inv = if l2 <= 0.0 { 0.0 } else { 1.0 / l2.sqrt() };
    [inv * v[0], v[1] * inv, v[2] * inv]
}

/// `sub_1402B3DD0`: a view matrix from an origin and axes (forward, left, up) through the exact 3×3 inverse
/// (`sub_1402BD510`); columns = (−left', up', forward').
pub fn look_at(o: V3, ax0: V3, ax1: V3, ax2: V3) -> M4 {
    let [a0, a1, a2] = ax0;
    let [a3, a4, a5] = ax1;
    let [a6, a7, a8] = ax2;
    let det = (a4 * a8 - a5 * a7) * a0 - (a1 * a8 - a2 * a7) * a3 + (a1 * a5 - a2 * a4) * a6;
    let r = 1.0 / det;
    let w0 = (a4 * a8 - a5 * a7) * r;
    let w1 = -((a1 * a8 - a2 * a7) * r);
    let w2 = (a1 * a5 - a2 * a4) * r;
    let w3 = -((a8 * a3 - a5 * a6) * r);
    let w4 = (a0 * a8 - a2 * a6) * r;
    let w5 = -((a0 * a5 - a2 * a3) * r);
    let w6 = (a7 * a3 - a4 * a6) * r;
    let w7 = -((a0 * a7 - a1 * a6) * r);
    let w8 = (a4 * a0 - a1 * a3) * r;
    let (n1, n4, n7) = (-w1, -w4, -w7);
    [
        [n1, w2, w0, 0.0],
        [n4, w5, w3, 0.0],
        [n7, w8, w6, 0.0],
        [-(n1 * o[0] + n4 * o[1] + n7 * o[2]), -(w2 * o[0] + w5 * o[1] + w8 * o[2]), -(w0 * o[0] + w3 * o[1] + w6 * o[2]), 1.0],
    ]
}

/// `sub_1402688E0`: reversed-Z ortho.
pub fn ortho(width: f32, height: f32, near: f32, far: f32) -> M4 {
    let mut m = [[0.0f32; 4]; 4];
    m[3][3] = 1.0;
    m[1][1] = 2.0 / height;
    m[0][0] = 2.0 / width;
    m[3][2] = near / (far - near) + 1.0;
    m[2][2] = -1.0 / (far - near);
    m
}

/// `sub_140268A60`: reversed-Z perspective (near clamped to ≥ 1, far ≥ near + 1).
pub fn perspective(tan_x: f32, tan_y: f32, near: f32, far: f32) -> M4 {
    let near = if near < 1.0 { 1.0 } else { near };
    let f = if near + 1.0 > far { near + 1.0 } else { far };
    let mut m = [[0.0f32; 4]; 4];
    m[2][3] = 1.0;
    m[1][1] = 1.0 / tan_y;
    m[0][0] = 1.0 / tan_x;
    m[3][2] = near * f / (f - near);
    m[2][2] = -(near / (f - near));
    m
}

type F4 = [f32; 4];

fn shuf(a: F4, b: F4, imm: u32) -> F4 {
    [a[(imm & 3) as usize], a[((imm >> 2) & 3) as usize], b[((imm >> 4) & 3) as usize], b[((imm >> 6) & 3) as usize]]
}
fn hadd(a: F4, b: F4) -> F4 {
    [a[0] + a[1], a[2] + a[3], b[0] + b[1], b[2] + b[3]]
}
fn m4(a: F4, b: F4) -> F4 {
    [a[0] * b[0], a[1] * b[1], a[2] * b[2], a[3] * b[3]]
}
fn a4(a: F4, b: F4) -> F4 {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2], a[3] + b[3]]
}
fn s4(a: F4, b: F4) -> F4 {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2], a[3] - b[3]]
}

/// `rcpss`: the hardware's reciprocal estimate, which `sub_1402B1B90` refines with one Newton step.
fn rcp_estimate(x: f32) -> f32 {
    #[cfg(target_arch = "x86_64")]
    {
        use std::arch::x86_64::{_mm_cvtss_f32, _mm_rcp_ss, _mm_set_ss};
        // SAFETY: SSE is part of the x86-64 baseline.
        unsafe { _mm_cvtss_f32(_mm_rcp_ss(_mm_set_ss(x))) }
    }
    #[cfg(not(target_arch = "x86_64"))]
    {
        1.0 / x
    }
}

/// `sub_1402B1B90`: APE's SSE 4×4 inverse (Cramer, Intel AP-928 layout), emulated lane by lane, with the hardware
/// reciprocal estimate (so it matches APE run on the same CPU vendor).
pub fn inverse(m: &M4) -> M4 {
    let (row0, row1, row2, row3) = (m[0], m[1], m[2], m[3]);
    let v6 = shuf(row0, row1, 238);
    let v7 = shuf(row0, row1, 68);
    let v9 = shuf(row2, row3, 238);
    let v10 = shuf(row2, row3, 68);
    let v11 = shuf(v7, v10, 136);
    let v12 = shuf(v10, v7, 221);
    let v13 = shuf(v6, v9, 136);
    let v14 = shuf(v9, v6, 221);
    let v15 = m4(v14, v13);
    let v16 = shuf(v15, v15, 177);
    let v17 = m4(v11, v16);
    let v18 = m4(v12, v16);
    let v19 = shuf(v16, v16, 78);
    let v20 = s4(m4(v11, v19), v17);
    let v21 = s4(m4(v12, v19), v18);
    let v22 = m4(v13, v12);
    let v23 = shuf(v13, v13, 78);
    let v24 = shuf(v22, v22, 177);
    let v25 = m4(v11, v24);
    let v26 = m4(v14, v24);
    let v27 = shuf(v24, v24, 78);
    let v28 = s4(a4(v21, v26), m4(v14, v27));
    let v67 = s4(m4(v11, v27), v25);
    let v29 = m4(shuf(v12, v12, 78), v14);
    let v30 = shuf(v29, v29, 177);
    let v31 = m4(v23, v30);
    let v32 = m4(v11, v30);
    let v33 = shuf(v30, v30, 78);
    let v34 = s4(a4(v28, v31), m4(v23, v33));
    let v35 = s4(m4(v11, v33), v32);
    let v36 = m4(v12, v11);
    let v37 = shuf(v36, v36, 177);
    let v39 = m4(v14, v37);
    let v40 = m4(v23, v37);
    let v41 = shuf(v37, v37, 78);
    let v45 = m4(v14, v41);
    let v46 = m4(v23, v11);
    let v47 = m4(v23, v41);
    let v50 = m4(v14, v11);
    let v51 = shuf(v46, v46, 177);
    let v52 = m4(v12, v51);
    let v53 = shuf(v50, v50, 177);
    let v54 = m4(v12, v53);
    let v55 = m4(v23, v53);
    let v56 = shuf(v53, v53, 78);
    let v57 = m4(v14, v51);
    let v58 = shuf(v51, v51, 78);
    let v64 = m4(v12, v58);
    let v59 = m4(v34, v11);
    let v60 = hadd(v59, v59);
    let v61 = hadd(v60, v60);
    let det = v61[0];
    let rcp = rcp_estimate(det);
    let rr = rcp * rcp;
    let inv = (rcp + rcp) - det * rr;
    let s = [inv; 4];
    let o0 = m4(s, v34);
    let o1 = m4(s4(a4(a4(s4(shuf(v20, v20, 78), v55), m4(v23, v56)), v57), m4(v14, v58)), s);
    let o2 = m4(s4(a4(s4(v45, a4(shuf(v35, v35, 78), v39)), v54), m4(v12, v56)), s);
    let o3 = m4(a4(s4(s4(s4(v40, shuf(v67, v67, 78)), v47), v52), v64), s);
    [o0, o1, o2, o3]
}

/// The transposed-free 4-vector times matrix (`Vector4.Transform` for a row vector), plain order.
pub fn transform4(v: [f32; 4], m: &M4) -> [f32; 4] {
    let c = |j: usize| v[0] * m[0][j] + v[1] * m[1][j] + v[2] * m[2][j] + v[3] * m[3][j];
    [c(0), c(1), c(2), c(3)]
}
