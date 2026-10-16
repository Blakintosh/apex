//! APE's sun-shadow cascades (C# `SunShadowCascades`; asseteditor_modtools preview path `sub_14060D8F0` →
//! `sub_14024DE30` → `sub_140253CE0`, cb9 via `Gfx_BuildCoreSunConstants` 0x14024ea00), float operations in the
//! binary's order.

use super::matrix::{V3, cross, inverse, look_at, mul, normalize, ortho, perspective, transform_point, translation};
use super::view::{ShadowCamera, ViewTransforms};
use crate::constants::{IDENTITY, M4};

pub const MAP_RESOLUTION: f32 = 1024.0;
pub const PREVIEW_SST_INCHES_PER_TEXEL: f32 = 4.0;
pub const PREVIEW_SST_SPAN_IN_INCHES: f32 = 16384.0;
pub const SHADOW_FAR: f32 = 16384.0;
/// cb9 fields of a shadow view that aren't transforms (the same for all three cascades).
pub const SHADOW_TARGET_SIZE: u32 = 1024;
pub const SHADOW_NEAR_CLIP: f32 = -0.0;
pub const SHADOW_FAR_CLIP_SCALE: f32 = 1.0 / 16384.0;

/// Sun and lighting-state inputs of the cascades.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CascadeInputs {
    /// cb9 `sun.wldDir` (points to the sun).
    pub sun_direction: V3,
    /// SSI penumbra.
    pub penumbra_inches: f32,
    /// LED `volumes[0].shadowSplitDistance` (3000).
    pub split_distance: f32,
    /// LED `lightStates[s].sst.dimensionInTiles`.
    pub sst_dimension_in_tiles: [f32; 2],
}

/// One cascade.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Cascade {
    /// The distance along the camera forward it covers (`d/8, d/2, d`).
    pub split_distance: f32,
    /// World inches per shadow-map texel (ratios 1:4:8).
    pub texel_size: f32,
    /// Snapped pin-space corner (min x, max y) of the 1024² map.
    pub origin: [f32; 2],
    pub sst_tile_origin: [f32; 2],
    /// wldToPin with the translation reduced by (centre.xy, splitDepthOffset).
    pub view: M4,
    /// Reversed-Z ortho: 1024·texel square, near 0, far 16384.
    pub projection: M4,
}

impl Cascade {
    pub fn transforms(&self) -> ViewTransforms {
        ViewTransforms::build(self.view, self.projection)
    }
}

/// The three cascades plus the cb9 `CoreSunConstants` split/SST fields (the same in the main and shadow-view cb9s).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SunShadowSetup {
    pub cascades: [Cascade; 3],
    pub split_pin_transform: [[f32; 4]; 3],
    /// `floor((minZ − 0.25)/4095.8125)·4095.8125` of the camera frustum in pin space.
    pub split_depth_offset: f32,
    pub split_array_offset: i32,
    pub sst_dimension_in_tiles: [f32; 2],
    /// Hard-coded 4 by the preview path (`sub_14024DE30`), not the LED's.
    pub sst_inches_per_texel: f32,
    pub sst_span_in_inches: f32,
    /// Camera-independent world-to-pin (sun basis, origin −8192·d).
    pub wld_to_pin: M4,
    pub sst_coord_scale: f32,
    pub sst_root_offset: u32,
}

impl SunShadowSetup {
    /// cb9 `sstLightingConstants.offToPinTransform` = T(camPos) · wldToPin.
    pub fn off_to_pin(&self, camera_position: V3) -> M4 {
        mul(&translation(camera_position), &self.wld_to_pin)
    }
}

