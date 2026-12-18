//! APE's preview camera and view maths, with the binary's float operation order (C# `PreviewCamera`,
//! `PreviewViewMath`): `ToolsGfx_PreviewRenderFrame` 0x140145740 → camera update 0x1403373e0 (AngleVectors
//! 0x1402bf4c0), `Camera_GetViewParms` 0x140338a60, view 0x1403681b0, `Gfx_SetPerspectiveReversedInf` 0x140368150,
//! `Gfx_SetViewParms` 0x14055e510 → 0x140564580, near/far 0x140605d80, `Gfx_BeginScene` 0x14055ec30.

use super::matrix::{V3, inverse, look_at, mul, translation};
use crate::constants::{IDENTITY, M4};

/// BO3's Z-up world (X forward), Quake-style angles in degrees (positive pitch looks down), and a "CoD FOV": a 16:9
/// horizontal FOV, so `tanHalfY = tan(fov/2) · 0.5625` whatever the window, and `tanHalfX = aspect · tanHalfY`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PreviewCamera {
    pub position: V3,
    pub pitch: f32,
    pub yaw: f32,
    pub roll: f32,
    pub fov: f32,
}

impl Default for PreviewCamera {
    /// `ToolsGfx_PreviewRenderer_ctor`'s camera before framing: (−200, 0, 80), 22.5° down.
    fn default() -> Self {
        PreviewCamera { position: [-200.0, 0.0, 80.0], pitch: 22.5, yaw: 0.0, roll: 0.0, fov: 65.0 }
    }
}

const D2R: f32 = std::f32::consts::PI / 180.0;

impl PreviewCamera {
    pub fn new(position: V3, pitch: f32, yaw: f32) -> PreviewCamera {
        PreviewCamera { position, pitch, yaw, roll: 0.0, fov: 65.0 }
    }

    pub fn tan_half_fov_y(&self) -> f32 {
        (self.fov * 0.5 * D2R).tan() * 0.5625
    }

    /// BO3 `AngleVectors`: (forward, right, up), in `System.Numerics` order (the C#'s `GetAxes`).
    pub fn axes(&self) -> (V3, V3, V3) {
        let (sp, cp) = ((self.pitch * D2R).sin(), (self.pitch * D2R).cos());
        let (sy, cy) = ((self.yaw * D2R).sin(), (self.yaw * D2R).cos());
        let (sr, cr) = ((self.roll * D2R).sin(), (self.roll * D2R).cos());
        let forward = [cp * cy, cp * sy, -sp];
        let right = [-sr * sp * cy + cr * sy, -sr * sp * sy - cr * cy, -sr * cp];
        let up = [cr * sp * cy + sr * sy, cr * sp * sy - sr * cy, cr * cp];
        (forward, right, up)
    }

    /// Angles from a camera-to-world rotation (a tag's axes, a captured cb9).
    pub fn from_axes(position: V3, forward: V3, right: V3, fov: f32) -> PreviewCamera {
        let r2d = 180.0 / std::f32::consts::PI;
        let pitch = -forward[2].clamp(-1.0, 1.0).asin() * r2d;
        let yaw = forward[1].atan2(forward[0]) * r2d;
        let cp = (pitch / r2d).cos();
        let roll = if cp > 1e-6 { (-right[2] / cp).clamp(-1.0, 1.0).asin() * r2d } else { 0.0 };
        PreviewCamera { position, pitch, yaw, roll, fov }
    }

    /// The camera looking from `eye` at `target` (yaw and pitch only).
    pub fn look_at(eye: V3, target: V3) -> PreviewCamera {
        let d = [target[0] - eye[0], target[1] - eye[1], target[2] - eye[2]];
        let len = ((d[0] * d[0] + d[1] * d[1]) + d[2] * d[2]).sqrt();
        let d = [d[0] / len, d[1] / len, d[2] / len];
        PreviewCamera::new(eye, -d[2].asin() * 180.0 / std::f32::consts::PI, d[1].atan2(d[0]) * 180.0 / std::f32::consts::PI)
    }
}

/// The 8 cb9 transforms of a view and its camera position (`sub_140564580`; off space = world − camPos).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ViewTransforms {
    pub wld_to_cam: M4,
    pub cam_to_off: M4,
    pub off_to_cam: M4,
    pub cam_to_clp: M4,
    pub cam_to_wld: M4,
    pub wld_to_clp: M4,
    pub off_to_clp: M4,
    pub clp_to_cam: M4,
    pub wld_camera_position: V3,
}

