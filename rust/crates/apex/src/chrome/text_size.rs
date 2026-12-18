//! Text size (issue #1): the whole UI zoomed on top of Windows' display scale (100% to 150%), as a higher DPI would,
//! so text, controls and hit areas grow together and stay crisp. The zoom lives in the patched Windows platform
//! (`vendor/gpui_platform_windows`); the choice is saved as `TextSize` in ui.json.

use titanium::prelude::*;

/// The sizes offered, in percent.
pub const STEPS: [u32; 4] = [100, 115, 130, 150];

/// `percent` as a zoom, kept to the offered range.
pub fn zoom_of(percent: u32) -> f32 {
    #[allow(clippy::cast_precision_loss, reason = "a percentage")]
    let zoom = percent.clamp(STEPS[0], STEPS[STEPS.len() - 1]) as f32 / 100.0;
    zoom
}

/// The step after (`up`) or before `percent`; the same at either end.
pub fn step(percent: u32, up: bool) -> u32 {
    if up {
        STEPS.iter().copied().find(|&s| s > percent).unwrap_or(STEPS[STEPS.len() - 1])
    } else {
        STEPS.iter().rev().copied().find(|&s| s < percent).unwrap_or(STEPS[0])
    }
}

/// The saved size, before any window opens.
pub fn apply_saved(cx: &App) {
    gpui_windows::zoom::set(zoom_of(crate::persist::settings::snapshot(cx).text_size));
}

/// Changes the size: saved, and every open window (the pop-out preview too) lays out again at once.
pub fn set(percent: u32, cx: &mut App) {
    let percent = percent.clamp(STEPS[0], STEPS[STEPS.len() - 1]);
    if let Some(s) = crate::persist::settings::get(cx) {
        s.update(cx, |s, _| s.update(|u| u.text_size = percent));
    }
    gpui_windows::zoom::set(zoom_of(percent));
    // After the update this runs in (a menu or a key in the main window): a window being updated can't be read.
    cx.defer(|cx| {
        for handle in cx.windows() {
            if let Ok(hwnd) = handle.update(cx, |_, window, _| viewport::window_hwnd(window))
                && hwnd != 0
            {
                gpui_windows::zoom::apply(hwnd);
            }
        }
    });
}

/// The saved size, in percent.
pub fn current(cx: &App) -> u32 {
    crate::persist::settings::snapshot(cx).text_size
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn issue_1_text_size_steps_through_the_offered_sizes_and_stops_at_the_ends() {
        assert_eq!(step(100, true), 115);
        assert_eq!(step(130, true), 150);
        assert_eq!(step(150, true), 150);
        assert_eq!(step(115, false), 100);
        assert_eq!(step(100, false), 100);
        assert_eq!(step(120, false), 115, "between steps: down to the one below");
        assert!((zoom_of(115) - 1.15).abs() < 1e-6);
        assert!((zoom_of(500) - 1.5).abs() < 1e-6, "kept to the range");
    }
}
