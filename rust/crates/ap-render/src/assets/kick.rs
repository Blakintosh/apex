//! A recoil offset for one frame of a viewmodel preview (C# `PreviewKick`), in the engine's units and signs
//! (docs/plugin-abi/apex_sim.h): angles pitch, yaw, roll in degrees (negative pitch up, positive yaw left); origins in
//! inches along x forward, y left, z up. View angles/origin move the camera and the viewmodel together; gun
//! angles/origin move only the viewmodel, about its own origin.

use crate::constants::M4;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Kick {
    pub view_angles: [f32; 3],
    pub view_origin: [f32; 3],
    pub gun_angles: [f32; 3],
    pub gun_origin: [f32; 3],
}

impl Kick {
    pub fn is_zero(&self) -> bool {
        *self == Kick::default()
    }

    pub fn moves_view(&self) -> bool {
        self.view_angles != [0.0; 3] || self.view_origin != [0.0; 3]
    }

    /// The view's move (row vectors).
    pub fn view(&self) -> M4 {
        transform(self.view_angles, self.view_origin)
    }

    /// The viewmodel's own move within the view.
    pub fn gun(&self) -> M4 {
        transform(self.gun_angles, self.gun_origin)
    }
}

/// A rigid transform from engine angles: rows the rotated forward, left and up axes (AngleVectors, left = −right),
/// translation `origin`. Pitch −5 turns +X up, yaw +5 turns it left (+Y).
pub fn transform(angles: [f32; 3], origin: [f32; 3]) -> M4 {
    let d2r = std::f32::consts::PI / 180.0;
    let (sp, cp) = ((angles[0] * d2r).sin(), (angles[0] * d2r).cos());
    let (sy, cy) = ((angles[1] * d2r).sin(), (angles[1] * d2r).cos());
    let (sr, cr) = ((angles[2] * d2r).sin(), (angles[2] * d2r).cos());
    let forward = [cp * cy, cp * sy, -sp];
    let right = [-sr * sp * cy + cr * sy, -sr * sp * sy - cr * cy, -sr * cp];
    let up = [cr * sp * cy + sr * sy, cr * sp * sy - sr * cy, cr * cp];
    [
        [forward[0], forward[1], forward[2], 0.0],
        [-right[0], -right[1], -right[2], 0.0],
        [up[0], up[1], up[2], 0.0],
        [origin[0], origin[1], origin[2], 1.0],
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ap_prev_67_negative_pitch_turns_forward_up_positive_yaw_left() {
        let up = transform([-5.0, 0.0, 0.0], [0.0; 3]);
        assert!(up[0][2] > 0.0);
        let left = transform([0.0, 5.0, 0.0], [0.0; 3]);
        assert!(left[0][1] > 0.0);
        assert!(Kick::default().is_zero());
    }
}