impl ViewTransforms {
    pub fn build(wld_to_cam: M4, cam_to_clp: M4) -> ViewTransforms {
        let cam_to_wld = inverse(&wld_to_cam);
        let cp = [cam_to_wld[3][0], cam_to_wld[3][1], cam_to_wld[3][2]];
        let to_off = translation([-cp[0], -cp[1], -cp[2]]);
        let from_off = translation([-(-cp[0]), -(-cp[1]), -(-cp[2])]);
        let wld_to_clp = mul(&wld_to_cam, &cam_to_clp);
        ViewTransforms {
            wld_to_cam,
            cam_to_off: mul(&cam_to_wld, &to_off),
            off_to_cam: mul(&from_off, &wld_to_cam),
            cam_to_clp,
            cam_to_wld,
            wld_to_clp,
            off_to_clp: mul(&from_off, &wld_to_clp),
            clp_to_cam: inverse(&cam_to_clp),
            wld_camera_position: cp,
        }
    }

    pub fn to_constants(&self) -> crate::constants::SceneTransforms {
        crate::constants::SceneTransforms {
            wld_to_cam: self.wld_to_cam,
            cam_to_off: self.cam_to_off,
            off_to_cam: self.off_to_cam,
            cam_to_clp: self.cam_to_clp,
            cam_to_wld: self.cam_to_wld,
            wld_to_clp: self.wld_to_clp,
            off_to_clp: self.off_to_clp,
            clp_to_cam: self.clp_to_cam,
        }
    }
}

/// The camera as APE's sun-shadow code sees it (`Camera_GetViewParms` output): raw origin, forward, left, up.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ShadowCamera {
    pub position: V3,
    pub forward: V3,
    pub left: V3,
    pub up: V3,
    pub tan_half_x: f32,
    pub tan_half_y: f32,
}

/// The main preview view: its axes, cb9 transforms and the view-dependent cb9 scalars.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PreviewView {
    pub origin: V3,
    pub forward: V3,
    pub right: V3,
    pub up: V3,
    pub tan_half_x: f32,
    pub tan_half_y: f32,
    pub transforms: ViewTransforms,
    /// cb9 `nearClip` (1).
    pub near_clip: f32,
    /// cb9 `farClipScale` (−0 for the infinite projection).
    pub far_clip_scale: f32,
    /// cb9 `viewSpaceScaleBias`: scene-desc constants, not the camera's.
    pub view_space_scale_bias: [f32; 4],
}

impl PreviewView {
    pub fn shadow_camera(&self) -> ShadowCamera {
        ShadowCamera {
            position: self.origin,
            forward: self.forward,
            left: [-self.right[0], -self.right[1], -self.right[2]],
            up: self.up,
            tan_half_x: self.tan_half_x,
            tan_half_y: self.tan_half_y,
        }
    }
}

/// 0.017453292 as the binary stores it.
fn deg2rad() -> f32 {
    f32::from_bits(0x3C8E_FA35)
}

/// BO3 `AngleVectors` (0x1402bf4c0): (forward, right, up).
pub fn angle_vectors(pitch: f32, yaw: f32, roll: f32) -> (V3, V3, V3) {
    let d = deg2rad();
    let (sy, cy) = ((yaw * d).sin(), (yaw * d).cos());
    let (sp, cp) = ((pitch * d).sin(), (pitch * d).cos());
    let (sr, cr) = ((roll * d).sin(), (roll * d).cos());
    let forward = [cp * cy, cp * sy, -sp];
    let srsp = sr * sp;
    let right = [cr * sy - srsp * cy, -cr * cy - srsp * sy, -sr * cp];
    let crsp = cr * sp;
    let up = [crsp * cy + sr * sy, crsp * sy - sr * cy, cr * cp];
    (forward, right, up)
}

