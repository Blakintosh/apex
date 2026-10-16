//! Float maths exactly as APE's `com_math` and `tangentspace.cpp` evaluate it (C# `XMath`): SSE scalar, no FMA, the
//! same operand grouping, so converted meshes round identically. Rust never contracts `a * b + c` into an FMA.

// The arithmetic is written as APE's code evaluates it (operand order, `x * -1.0`, `!(a > b)` for NaN), so these
// lints' rewrites stay out.
#![allow(clippy::assign_op_pattern, clippy::neg_multiply, clippy::neg_cmp_op_on_partial_ord, clippy::needless_range_loop)]

use crate::conversion::crt_math;

/// `Vec3Normalize`: `len = sqrtf((x*x + y*y) + z*z)`, divided by `len` unless it is ≤ 0 (then by 1). Returns `len`.
pub(crate) fn normalize(v: &mut [f32; 3]) -> f32 {
    let len = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
    let d = if -len >= 0.0 { 1.0 } else { len };
    let inv = 1.0 / d;
    v[0] *= inv;
    v[1] *= inv;
    v[2] *= inv;
    len
}

/// Per-face tangent and bitangent from positions and UVs (0x14031D5C0), both normalised.
pub(crate) fn face_tangents(p0: [f32; 3], p1: [f32; 3], p2: [f32; 3], uv0: [f32; 2], uv1: [f32; 2], uv2: [f32; 2]) -> ([f32; 3], [f32; 3]) {
    let dv1 = uv1[1] - uv0[1];
    let dv2 = uv2[1] - uv0[1];
    let du1 = uv1[0] - uv0[0];
    let du2 = uv2[0] - uv0[0];
    let ex1 = p1[0] - p0[0];
    let ex2 = p2[0] - p0[0];
    let mut t;
    let mut b;
    // comiss; jbe: the first branch also takes unordered (NaN, e.g. from infinite UVs).
    if !(dv1 * du2 > dv2 * du1) {
        let (ey1, ey2) = (p1[1] - p0[1], p2[1] - p0[1]);
        let (ez1, ez2) = (p1[2] - p0[2], p2[2] - p0[2]);
        t = [ex1 * dv2 - ex2 * dv1, ey1 * dv2 - ey2 * dv1, ez1 * dv2 - ez2 * dv1];
        b = [ex2 * du1 - ex1 * du2, ey2 * du1 - ey1 * du2, ez2 * du1 - ez1 * du2];
    } else {
        let (ey2, ey1) = (p2[1] - p0[1], p1[1] - p0[1]);
        let (ez1, ez2) = (p1[2] - p0[2], p2[2] - p0[2]);
        t = [ex2 * dv1 - ex1 * dv2, ey2 * dv1 - ey1 * dv2, ez2 * dv1 - ez1 * dv2];
        b = [ex1 * du2 - ex2 * du1, ey1 * du2 - ey2 * du1, ez1 * du2 - ez2 * du1];
    }
    normalize(&mut t);
    normalize(&mut b);
    (t, b)
}

fn acos(x: f32) -> f32 {
    if x > -1.0 {
        if x < 1.0 { crt_math::acosf(x) } else { std::f32::consts::PI }
    } else {
        -std::f32::consts::PI
    }
}

/// Corner angle weights of a triangle (0x14031E3D0).
pub(crate) fn corner_angles(p0: [f32; 3], p1: [f32; 3], p2: [f32; 3]) -> [f32; 3] {
    let mut e0 = [p0[0] - p1[0], p0[1] - p1[1], p0[2] - p1[2]];
    let mut e1 = [p1[0] - p2[0], p1[1] - p2[1], p1[2] - p2[2]];
    let mut e2 = [p2[0] - p0[0], p2[1] - p0[1], p2[2] - p0[2]];
    normalize(&mut e0);
    normalize(&mut e1);
    normalize(&mut e2);
    [
        acos(e2[1] * e0[1] + e2[0] * e0[0] + e2[2] * e0[2]),
        acos(e1[1] * e0[1] + e1[0] * e0[0] + e1[2] * e0[2]),
        acos(e2[1] * e1[1] + e2[0] * e1[0] + e2[2] * e1[2]),
    ]
}

/// `Vec3Cross(a, b)` (0x140264DB0).
pub(crate) fn cross(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [b[2] * a[1] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - b[0] * a[1]]
}

/// `PerpendicularVector` (0x1402AE9C0): a unit vector perpendicular to a unit vector.
pub(crate) fn perpendicular(s: [f32; 3]) -> [f32; 3] {
    let (xx, yy, zz) = (s[0] * s[0], s[1] * s[1], s[2] * s[2]);
    let mut k = usize::from(xx > yy);
    let sel = if k == 1 { yy } else { xx };
    if sel > zz {
        k = 2;
    }
    let neg = -s[k];
    let mut o = [s[0] * neg, neg * s[1], neg * s[2]];
    o[k] += 1.0;
    normalize(&mut o);
    o
}

