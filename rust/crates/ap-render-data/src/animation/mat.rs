//! `DObjAnimMat` and APE's animation math (C# `AnimMat`, `AnimMath`; `com_math.cpp` / `com_math.h`), in the exact
//! operation order of the shipped binary.

use crate::assets::math::{Quat, Vec3, Vec4};

/// CoD's `DObjAnimMat` (32 bytes): a bone transform as quaternion + translation + `transWeight` (`2 / |q|^2`, so
/// non-unit quaternions still give a pure rotation). APE's preview evaluates animations in this form (animation.md 4).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AnimMat {
    pub quat: Quat,
    pub trans: Vec3,
    pub trans_weight: f32,
}

impl AnimMat {
    /// Identity rotation, zero translation, `transWeight` 2 (what APE uses for a root without root motion).
    pub const IDENTITY: AnimMat = AnimMat { quat: Quat::IDENTITY, trans: Vec3::ZERO, trans_weight: 2.0 };

    pub const fn new(quat: Quat, trans: Vec3, trans_weight: f32) -> AnimMat {
        AnimMat { quat, trans, trans_weight }
    }
}

impl Default for AnimMat {
    /// The all-zero value (`default(AnimMat)`): not a valid rotation. Use `IDENTITY` for a root.
    fn default() -> AnimMat {
        AnimMat { quat: Quat::new(0.0, 0.0, 0.0, 0.0), trans: Vec3::ZERO, trans_weight: 0.0 }
    }
}

/// A row-vector 4x3 affine matrix as com_math stores it: rows 0-2 the rotated basis, row 3 the translation.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct AnimMatrix43 {
    pub m00: f32,
    pub m01: f32,
    pub m02: f32,
    pub m10: f32,
    pub m11: f32,
    pub m12: f32,
    pub m20: f32,
    pub m21: f32,
    pub m22: f32,
    pub t0: f32,
    pub t1: f32,
    pub t2: f32,
}

/// APE's animation math.
pub struct AnimMath;

impl AnimMath {
    /// `QuatSlerp` (0x1402B2940): shortest arc; plain lerp (no renormalisation) when |dot| > 0.95.
    pub fn slerp(from: Quat, to: Quat, frac: f32) -> Quat {
        let mut dot = ((to.y * from.y + from.x * to.x) + to.z * from.z) + to.w * from.w;
        let neg = dot < 0.0;
        if neg {
            dot *= -1.0;
        }
        let (scale_from, scale_to);
        if dot <= 0.95 {
            let angle = dot.acos();
            let s = angle.sin();
            scale_from = ((1.0 - frac) * angle).sin() / s;
            scale_to = (angle * frac).sin() / s;
        } else {
            scale_from = 1.0 - frac;
            scale_to = frac;
        }
        if neg {
            return Quat::new(
                -(scale_to * to.x) + scale_from * from.x,
                -(scale_to * to.y) + scale_from * from.y,
                -(scale_to * to.z) + scale_from * from.z,
                -(scale_to * to.w) + scale_from * from.w,
            );
        }
        Quat::new(
            scale_from * from.x + scale_to * to.x,
            scale_to * to.y + scale_from * from.y,
            scale_to * to.z + scale_from * from.z,
            scale_to * to.w + scale_from * from.w,
        )
    }

    /// `(b - a) * frac + a`, the lerp APE uses for translations and the extra channel.
    #[inline]
    pub fn lerp(a: f32, b: f32, frac: f32) -> f32 {
        (b - a) * frac + a
    }

    pub fn lerp3(a: Vec3, b: Vec3, frac: f32) -> Vec3 {
        Vec3::new(Self::lerp(a.x, b.x, frac), Self::lerp(a.y, b.y, frac), Self::lerp(a.z, b.z, frac))
    }

    pub fn lerp4(a: Vec4, b: Vec4, frac: f32) -> Vec4 {
        Vec4::new(Self::lerp(a.x, b.x, frac), Self::lerp(a.y, b.y, frac), Self::lerp(a.z, b.z, frac), Self::lerp(a.w, b.w, frac))
    }

    /// 0x14048A1D0: `child = parent (x) child` (Hamilton product, parent on the left: the child rotation is applied
    /// first).
    pub fn multiply_parent(p: Quat, c: Quat) -> Quat {
        let x = ((c.x * p.w + p.x * c.w) + c.z * p.y) - c.y * p.z;
        let y = ((c.y * p.w - c.z * p.x) + p.y * c.w) + p.z * c.x;
        let w = ((p.w * c.w - c.x * p.x) - c.y * p.y) - p.z * c.z;
        let z = ((c.z * p.w + c.y * p.x) - p.y * c.x) + p.z * c.w;
        Quat::new(x, y, z, w)
    }

