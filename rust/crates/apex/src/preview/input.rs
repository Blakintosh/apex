//! What the pointer, wheel and keys do to a preview's camera (C# `ToolsGfxPreviewViewport`, AP-PREV-35, -39): pure,
//! from a viewport event and whether the camera looks through the rig's tag.

use ap_render::camera::{OrbitCamera, wheel_fov};
use titanium::actions::gpui::MouseButton;
use viewport::{ViewportInput, ViewportInputKind};

/// What an event asks of the camera.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum CameraAction {
    Orbit(f32, f32),
    Pan(f32, f32),
    DragZoom(f32),
    Wheel(f32),
    Sun(f32, f32),
    /// Back to APE's framing (double-click, F).
    Frame,
    /// First person: the wheel's new `cg_fov`.
    Fov(f64),
}

/// The action for `e`. Looking through the tag, orbit, pan and zoom do nothing and the wheel changes the FOV (5° a
/// notch, wheel up narrows). Shift or Ctrl + left drag turns the sun either way.
pub fn action(e: &ViewportInput, looks_from_tag: bool, fov: f64) -> Option<CameraAction> {
    let m = e.modifiers;
    match &e.kind {
        ViewportInputKind::Down { button: MouseButton::Left, click_count: 2 } => Some(CameraAction::Frame),
        ViewportInputKind::Move { delta, dragging: Some(button) } => {
            let (dx, dy) = (f32::from(delta.x), f32::from(delta.y));
            match button {
                MouseButton::Left if m.shift || m.control => Some(CameraAction::Sun(dx, dy)),
                _ if looks_from_tag => None,
                MouseButton::Left => Some(CameraAction::Orbit(dx, dy)),
                MouseButton::Right if m.alt => Some(CameraAction::DragZoom(dy)),
                MouseButton::Right | MouseButton::Middle => Some(CameraAction::Pan(dx, dy)),
                _ => None,
            }
        }
        ViewportInputKind::Wheel { lines, .. } if *lines != 0.0 => {
            if looks_from_tag {
                Some(CameraAction::Fov(wheel_fov(fov, f64::from(*lines))))
            } else {
                Some(CameraAction::Wheel(*lines))
            }
        }
        ViewportInputKind::Key(k) if k.keystroke.key == "f" && !k.keystroke.modifiers.modified() => Some(CameraAction::Frame),
        _ => None,
    }
}

/// Applies a camera action (all but `Frame` and `Fov`, which the pane handles). `state_sun` is the lighting state's
/// sun (pitch, yaw).
pub fn apply(camera: &mut OrbitCamera, action: CameraAction, state_sun: Option<(f32, f32)>) {
    match action {
        CameraAction::Orbit(dx, dy) => camera.orbit(dx, dy),
        CameraAction::Pan(dx, dy) => camera.pan(dx, dy),
        CameraAction::DragZoom(dy) => camera.drag_zoom(dy),
        CameraAction::Wheel(n) => camera.wheel(n),
        CameraAction::Sun(dx, dy) => camera.drag_sun(dx, dy, state_sun),
        CameraAction::Frame | CameraAction::Fov(_) => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use titanium::actions::gpui::{Modifiers, point};

    fn input(kind: ViewportInputKind, modifiers: Modifiers) -> ViewportInput {
        ViewportInput { kind, position: point(0.0.into(), 0.0.into()), modifiers }
    }

    fn drag(button: MouseButton, modifiers: Modifiers) -> ViewportInput {
        input(ViewportInputKind::Move { delta: point(3.0.into(), 4.0.into()), dragging: Some(button) }, modifiers)
    }

    #[test]
    fn ap_prev_39_drags_map_to_orbit_pan_zoom_and_the_sun() {
        let none = Modifiers::default();
        assert_eq!(action(&drag(MouseButton::Left, none), false, 65.), Some(CameraAction::Orbit(3., 4.)));
        assert_eq!(action(&drag(MouseButton::Right, none), false, 65.), Some(CameraAction::Pan(3., 4.)));
        assert_eq!(action(&drag(MouseButton::Middle, none), false, 65.), Some(CameraAction::Pan(3., 4.)));
        let alt = Modifiers { alt: true, ..none };
        assert_eq!(action(&drag(MouseButton::Right, alt), false, 65.), Some(CameraAction::DragZoom(4.)));
        let shift = Modifiers { shift: true, ..none };
        assert_eq!(action(&drag(MouseButton::Left, shift), false, 65.), Some(CameraAction::Sun(3., 4.)));
        let double = input(ViewportInputKind::Down { button: MouseButton::Left, click_count: 2 }, none);
        assert_eq!(action(&double, false, 65.), Some(CameraAction::Frame));
    }

    #[test]
    fn ap_prev_35_through_the_tag_the_camera_holds_and_the_wheel_is_the_fov() {
        let none = Modifiers::default();
        assert_eq!(action(&drag(MouseButton::Left, none), true, 65.), None);
        assert_eq!(action(&drag(MouseButton::Right, none), true, 65.), None);
        let shift = Modifiers { shift: true, ..none };
        assert_eq!(action(&drag(MouseButton::Left, shift), true, 65.), Some(CameraAction::Sun(3., 4.)));
        let up = input(ViewportInputKind::Wheel { lines: 1., pixels: point(0.0.into(), 0.0.into()) }, none);
        assert_eq!(action(&up, true, 90.), Some(CameraAction::Fov(85.)));
        assert_eq!(action(&up, true, 65.), Some(CameraAction::Fov(65.)));
        assert_eq!(action(&up, false, 90.), Some(CameraAction::Wheel(1.)));
    }
}