/// `AxisToQuat` (0x1402AFBD0): 3x3 rows to a quaternion (xyzw), not sign-fixed.
pub(crate) fn axis_to_quat(m: &[f32; 9]) -> [f32; 4] {
    let (r0x, r0y, r0z, r0w) = (m[5] - m[7], m[6] - m[2], m[1] - m[3], m[0] + m[4] + m[8] + 1.0);
    let mut x2 = r0x * r0x + r0y * r0y + r0z * r0z + r0w * r0w;
    let q = if x2 >= 1.0 {
        [r0x, r0y, r0z, r0w]
    } else {
        let (r1x, r1y, r1z, r1w) = (m[2] + m[6], m[7] + m[5], m[8] - m[4] - m[0] + 1.0, r0z);
        x2 = r1x * r1x + r1y * r1y + r1z * r1z + r1w * r1w;
        if x2 >= 1.0 {
            [r1x, r1y, r1z, r1w]
        } else {
            let (r2x, r2y, r2z, r2w) = (m[0] - m[4] - m[8] + 1.0, m[3] + m[1], r1x, r0x);
            x2 = r2x * r2x + r2y * r2y + r2z * r2z + r2w * r2w;
            if x2 >= 1.0 {
                [r2x, r2y, r2z, r2w]
            } else {
                let (r3x, r3y, r3z, r3w) = (r2y, m[4] - m[0] - m[8] + 1.0, r1y, r0y);
                x2 = r3x * r3x + r3y * r3y + r3z * r3z + r3w * r3w;
                [r3x, r3y, r3z, r3w]
            }
        }
    };
    let inv = 1.0 / x2.sqrt();
    [inv * q[0], inv * q[1], inv * q[2], inv * q[3]]
}

/// [`axis_to_quat`] with w ≥ 0 (the sign flipped when w < 0, 0x14067BAC0).
pub(crate) fn axis_to_quat_positive_w(m: &[f32; 9]) -> [f32; 4] {
    let mut q = axis_to_quat(m);
    if q[3] < 0.0 {
        for c in &mut q {
            *c *= -1.0;
        }
    }
    q
}

/// `MatrixTranspose33` (0x1402B13B0).
pub(crate) fn transpose(a: &[f32; 9]) -> [f32; 9] {
    [a[0], a[3], a[6], a[1], a[4], a[7], a[2], a[5], a[8]]
}

/// `MatrixMultiply33(a, b)` (0x1402B02A0).
pub(crate) fn mul33(a: &[f32; 9], b: &[f32; 9]) -> [f32; 9] {
    [
        a[0] * b[0] + b[3] * a[1] + b[6] * a[2],
        b[4] * a[1] + b[1] * a[0] + b[7] * a[2],
        b[5] * a[1] + b[2] * a[0] + b[8] * a[2],
        a[4] * b[3] + a[3] * b[0] + a[5] * b[6],
        a[4] * b[4] + a[3] * b[1] + a[5] * b[7],
        a[4] * b[5] + a[3] * b[2] + a[5] * b[8],
        b[3] * a[7] + b[0] * a[6] + b[6] * a[8],
        b[4] * a[7] + b[1] * a[6] + b[7] * a[8],
        b[5] * a[7] + b[2] * a[6] + b[8] * a[8],
    ]
}

/// `MatrixTransformVector43(v, m)` (0x1402B1FE0); `m[9..12]` is the translation.
pub(crate) fn transform_point43(p: [f32; 3], m: &[f32; 12]) -> [f32; 3] {
    let [x, y, z] = p;
    [
        m[3] * y + x * m[0] + m[6] * z + m[9],
        m[1] * x + m[4] * y + m[7] * z + m[10],
        m[2] * x + m[5] * y + m[8] * z + m[11],
    ]
}

/// `QuatMultiply(a, b)` (0x1402BE9A0).
pub(crate) fn quat_mul(a: &[f32], b: &[f32]) -> [f32; 4] {
    [
        a[0] * b[3] + a[3] * b[0] + b[1] * a[2] - b[2] * a[1],
        a[1] * b[3] - a[2] * b[0] + a[3] * b[1] + b[2] * a[0],
        a[1] * b[0] + a[2] * b[3] - b[1] * a[0] + a[3] * b[2],
        a[3] * b[3] - a[0] * b[0] - b[1] * a[1] - b[2] * a[2],
    ]
}

/// `AnimMatToAxis` (0x140144170): a DObjAnimMat quaternion, scaled by its transWeight, to 3x3 rows.
pub(crate) fn anim_mat_to_axis(mat: &[f32; 8]) -> [f32; 9] {
    let tw = mat[7];
    let yw = mat[1] * tw;
    let qw = mat[3];
    let zyw = mat[2] * yw;
    let y = mat[1];
    let zw = mat[2] * tw;
    let yy = y * yw;
    let xw = mat[0] * tw;
    let wy = qw * yw;
    let xx = mat[0] * xw;
    let zx = mat[2] * xw;
    let yx = y * xw;
    let wx = qw * xw;
    let wz = qw * zw;
    let zz = mat[2] * zw;
    [1.0 - (zz + yy), wz + yx, zx - wy, yx - wz, 1.0 - (zz + xx), zyw + wx, wy + zx, zyw - wx, 1.0 - (yy + xx)]
}