    /// `MatToAxis` (0x140144170): the 3x3 rotation of an `AnimMat`, rows = rotated axes.
    pub fn to_axis(m: &AnimMat) -> AnimMatrix43 {
        let s = m.trans_weight;
        let (x, y, z, w) = (m.quat.x, m.quat.y, m.quat.z, m.quat.w);
        let ys = y * s;
        let zs = z * s;
        let xs = x * s;
        let yz = z * ys;
        let yy = y * ys;
        let wy = w * ys;
        let xx = x * xs;
        let xz = z * xs;
        let xy = y * xs;
        let wx = w * xs;
        let wz = w * zs;
        let zz = z * zs;
        AnimMatrix43 {
            m00: 1.0 - (zz + yy),
            m01: wz + xy,
            m02: xz - wy,
            m10: xy - wz,
            m21: yz - wx,
            m11: 1.0 - (zz + xx),
            m12: yz + wx,
            m20: wy + xz,
            m22: 1.0 - (yy + xx),
            ..AnimMatrix43::default()
        }
    }

    /// `MatToInverseMatrix43` (0x140489CC0): inverse of the rigid transform (transposed rotation, `-t . R^T`).
    pub fn to_inverse_matrix(m: &AnimMat) -> AnimMatrix43 {
        let s = m.trans_weight;
        let (x, y, z, w) = (m.quat.x, m.quat.y, m.quat.z, m.quat.w);
        let zs = z * s;
        let zz = z * zs;
        let ys = y * s;
        let xs = x * s;
        let yz = z * ys;
        let yy = y * ys;
        let zzyy = zz + yy;
        let xy = y * xs;
        let xz = z * xs;
        let xx = x * xs;
        let yyxx = yy + xx;
        let wx = w * xs;
        let wz = w * zs;
        let wy = w * ys;
        let m22 = 1.0 - yyxx;
        let xy_mwz = xy - wz;
        let wz_pxy = wz + xy;
        let m11 = 1.0 - (zz + xx);
        let wy_pxz = wy + xz;
        let yz_mwx = yz - wx;
        let m00 = 1.0 - zzyy;
        let xz_mwy = xz - wy;
        let yz_pwx = yz + wx;
        let (tx, ty, tz) = (m.trans.x, m.trans.y, m.trans.z);
        AnimMatrix43 {
            m22,
            m10: wz_pxy,
            m01: xy_mwz,
            m11,
            m12: yz_mwx,
            m02: wy_pxz,
            m00,
            m20: xz_mwy,
            m21: yz_pwx,
            t0: -((wz_pxy * ty + (1.0 - zzyy) * tx) + xz_mwy * tz),
            t1: -((m11 * ty + xy_mwz * tx) + yz_pwx * tz),
            t2: -((yz_mwx * ty + wy_pxz * tx) + (1.0 - yyxx) * tz),
        }
    }

    /// `MatrixMultiply43` (0x1402B0F30): `out = a . b` (row vectors: `a` first).
    pub fn multiply(a: &AnimMatrix43, b: &AnimMatrix43) -> AnimMatrix43 {
        AnimMatrix43 {
            m00: (a.m00 * b.m00 + b.m10 * a.m01) + b.m20 * a.m02,
            m10: (a.m11 * b.m10 + a.m10 * b.m00) + a.m12 * b.m20,
            m20: (a.m21 * b.m10 + a.m20 * b.m00) + a.m22 * b.m20,
            m01: (b.m11 * a.m01 + b.m01 * a.m00) + b.m21 * a.m02,
            m11: (a.m11 * b.m11 + a.m10 * b.m01) + a.m12 * b.m21,
            m21: (a.m21 * b.m11 + a.m20 * b.m01) + a.m22 * b.m21,
            m02: (a.m00 * b.m02 + a.m01 * b.m12) + b.m22 * a.m02,
            m12: (a.m11 * b.m12 + a.m10 * b.m02) + a.m12 * b.m22,
            m22: (a.m21 * b.m12 + a.m20 * b.m02) + a.m22 * b.m22,
            t0: ((a.t1 * b.m10 + a.t0 * b.m00) + a.t2 * b.m20) + b.t0,
            t1: ((a.t1 * b.m11 + a.t0 * b.m01) + a.t2 * b.m21) + b.t1,
            t2: ((a.t1 * b.m12 + a.t0 * b.m02) + a.t2 * b.m22) + b.t2,
        }
    }

    /// `StoreTransposed3x4` (0x1402B0200, scale 1): one b11 `CodeObjectBonesConst.objMatrixT`; row r is column r of the
    /// rotation followed by translation component r. Writes the first 12 floats of `dst`.
    pub fn store_transposed(m: &AnimMatrix43, tx: f32, ty: f32, tz: f32, dst: &mut [f32]) {
        dst[..12].copy_from_slice(&[m.m00, m.m10, m.m20, tx, m.m01, m.m11, m.m21, ty, m.m02, m.m12, m.m22, tz]);
    }
}
