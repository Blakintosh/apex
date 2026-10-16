//! Pane visibility, sizes and focus order (AP-SHELL-23, AP-SHELL-24, AP-WIN-17, AP-CMD-38). The Explorer's width and
//! visibility are kept in `ui.json` (`ExplorerWidth`, `ExplorerVisible`); the Inspector's visibility is the
//! workbench's (`InspectorVisible`).

use ap_files::settings::EXPLORER_WIDTH_RANGE;

/// The editor always keeps this much width (AP-SHELL-24).
pub const EDITOR_MIN: f32 = 420.0;
/// The gutters and card margins around the three columns: 6 + 10 + 8.
pub const CHROME: f32 = 24.0;

/// A pane F6 moves between.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pane {
    Explorer,
    Editor,
}

/// The pane F6 (`forward`) or Shift+F6 goes to from `current` (none focused yet starts at the first or last), among
/// the panes that are showing; wraps around.
pub fn next_pane(current: Option<Pane>, forward: bool, showing: &[Pane]) -> Option<Pane> {
    if showing.is_empty() {
        return None;
    }
    let at = current.and_then(|c| showing.iter().position(|p| *p == c));
    let to = match (at, forward) {
        (None, true) => 0,
        (None, false) => showing.len() - 1,
        (Some(i), true) => (i + 1) % showing.len(),
        (Some(i), false) => (i + showing.len() - 1) % showing.len(),
    };
    showing.get(to).copied()
}

/// The Explorer's width as shown: the saved width within its range, shrunk so the editor keeps [`EDITOR_MIN`] beside
/// the `right` column (0 when there is none) in a window `window` wide (AP-SHELL-24). Re-fitted on every width change.
pub fn explorer_width(saved: f64, window: f32, right: f32) -> f32 {
    let (min, max) = (EXPLORER_WIDTH_RANGE.0 as f32, EXPLORER_WIDTH_RANGE.1 as f32);
    let wanted = (saved as f32).clamp(min, max);
    let room = window - EDITOR_MIN - CHROME - right;
    wanted.min(room.max(min))
}

/// What a drag may make the width: the saved range, and no more than leaves the editor its minimum.
pub fn drag_limits(window: f32, right: f32) -> (f32, f32) {
    let (min, max) = (EXPLORER_WIDTH_RANGE.0 as f32, EXPLORER_WIDTH_RANGE.1 as f32);
    (min, max.min((window - EDITOR_MIN - CHROME - right).max(min)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ap_win_17_f6_walks_the_showing_panes_and_wraps() {
        let both = [Pane::Explorer, Pane::Editor];
        assert_eq!(next_pane(None, true, &both), Some(Pane::Explorer));
        assert_eq!(next_pane(None, false, &both), Some(Pane::Editor));
        assert_eq!(next_pane(Some(Pane::Explorer), true, &both), Some(Pane::Editor));
        assert_eq!(next_pane(Some(Pane::Editor), true, &both), Some(Pane::Explorer));
        assert_eq!(next_pane(Some(Pane::Explorer), false, &both), Some(Pane::Editor));
        // A hidden pane is skipped: only the editor shows.
        assert_eq!(next_pane(Some(Pane::Explorer), true, &[Pane::Editor]), Some(Pane::Editor));
        assert_eq!(next_pane(Some(Pane::Editor), true, &[]), None);
    }

    #[test]
    fn ap_shell_24_the_editor_keeps_420() {
        // Plenty of room: the saved width.
        assert!((explorer_width(248.0, 1600.0, 300.0) - 248.0).abs() < f32::EPSILON);
        // A wide saved width is shrunk to leave the editor 420 beside the right column.
        assert!((explorer_width(500.0, 1100.0, 300.0) - 356.0).abs() < f32::EPSILON);
        // Never below the range's minimum, however small the window.
        assert!((explorer_width(248.0, 600.0, 300.0) - 220.0).abs() < f32::EPSILON);
        // Out-of-range saved widths are clamped first.
        assert!((explorer_width(10.0, 1600.0, 0.0) - 220.0).abs() < f32::EPSILON);
        assert_eq!(drag_limits(1100.0, 300.0), (220.0, 356.0));
    }
}
