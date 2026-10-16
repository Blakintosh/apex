//! The small vector types the scene data uses, with the operations written in the order .NET's `System.Numerics`
//! evaluates them, so a pose computed here matches the C# one bit for bit where the preview compares them.

use std::ops::{Add, Div, Mul, Neg, Sub};

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Vec2 {
    pub x: f32,
    pub y: f32,
}

impl Vec2 {
    pub const fn new(x: f32, y: f32) -> Vec2 {
        Vec2 { x, y }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Vec3 {
    pub x: f32,
    pub y: f32,
    pub z: f32,
}

impl Vec3 {
    pub const ZERO: Vec3 = Vec3::new(0.0, 0.0, 0.0);
    pub const ONE: Vec3 = Vec3::new(1.0, 1.0, 1.0);

    pub const fn new(x: f32, y: f32, z: f32) -> Vec3 {
        Vec3 { x, y, z }
    }

    pub const fn splat(v: f32) -> Vec3 {
        Vec3::new(v, v, v)
    }

    pub fn dot(self, o: Vec3) -> f32 {
        (self.x * o.x + self.y * o.y) + self.z * o.z
    }

    /// `Vector3.Cross`.
    pub fn cross(self, o: Vec3) -> Vec3 {
        Vec3::new(self.y * o.z - self.z * o.y, self.z * o.x - self.x * o.z, self.x * o.y - self.y * o.x)
    }

    pub fn length(self) -> f32 {
        self.dot(self).sqrt()
    }

    pub fn min(self, o: Vec3) -> Vec3 {
        Vec3::new(min_f(self.x, o.x), min_f(self.y, o.y), min_f(self.z, o.z))
    }

    pub fn max(self, o: Vec3) -> Vec3 {
        Vec3::new(max_f(self.x, o.x), max_f(self.y, o.y), max_f(self.z, o.z))
    }

    pub fn distance(self, o: Vec3) -> f32 {
        (self - o).length()
    }

    /// `Vector3.Transform(v, q)`: the vector rotated by a (unit) quaternion. .NET 10's own version is a fused
    /// multiply-add sequence whose last bits depend on the CPU; this is the plain form every .NET before it used.
    pub fn transform(self, q: Quat) -> Vec3 {
        let x2 = q.x + q.x;
        let y2 = q.y + q.y;
        let z2 = q.z + q.z;
        let wx2 = q.w * x2;
        let wy2 = q.w * y2;
        let wz2 = q.w * z2;
        let xx2 = q.x * x2;
        let xy2 = q.x * y2;
        let xz2 = q.x * z2;
        let yy2 = q.y * y2;
        let yz2 = q.y * z2;
        let zz2 = q.z * z2;
        Vec3::new(
            self.x * (1.0 - yy2 - zz2) + self.y * (xy2 - wz2) + self.z * (xz2 + wy2),
            self.x * (xy2 + wz2) + self.y * (1.0 - xx2 - zz2) + self.z * (yz2 - wx2),
            self.x * (xz2 - wy2) + self.y * (yz2 + wx2) + self.z * (1.0 - xx2 - yy2),
        )
    }
}

fn min_f(a: f32, b: f32) -> f32 {
    if a < b { a } else { b }
}

fn max_f(a: f32, b: f32) -> f32 {
    if a > b { a } else { b }
}

/// The vector reads of a cache payload (C# `ByteReader`'s `Vec3` and `Quat`): little-endian f32s in component order.
impl crate::io::ByteReader<'_> {
    pub fn vec3(&mut self) -> crate::io::DataResult<Vec3> {
        Ok(Vec3::new(self.f32()?, self.f32()?, self.f32()?))
    }

    pub fn quat(&mut self) -> crate::io::DataResult<Quat> {
        Ok(Quat::new(self.f32()?, self.f32()?, self.f32()?, self.f32()?))
    }
}

impl Add for Vec3 {
    type Output = Vec3;
    fn add(self, o: Vec3) -> Vec3 {
        Vec3::new(self.x + o.x, self.y + o.y, self.z + o.z)
    }
}

impl Sub for Vec3 {
    type Output = Vec3;
    fn sub(self, o: Vec3) -> Vec3 {
        Vec3::new(self.x - o.x, self.y - o.y, self.z - o.z)
    }
}

impl Neg for Vec3 {
    type Output = Vec3;
    fn neg(self) -> Vec3 {
        Vec3::new(-self.x, -self.y, -self.z)
    }
}

impl Mul<f32> for Vec3 {
    type Output = Vec3;
    fn mul(self, s: f32) -> Vec3 {
        Vec3::new(self.x * s, self.y * s, self.z * s)
    }
}

impl Div for Vec3 {
    type Output = Vec3;
    fn div(self, o: Vec3) -> Vec3 {
        Vec3::new(self.x / o.x, self.y / o.y, self.z / o.z)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Vec4 {
    pub x: f32,
    pub y: f32,
    pub z: f32,
    pub w: f32,
}

impl Vec4 {
    pub const ZERO: Vec4 = Vec4::new(0.0, 0.0, 0.0, 0.0);

    pub const fn new(x: f32, y: f32, z: f32, w: f32) -> Vec4 {
        Vec4 { x, y, z, w }
    }
}

/// A quaternion, xyzw like `System.Numerics.Quaternion`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Quat {
    pub x: f32,
    pub y: f32,
    pub z: f32,
    pub w: f32,
}

impl Quat {
    pub const IDENTITY: Quat = Quat::new(0.0, 0.0, 0.0, 1.0);