/// The main view of a camera at a `width`×`height` target.
pub fn build_view(camera: &PreviewCamera, width: u32, height: u32) -> PreviewView {
    let (forward, right, up) = angle_vectors(camera.pitch, camera.yaw, camera.roll);
    // Camera_GetViewParms
    let tan_y = (camera.fov * deg2rad() * 0.5).tan() * 0.5625;
    let tan_x = width as f32 / height as f32 * tan_y;
    let left = [-right[0], -right[1], -right[2]];
    // 0x1403681b0: look-at(origin, forward, left, up) × Z-roll(0)
    let (sr, cr) = (0f32.sin(), 0f32.cos());
    let mut roll = IDENTITY;
    roll[1][0] = sr;
    roll[0][0] = cr;
    roll[1][1] = cr;
    roll[0][1] = -sr;
    let view = mul(&look_at(camera.position, forward, left, up), &roll);
    // Gfx_SetPerspectiveReversedInf(tanX, tanY)
    let mut proj = [[0.0f32; 4]; 4];
    proj[2][3] = 1.0;
    proj[3][2] = 1.0;
    proj[1][1] = 1.0 / tan_y;
    proj[0][0] = 1.0 / tan_x;
    let (near_clip, far_clip_scale) = near_far(&proj);
    // Gfx_BeginScene: viewSpaceScaleBias from scene desc +400 (1.0) / +404 (1.7777778).
    let (d400, d404) = (1f32, f32::from_bits(0x3FE3_8E39));
    let v11 = 1.0 / d400;
    let vssb = [d404 / v11 * 2.0, 1.0 / v11 * -2.0, d404 / v11, -(1.0 / v11)];
    PreviewView {
        origin: camera.position,
        forward,
        right,
        up,
        tan_half_x: tan_x,
        tan_half_y: tan_y,
        transforms: ViewTransforms::build(view, proj),
        near_clip,
        far_clip_scale,
        view_space_scale_bias: vssb,
    }
}

/// cb9 `nearClip` / `farClipScale` from camToClp (0x140605d80).
pub fn near_far(cam_to_clp: &M4) -> (f32, f32) {
    let (m22, m32) = (cam_to_clp[2][2], cam_to_clp[3][2]);
    let (v0, v1) = if cam_to_clp[0][3] == 0.0 && cam_to_clp[1][3] == 0.0 && cam_to_clp[2][3] == 0.0 {
        let v0 = (1.0 - m32) * m22;
        (v0, v0 - 1.0 / m22)
    } else {
        (1.0 / (1.0 - m22) * m32, -1.0 / m22 * m32)
    };
    (v0, 1.0 / (v1 - v0))
}

/// cb9 `exposure` (0x140145d5a): `powf(2, max(evMin, min(evMax, logf(P)·1.442695 + 3 + 2)) − 3)`.
pub fn exposure(probe_exposure: f32, ev_min: f32, ev_max: f32) -> f32 {
    let inv_ln2 = f32::from_bits(0x3FB8_AA3B);
    let mut x = probe_exposure.ln() * inv_ln2 + 3.0 + 2.0;
    if ev_max.partial_cmp(&x) != Some(std::cmp::Ordering::Greater) {
        x = ev_max;
    }
    let y = if ev_min > x { ev_min } else { x };
    2f32.powf(y - 3.0)
}

/// cb9 `skyRotation`: angle = atan2f(sun.y, sun.x) + the scene desc's sky offset (0 in the preview).
pub fn sky_rotation(sun_dir: V3, offset: f32) -> [f32; 2] {
    let a = sun_dir[1].atan2(sun_dir[0]) + offset;
    [a.sin(), a.cos()]
}


#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ap_rnd_20_the_default_view_is_reversed_z_infinite_with_near_one() {
        let v = build_view(&PreviewCamera::default(), 1600, 861);
        assert_eq!(v.near_clip, 1.0);
        assert_eq!(v.far_clip_scale.to_bits(), (-0.0f32).to_bits());
        assert_eq!(v.view_space_scale_bias[1], -2.0);
        assert!((v.view_space_scale_bias[0] - 3.555_555_6).abs() < 1e-6);
        // Camera position recovered from the view (1–2 ulp off the raw origin).
        let p = v.transforms.wld_camera_position;
        assert!((p[0] + 200.0).abs() < 1e-3 && p[1].abs() < 1e-3 && (p[2] - 80.0).abs() < 1e-3, "{p:?}");
    }

    #[test]
    fn exposure_follows_the_led_formula() {
        // Morning: P = 442.31485, EV clamp −32..31 → 2^(log2 P + 5 − 3) = 4P.
        let e = exposure(442.314_85, -32.0, 31.0);
        assert!((e / (4.0 * 442.314_85) - 1.0).abs() < 1e-5, "{e}");
    }
}