pub fn compute(camera: &ShadowCamera, sun: &CascadeInputs) -> SunShadowSetup {
    // ---- sub_140253900: split distances and texel sizes ----
    let (ka, kb) = (f32::from_bits(0x3F59_5B5F), f32::from_bits(0x3EF4_86CB));
    let res = MAP_RESOLUTION;
    let s = (ka * ka + kb * kb).sqrt();
    let split = sun.split_distance;
    let s_split = s * split;
    let diff = split * ka - s_split;
    let abs_z = sun.sun_direction[2].abs();
    let far = abs_z * diff * 2.0 + s_split * 2.0;
    let q = far / res;
    let step = q * 4.0;
    let c = ((q * 32.0 + far) / step).ceil();
    let texel2 = c * step / res;
    let splits = [far * 0.125, far * 0.5, far];
    let texels = [texel2 * 0.125, texel2 * 0.5, texel2];

    // ---- sub_14024DE30: the pin basis (d = −sunDir) ----
    let d = [-sun.sun_direction[0], -sun.sun_direction[1], -sun.sun_direction[2]];
    let up_ref = if d[2].abs() <= 0.1 { [0.0, 0.0, 1.0] } else { [1.0, 0.0, 0.0] };
    let y_axis = normalize(cross(d, up_ref));
    let x_axis = normalize(cross(y_axis, d));
    let origin = [-0.5 * (d[0] * 16384.0), d[1] * 16384.0 * -0.5, d[2] * 16384.0 * -0.5];
    let wld_to_pin = look_at(origin, d, x_axis, y_axis);

    // ---- sub_140253CE0 ----
    let fov_diag = texel2 * res * std::f32::consts::SQRT_2;
    let view = mul(&look_at(camera.position, camera.forward, camera.left, camera.up), &IDENTITY);
    let pin_to_view = mul(&inverse(&wld_to_pin), &view);
    let (min_z, max_z) = min_max_z(&pin_to_view, camera, fov_diag);
    let far2 = 12287.75 / (max_z - min_z) * fov_diag;
    let (min_z2, _) = min_max_z(&pin_to_view, camera, far2);
    let depth_offset = ((min_z2 - f32::from_bits(0x3E80_0080)) / 4095.8125).floor() * 4095.8125;

    let pos = camera.position;
    let fwd = camera.forward;
    let along = |t: f32| [pos[0] + fwd[0] * t, pos[1] + fwd[1] * t, pos[2] + fwd[2] * t];
    let p0 = transform_point(along(0.0), &wld_to_pin);
    let p1 = transform_point(along(1.0), &wld_to_pin);
    let (fwd_x, fwd_y) = (p1[0] - p0[0], p1[1] - p0[1]);
    let sign_x = if fwd_x >= 0.0 { -1.0 } else { 1.0 };
    let sign_y = if fwd_y >= 0.0 { -1.0 } else { 1.0 };

    let tile_scale = 1.0 / (PREVIEW_SST_INCHES_PER_TEXEL * 128.0);
    let cascades: [Cascade; 3] = std::array::from_fn(|i| {
        let texel = texels[i];
        let block = texel * 32.0;
        let size = texel * res;
        let half = size * 0.5;
        let t = (splits[i] + 1.0) * 0.5;
        let pc = transform_point(along(t), &wld_to_pin);
        let gx = (pc[0] - half) / block + sign_x + 0.5;
        let gy = (pc[1] + half) / block + sign_y + 0.5;
        let ox = (gx - gx % 1.0) * block;
        let oy = (gy - gy % 1.0) * block;
        let (cx, cy) = (ox + half, oy - half);
        let mut v = wld_to_pin;
        v[3][0] -= cx;
        v[3][1] -= cy;
        v[3][2] -= depth_offset;
        Cascade {
            split_distance: splits[i],
            texel_size: texel,
            origin: [ox, oy],
            sst_tile_origin: [ox * tile_scale + sun.sst_dimension_in_tiles[0] * 0.5, oy * -tile_scale + sun.sst_dimension_in_tiles[1] * 0.5],
            view: v,
            projection: ortho(size, size, 0.0, SHADOW_FAR),
        }
    });

    // ---- Gfx_BuildCoreSunConstants ----
    let half_res = res * 0.5;
    let inv_res = 1.0 / res;
    let pins: [[f32; 4]; 3] = std::array::from_fn(|i| {
        let texel = cascades[i].texel_size;
        let ext = half_res * texel;
        let mut pen = sun.penumbra_inches / texel;
        if 1.0 - pen >= 0.0 {
            pen = 1.0;
        }
        [ext + cascades[i].origin[0], cascades[i].origin[1] - ext, 1.0 / ext, inv_res * pen]
    });

    SunShadowSetup {
        cascades,
        split_pin_transform: pins,
        split_depth_offset: depth_offset,
        split_array_offset: 0,
        sst_dimension_in_tiles: sun.sst_dimension_in_tiles,
        sst_inches_per_texel: PREVIEW_SST_INCHES_PER_TEXEL,
        sst_span_in_inches: PREVIEW_SST_SPAN_IN_INCHES,
        wld_to_pin,
        sst_coord_scale: 1.0,
        sst_root_offset: 0,
    }
}