    pub const fn new(x: f32, y: f32, z: f32, w: f32) -> Quat {
        Quat { x, y, z, w }
    }

    /// `Quaternion.LengthSquared`: the dot product the hardware computes, in pairs.
    pub fn length_squared(self) -> f32 {
        (self.x * self.x + self.y * self.y) + (self.z * self.z + self.w * self.w)
    }

    pub fn length(self) -> f32 {
        self.length_squared().sqrt()
    }

    /// `Quaternion.Normalize`.
    pub fn normalize(self) -> Quat {
        let len = self.length();
        Quat::new(self.x / len, self.y / len, self.z / len, self.w / len)
    }

    pub fn conjugate(self) -> Quat {
        Quat::new(-self.x, -self.y, -self.z, self.w)
    }

    /// The unit quaternion of this one, or identity when it is zero (the `Unit` helper the pose code uses).
    pub fn unit_or_identity(self) -> Quat {
        if self.length_squared() > 0.0 { self.normalize() } else { Quat::IDENTITY }
    }
}

impl Default for Quat {
    fn default() -> Quat {
        Quat::IDENTITY
    }
}

/// A row-vector 4x4 matrix with `System.Numerics.Matrix4x4`'s layout: `m[row][col]`, translation in row 3.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Mat4 {
    pub m: [[f32; 4]; 4],
}

impl Mat4 {
    pub const IDENTITY: Mat4 = Mat4 { m: [[1.0, 0.0, 0.0, 0.0], [0.0, 1.0, 0.0, 0.0], [0.0, 0.0, 1.0, 0.0], [0.0, 0.0, 0.0, 1.0]] };

    /// `Matrix4x4.CreateFromQuaternion`.
    pub fn from_quat(q: Quat) -> Mat4 {
        let xx = q.x * q.x;
        let yy = q.y * q.y;
        let zz = q.z * q.z;
        let xy = q.x * q.y;
        let wz = q.z * q.w;
        let xz = q.z * q.x;
        let wy = q.y * q.w;
        let yz = q.y * q.z;
        let wx = q.x * q.w;
        let mut r = Mat4::IDENTITY;
        r.m[0][0] = 1.0 - 2.0 * (yy + zz);
        r.m[0][1] = 2.0 * (xy + wz);
        r.m[0][2] = 2.0 * (xz - wy);
        r.m[1][0] = 2.0 * (xy - wz);
        r.m[1][1] = 1.0 - 2.0 * (zz + xx);
        r.m[1][2] = 2.0 * (yz + wx);
        r.m[2][0] = 2.0 * (xz + wy);
        r.m[2][1] = 2.0 * (yz - wx);
        r.m[2][2] = 1.0 - 2.0 * (yy + xx);
        r
    }

