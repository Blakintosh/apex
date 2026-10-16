//! The preview pane's camera (C# `ToolsGfxPreviewViewport`, AP-PREV-35/36/38/39): APE's framing, then orbit, pan,
//! zoom and sun drags with the GL viewport's controls, and the first-person FOV as `cg_fov`. Pure state: the app maps
//! its input onto these calls and pushes [`OrbitCamera::camera`] to the renderer.

use crate::scene::{PreviewCamera, angle_vectors};

/// The degrees one pixel of drag turns (the GL viewport's 0.01 rad/px).
pub const DEG_PER_PIXEL: f32 = 0.572_957_8;
pub const DEFAULT_PITCH: f32 = 22.5;
/// The game's `cg_fov` range and the wheel's step through it.
pub const MIN_FOV: f64 = 65.0;
pub const MAX_FOV: f64 = 120.0;
pub const FOV_STEP: f64 = 5.0;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct OrbitCamera {
    pub target: [f32; 3],
    /// APE angles: pitch + looks down, yaw 0 looks along +X.
    pub yaw: f32,
    pub pitch: f32,
    pub distance: f32,
    /// The framed radius: zoom stays within 0.15–25 of it.
    pub radius: f32,
    /// A user sun rotation replacing the state's (degrees).
    pub sun_pitch: Option<f32>,
    pub sun_yaw: Option<f32>,
}

impl Default for OrbitCamera {
    fn default() -> Self {
        OrbitCamera { target: [0.0; 3], yaw: 0.0, pitch: DEFAULT_PITCH, distance: 100.0, radius: 1.0, sun_pitch: None, sun_yaw: None }
    }
}

impl OrbitCamera {
    /// APE's framing: the bounds' centre at `radius / tanHalfFovY`, 22.5° down, yaw 0, radius = |max − min| / 2 (at
    /// least 0.01). Resets the sun.
    pub fn framed(min: [f32; 3], max: [f32; 3]) -> OrbitCamera {
        let target = [0, 1, 2].map(|i| (min[i] + max[i]) * 0.5);
        let d = [0, 1, 2].map(|i| max[i] - min[i]);
        let radius = ((((d[0] * d[0] + d[1] * d[1]) + d[2] * d[2]).sqrt()) * 0.5).max(0.01);
        OrbitCamera { target, yaw: 0.0, pitch: DEFAULT_PITCH, distance: radius / PreviewCamera::default().tan_half_fov_y(), radius, sun_pitch: None, sun_yaw: None }
    }

    /// The renderer's camera: at `target − forward · distance`.
    pub fn camera(&self) -> PreviewCamera {
        let (forward, _, _) = angle_vectors(self.pitch, self.yaw, 0.0);
        PreviewCamera::new([0, 1, 2].map(|i| self.target[i] - forward[i] * self.distance), self.pitch, self.yaw)
    }

    /// Left drag: yaw −dx, pitch +dy, pitch within ±89°.
    pub fn orbit(&mut self, dx: f32, dy: f32) {
        self.yaw -= dx * DEG_PER_PIXEL;
        self.pitch = (self.pitch + dy * DEG_PER_PIXEL).clamp(-89.0, 89.0);
    }

    /// Right or middle drag: along the view's right and up by distance · 0.0016 per pixel.
    pub fn pan(&mut self, dx: f32, dy: f32) {
        let (_, right, up) = angle_vectors(self.pitch, self.yaw, 0.0);
        let s = self.distance * 0.0016;
        for i in 0..3 {
            self.target[i] += right[i] * (-dx * s) + up[i] * (dy * s);
        }
    }

    /// The wheel: ×0.86 per notch (positive = in).
    pub fn wheel(&mut self, notches: f32) {
        self.distance = (self.distance * 0.86f32.powf(notches)).clamp(self.radius * 0.15, self.radius * 25.0);
    }

    /// Alt + right drag: ×1.005^dy.
    pub fn drag_zoom(&mut self, dy: f32) {
        self.distance = (self.distance * 1.005f32.powf(dy)).clamp(self.radius * 0.15, self.radius * 25.0);
    }

    /// Shift or Ctrl + left drag: the sun's yaw −dx and pitch +dy, from the state's sun (pitch 45 when there's none).
    pub fn drag_sun(&mut self, dx: f32, dy: f32, state_sun: Option<(f32, f32)>) {
        let (p, y) = state_sun.unwrap_or((45.0, 0.0));
        self.sun_yaw = Some(self.sun_yaw.unwrap_or(y) - dx * DEG_PER_PIXEL);
        self.sun_pitch = Some(self.sun_pitch.unwrap_or(p) + dy * DEG_PER_PIXEL);
    }
}

/// A `cg_fov` (horizontal degrees at 4:3, Hor+) as the renderer's FOV, whose tangent is taken against 16:9: the same
/// vertical FOV, `2·atan(tan(cg/2)·0.75/0.5625)`, cg clamped 1–170.
pub fn preview_fov(cg_fov: f64) -> f32 {
    let half = cg_fov.clamp(1.0, 170.0) * std::f64::consts::PI / 360.0;
    (2.0 * (half.tan() * 0.75 / 0.5625).atan() * 180.0 / std::f64::consts::PI) as f32
}

/// The wheel in first person: 5° a notch, wheel up narrows, within the `cg_fov` range.
pub fn wheel_fov(cg_fov: f64, notches: f64) -> f64 {
    (cg_fov - notches.signum() * FOV_STEP).round().clamp(MIN_FOV, MAX_FOV)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ap_prev_38_framing_is_apes() {
        let c = OrbitCamera::framed([-10.0, -10.0, -10.0], [10.0, 10.0, 10.0]);
        assert_eq!((c.yaw, c.pitch, c.target), (0.0, 22.5, [0.0; 3]));
        assert!((c.radius - 300f32.sqrt()).abs() < 1e-4);
        assert!((c.distance - c.radius / PreviewCamera::default().tan_half_fov_y()).abs() < 1e-3);
    }

    #[test]
    fn ap_prev_39_drags_and_zoom_limits() {
        let mut c = OrbitCamera::framed([0.0; 3], [2.0, 0.0, 0.0]);
        c.orbit(10.0, 1000.0);
        assert_eq!(c.pitch, 89.0);
        assert!((c.yaw + 5.729_578).abs() < 1e-4);
        for _ in 0..100 {
            c.wheel(1.0);
        }
        assert_eq!(c.distance, c.radius * 0.15);
        c.drag_sun(0.0, 0.0, None);
        assert_eq!(c.sun_pitch, Some(45.0));
    }

    #[test]
    fn ap_prev_36_cg_fov_keeps_the_vertical_fov() {
        let f = preview_fov(65.0);
        // tan(f/2)·0.5625 == tan(65/2)·0.75
        let a = (f64::from(f) / 2.0).to_radians().tan() * 0.5625;
        let b = (65f64 / 2.0).to_radians().tan() * 0.75;
        assert!((a - b).abs() < 1e-6);
        assert_eq!(wheel_fov(65.0, 1.0), 65.0);
        assert_eq!(wheel_fov(100.0, -1.0), 105.0);
    }
}