/// The pin-space z range of the camera frustum (near 1, the given far): planes and their 3-plane intersections.
fn min_max_z(pin_to_view: &M4, cam: &ShadowCamera, far: f32) -> (f32, f32) {
    let clip = mul(pin_to_view, &perspective(cam.tan_half_x, cam.tan_half_y, 1.0, far));
    let planes = frustum_planes(&clip);
    const IDX: [usize; 24] = [4, 2, 0, 4, 2, 1, 4, 3, 0, 4, 3, 1, 5, 2, 0, 5, 2, 1, 5, 3, 0, 5, 3, 1];
    let (mut min, mut max) = (f32::MAX, -f32::MAX);
    for k in 0..8 {
        let Some(p) = intersect(planes[IDX[3 * k]], planes[IDX[3 * k + 1]], planes[IDX[3 * k + 2]]) else { continue };
        if p[2] - min < 0.0 {
            min = p[2];
        }
        if max - p[2] < 0.0 {
            max = p[2];
        }
    }
    (min, max)
}

/// `sub_140269450`: left, right, top, bottom, near (w − z), far (z); n·p = d, normalised.
fn frustum_planes(m: &M4) -> [[f32; 4]; 6] {
    let mut p = [
        [m[0][0] + m[0][3], m[1][3] + m[1][0], m[2][0] + m[2][3], m[3][3] + m[3][0]],
        [m[0][3] - m[0][0], m[1][3] - m[1][0], m[2][3] - m[2][0], m[3][3] - m[3][0]],
        [m[0][3] - m[0][1], m[1][3] - m[1][1], m[2][3] - m[2][1], m[3][3] - m[3][1]],
        [m[0][1] + m[0][3], m[1][3] + m[1][1], m[2][1] + m[2][3], m[3][3] + m[3][1]],
        [m[0][3] - m[0][2], m[1][3] - m[1][2], m[2][3] - m[2][2], m[3][3] - m[3][2]],
        [m[0][2], m[1][2], m[2][2], m[3][2]],
    ];
    for v in &mut p {
        let len = (v[1] * v[1] + v[0] * v[0] + v[2] * v[2]).sqrt();
        let inv = if len <= 0.000_000_1 { 0.0 } else { 1.0 / len };
        *v = [v[0] * -inv, v[1] * -inv, v[2] * -inv, v[3] * inv];
    }
    p
}

/// `sub_1402B5490`: a 3-plane intersection in double.
fn intersect(a: [f32; 4], b: [f32; 4], c: [f32; 4]) -> Option<V3> {
    let (ax, ay, az, aw) = (f64::from(a[0]), f64::from(a[1]), f64::from(a[2]), f64::from(a[3]));
    let (bx, by, bz, bw) = (f64::from(b[0]), f64::from(b[1]), f64::from(b[2]), f64::from(b[3]));
    let (cx, cy, cz, cw) = (f64::from(c[0]), f64::from(c[1]), f64::from(c[2]), f64::from(c[3]));
    let v14 = cz * by - cy * bz;
    let v17 = cy * az - cz * ay;
    let det = v17 * bx + v14 * ax + (bz * ay - by * az) * cx;
    if det.abs() < 0.001_000_000_047_497_451 {
        return None;
    }
    let inv = 1.0 / det;
    Some([
        ((v17 * bw + v14 * aw + (bz * ay - by * az) * cw) * inv) as f32,
        (((cz * ax - cx * az) * bw + (cx * bz - cz * bx) * aw + (bx * az - bz * ax) * cw) * inv) as f32,
        (((cx * ay - cy * ax) * bw + (cy * bx - cx * by) * aw + (by * ax - bx * ay) * cw) * inv) as f32,
    ])
}