    pub fn with_translation(mut self, t: Vec3) -> Mat4 {
        self.m[3][0] = t.x;
        self.m[3][1] = t.y;
        self.m[3][2] = t.z;
        self
    }

    /// `self * b` for row vectors (self first).
    pub fn mul(&self, b: &Mat4) -> Mat4 {
        let mut r = [[0.0f32; 4]; 4];
        for (i, row) in r.iter_mut().enumerate() {
            for (j, cell) in row.iter_mut().enumerate() {
                *cell = self.m[i][0] * b.m[0][j] + self.m[i][1] * b.m[1][j] + self.m[i][2] * b.m[2][j] + self.m[i][3] * b.m[3][j];
            }
        }
        Mat4 { m: r }
    }

    /// `Matrix4x4.Invert` (cofactor expansion); `None` when the determinant is nearly zero. The SIMD path .NET takes
    /// can differ from this by a last bit.
    pub fn invert(&self) -> Option<Mat4> {
        let m = &self.m;
        let (a, b, c, d) = (m[0][0], m[0][1], m[0][2], m[0][3]);
        let (e, f, g, h) = (m[1][0], m[1][1], m[1][2], m[1][3]);
        let (i, j, k, l) = (m[2][0], m[2][1], m[2][2], m[2][3]);
        let (mm, n, o, p) = (m[3][0], m[3][1], m[3][2], m[3][3]);

        let kp_lo = k * p - l * o;
        let jp_ln = j * p - l * n;
        let jo_kn = j * o - k * n;
        let ip_lm = i * p - l * mm;
        let io_km = i * o - k * mm;
        let in_jm = i * n - j * mm;

        let a11 = f * kp_lo - g * jp_ln + h * jo_kn;
        let a12 = -(e * kp_lo - g * ip_lm + h * io_km);
        let a13 = e * jp_ln - f * ip_lm + h * in_jm;
        let a14 = -(e * jo_kn - f * io_km + g * in_jm);

        let det = a * a11 + b * a12 + c * a13 + d * a14;
        if det.abs() < f32::EPSILON {
            return None;
        }
        let inv = 1.0 / det;

        let gp_ho = g * p - h * o;
        let fp_hn = f * p - h * n;
        let fo_gn = f * o - g * n;
        let ep_hm = e * p - h * mm;
        let eo_gm = e * o - g * mm;
        let en_fm = e * n - f * mm;

        let gl_hk = g * l - h * k;
        let fl_hj = f * l - h * j;
        let fk_gj = f * k - g * j;
        let el_hi = e * l - h * i;
        let ek_gi = e * k - g * i;
        let ej_fi = e * j - f * i;

        let mut r = [[0.0f32; 4]; 4];
        r[0][0] = a11 * inv;
        r[1][0] = a12 * inv;
        r[2][0] = a13 * inv;
        r[3][0] = a14 * inv;
        r[0][1] = -(b * kp_lo - c * jp_ln + d * jo_kn) * inv;
        r[1][1] = (a * kp_lo - c * ip_lm + d * io_km) * inv;
        r[2][1] = -(a * jp_ln - b * ip_lm + d * in_jm) * inv;
        r[3][1] = (a * jo_kn - b * io_km + c * in_jm) * inv;
        r[0][2] = (b * gp_ho - c * fp_hn + d * fo_gn) * inv;
        r[1][2] = -(a * gp_ho - c * ep_hm + d * eo_gm) * inv;
        r[2][2] = (a * fp_hn - b * ep_hm + d * en_fm) * inv;
        r[3][2] = -(a * fo_gn - b * eo_gm + c * en_fm) * inv;
        r[0][3] = -(b * gl_hk - c * fl_hj + d * fk_gj) * inv;
        r[1][3] = (a * gl_hk - c * el_hi + d * ek_gi) * inv;
        r[2][3] = -(a * fl_hj - b * el_hi + d * ej_fi) * inv;
        r[3][3] = (a * fk_gj - b * ek_gi + c * ej_fi) * inv;
        Some(Mat4 { m: r })
    }
}
