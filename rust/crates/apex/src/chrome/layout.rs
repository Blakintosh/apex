//! How the window's width and height are shared out (AP-SHELL-24, -25, -26, -28, AP-SET-10, AP-SET-11): the pure
//! arithmetic of 0.4.4's `MainWindow.ApplyLayout`, so the rules are tested without a window.
//!
//! The window is the sidebar (the Explorer, or its 44 px strip), a 6 px gutter, and the card (margin 8 on the right,
//! a 1 px border each side) holding the editor, an 8 px hairline splitter and the right column.

use ap_files::settings::{EXPLORER_WIDTH_RANGE, RIGHT_COLUMN_WIDTH_RANGE};

/// The smallest the window goes, and the size a first run opens at, centred (AP-SHELL-01, AP-SET-11).
pub const MIN_WINDOW: (f32, f32) = (1100.0, 640.0);
pub const FIRST_RUN: (f32, f32) = (1600.0, 1000.0);

/// The Explorer's narrowest.
pub const EXPLORER_MIN: f32 = EXPLORER_WIDTH_RANGE.0 as f32;
/// The editor always keeps this much.
pub const EDITOR_MIN: f32 = 420.0;
/// The right column's range.
pub const RIGHT_MIN: f32 = RIGHT_COLUMN_WIDTH_RANGE.0 as f32;
pub const RIGHT_MAX: f32 = RIGHT_COLUMN_WIDTH_RANGE.1 as f32;
/// In the Preview layout the editor keeps at most this much (and at least [`EDITOR_MIN`]); the preview takes the rest.
pub const EDITOR_PREVIEW_MAX: f32 = 760.0;
/// The gutter between the sidebar and the card: none, they meet at the splitter's hairline (Titanium's sharp look).
pub const GUTTER: f32 = 0.0;
/// The card's left border: it runs to the window's right edge, its right border just outside it.
pub const CARD_CHROME: f32 = 1.0;
/// The Explorer folded to its strip.
pub const COLLAPSED: f32 = 44.0;
/// What the right column's splitter takes in the row: nothing, it lies over the seam (`titanium::workspace::seam`).
pub const HANDLE: f32 = 0.0;
/// The preview's row when there is nothing to render: its header.
pub const PREVIEW_FOLDED: f32 = 36.0;
/// The shortest the preview is dragged to; the Inspector keeps as much.
pub const PREVIEW_MIN: f32 = 120.0;
/// The top row of the card (tabs, command box, chips).
pub const TOP_ROW: f32 = 44.0;

/// What the layout is worked out from.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Inputs {
    /// The window's width.
    pub window: f32,
    /// The Explorer is showing (not folded, not tucked away by the Preview layout).
    pub explorer_shown: bool,
    /// The Explorer's saved width.
    pub explorer_saved: f64,
    /// A right column is showing (a preview or the Inspector, beside an open asset).
    pub right_shown: bool,
    /// The right column's saved width.
    pub right_saved: f64,
    /// The Preview layout: the preview takes the room beside a capped editor.
    pub preview_layout: bool,
}

/// What each part gets.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Fit {
    /// The sidebar column: the Explorer's width, or the strip's.
    pub sidebar: f32,
    /// The right column's width (0 when there is none).
    pub right: f32,
    /// The editor's width.
    pub editor: f32,
}

fn clamp(value: f64, range: (f64, f64)) -> f32 {
    value.clamp(range.0, range.1) as f32
}

/// The widths for `i` (AP-SHELL-24, -25): the saved widths, shrunk until the editor keeps [`EDITOR_MIN`], the right
/// column first and then the Explorer. In the Preview layout the editor takes 760 at most and the preview the rest.
/// Run again on every width change; the result is never saved.
pub fn fit(i: &Inputs) -> Fit {
    let mut explorer = clamp(i.explorer_saved, (f64::from(EXPLORER_MIN), ap_files::settings::EXPLORER_WIDTH_RANGE.1));
    let mut right = if i.preview_layout { RIGHT_MIN } else { clamp(i.right_saved, (f64::from(RIGHT_MIN), f64::from(RIGHT_MAX))) };
    let handle = if i.right_shown { HANDLE } else { 0.0 };
    let side = |explorer: f32| if i.explorer_shown { explorer } else { COLLAPSED };
    let mut over = side(explorer) + GUTTER + CARD_CHROME + EDITOR_MIN + if i.right_shown { right + handle } else { 0.0 } - i.window;
    if over > 0.0 && i.right_shown && !i.preview_layout {
        let take = over.min(right - RIGHT_MIN);
        right -= take;
        over -= take;
    }
    if over > 0.0 && i.explorer_shown {
        explorer -= over.min(explorer - EXPLORER_MIN);
    }
    let sidebar = side(explorer);
    let rest = i.window - sidebar - GUTTER - CARD_CHROME;
    if i.preview_layout && i.right_shown {
        let editor = (rest - RIGHT_MIN - handle).clamp(EDITOR_MIN, EDITOR_PREVIEW_MAX);
        let right = (rest - handle - editor).max(RIGHT_MIN);
        return Fit { sidebar, right, editor };
    }
    let right = if i.right_shown { right } else { 0.0 };
    Fit { sidebar, right, editor: (rest - right - handle).max(EDITOR_MIN) }
}

/// What the Explorer's splitter may make its width: the saved range, and no more than leaves the editor its minimum
/// beside a right column `right` wide (0 for none).
pub fn explorer_limits(window: f32, right: f32) -> (f32, f32) {
    let handle = if right > 0.0 { HANDLE } else { 0.0 };
    let max = (window - EDITOR_MIN - GUTTER - CARD_CHROME - right - handle).max(EXPLORER_MIN);
    (EXPLORER_MIN, (ap_files::settings::EXPLORER_WIDTH_RANGE.1 as f32).min(max))
}

/// What the right column's splitter, and the corner grip's width, may make the column: 280 to 900, and no more than
/// leaves the editor its minimum (`body − 421`, as the one pixel the splitter's own line takes).
pub fn right_limits(body: f32) -> (f32, f32) {
    (RIGHT_MIN, RIGHT_MAX.min((body - EDITOR_MIN - 1.0).max(RIGHT_MIN)))
}

/// What the preview's height may be in a column `column` high: 120 to the column less the Inspector's 120.
pub fn preview_limits(column: f32) -> (f32, f32) {
    (PREVIEW_MIN, (column - PREVIEW_MIN).max(PREVIEW_MIN))
}

/// The splitters that save a size.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Splitter {
    Explorer,
    Right,
    PreviewHeight,
}

/// Whether a drag of `splitter` is saved (AP-SET-10): only the splitter that set a size saves it, the Explorer's only
/// while the Explorer shows, the right column's only in the Edit layout, and the preview's height only there with a
/// preview to size.
pub fn may_save(splitter: Splitter, edit_layout: bool, explorer_shown: bool, has_preview: bool) -> bool {
    match splitter {
        Splitter::Explorer => explorer_shown,
        Splitter::Right => edit_layout,
        Splitter::PreviewHeight => edit_layout && has_preview,
    }
}

/// What the right column holds (AP-SHELL-26).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Right {
    /// Nothing open, or nothing to put in it: the column is gone.
    Hidden,
    /// An xanim's properties panel, whose preview is in the editor.
    Properties,
    /// A recoil preview taking the whole column; the Inspector steps aside.
    PreviewOnly,
    /// The Inspector taking the whole column (the preview floats or is switched off).
    InspectorOnly,
    /// The preview over the Inspector, with its splitter; `folded` when there is nothing to render (a 36 px row).
    Both { folded: bool },
}

/// The column's contents (AP-SHELL-26) from what the app knows.
#[allow(clippy::fn_params_excessive_bools, reason = "the layout's facts, named at the call")]
pub fn right_contents(has_asset: bool, anim: bool, inspector: bool, docked: bool, has_preview: bool, recoil: bool) -> Right {
    if !has_asset {
        return Right::Hidden;
    }
    if anim {
        return if inspector { Right::Properties } else { Right::Hidden };
    }
    let inspector = inspector && !(docked && recoil);
    match (docked, inspector) {
        (false, false) => Right::Hidden,
        (true, false) => Right::PreviewOnly,
        (false, true) => Right::InspectorOnly,
        (true, true) => Right::Both { folded: !has_preview },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn inputs(window: f32) -> Inputs {
        Inputs { window, explorer_shown: true, explorer_saved: 248.0, right_shown: true, right_saved: 352.0, preview_layout: false }
    }

    #[test]
    fn ap_shell_01_the_window_opens_1600_by_1000_and_never_below_1100_by_640() {
        assert_eq!(FIRST_RUN, (1600.0, 1000.0));
        assert_eq!(MIN_WINDOW, (1100.0, 640.0));
    }

    #[test]
    fn ap_shell_24_a_wide_window_keeps_the_saved_widths() {
        let f = fit(&inputs(1600.0));
        assert_eq!((f.sidebar, f.right), (248.0, 352.0));
        assert_eq!(f.editor, 1600.0 - 248.0 - GUTTER - CARD_CHROME - 352.0 - HANDLE);
    }

    #[test]
    fn ap_shell_24_the_right_column_shrinks_first_then_the_explorer() {
        // 1100 wide: 248 + 0 + 1 + 420 + 352 = 1021, so it fits.
        assert_eq!(fit(&inputs(1100.0)).right, 352.0);
        // 1000: 21 over; the right column gives 21 and the Explorer is untouched.
        let f = fit(&inputs(1000.0));
        assert_eq!((f.sidebar, f.right, f.editor), (248.0, 331.0, 420.0));
        // 900: 144 over; the right column can only give 72 (to 280), the Explorer the other 72.
        let f = fit(&inputs(900.0));
        assert_eq!((f.sidebar, f.right, f.editor), (220.0, 280.0, 420.0));
        // Never below the minimums, however small the window; the editor then overflows its room.
        let f = fit(&inputs(500.0));
        assert_eq!((f.sidebar, f.right), (220.0, 280.0));
    }

    #[test]
    fn ap_shell_24_a_folded_explorer_is_44_and_not_shrunk() {
        let f = fit(&Inputs { explorer_shown: false, ..inputs(800.0) });
        assert_eq!(f.sidebar, 44.0);
        assert_eq!(f.right, 800.0 - 44.0 - GUTTER - CARD_CHROME - 420.0 - HANDLE);
    }

    #[test]
    fn ap_shell_24_with_no_right_column_there_is_no_handle() {
        let f = fit(&Inputs { right_shown: false, ..inputs(1300.0) });
        assert_eq!((f.right, f.editor), (0.0, 1300.0 - 248.0 - GUTTER - CARD_CHROME));
    }

    #[test]
    fn ap_shell_25_the_preview_layout_caps_the_editor_at_760() {
        let f = fit(&Inputs { preview_layout: true, explorer_shown: false, ..inputs(1600.0) });
        assert_eq!(f.sidebar, 44.0);
        assert_eq!(f.editor, 760.0);
        assert_eq!(f.right, 1600.0 - 44.0 - GUTTER - CARD_CHROME - 760.0 - HANDLE);
        // Narrower: the editor gives way, down to 420, and the preview to its 280.
        let f = fit(&Inputs { preview_layout: true, explorer_shown: false, ..inputs(1000.0) });
        assert_eq!(f.editor, 1000.0 - 44.0 - GUTTER - CARD_CHROME - 280.0 - HANDLE);
        let f = fit(&Inputs { preview_layout: true, explorer_shown: false, ..inputs(760.0) });
        assert_eq!((f.editor, f.right), (760.0 - 44.0 - GUTTER - CARD_CHROME - 280.0 - HANDLE, 280.0));
    }

    #[test]
    fn ap_shell_28_the_grip_and_splitter_limits() {
        // 280 to min(900, body - 421).
        assert_eq!(right_limits(1000.0), (280.0, 579.0));
        assert_eq!(right_limits(2000.0), (280.0, 900.0));
        assert_eq!(right_limits(600.0), (280.0, 280.0));
        // 120 to the column less 120, and never inverted.
        assert_eq!(preview_limits(700.0), (120.0, 580.0));
        assert_eq!(preview_limits(200.0), (120.0, 120.0));
        // The Explorer keeps the editor 420 beside the right column.
        assert_eq!(explorer_limits(1100.0, 300.0), (220.0, 1100.0 - 420.0 - GUTTER - CARD_CHROME - 300.0 - HANDLE));
        assert_eq!(explorer_limits(3000.0, 0.0), (220.0, 600.0));
    }

    #[test]
    fn ap_set_10_a_size_is_saved_by_its_own_splitter_in_its_own_layout() {
        use Splitter::{Explorer, PreviewHeight, Right};
        assert!(may_save(Explorer, true, true, true));
        assert!(!may_save(Explorer, true, false, true));
        assert!(may_save(Right, true, true, false));
        assert!(!may_save(Right, false, true, true), "the Preview layout's widths are the preview's, not the column's");
        assert!(may_save(PreviewHeight, true, true, true));
        assert!(!may_save(PreviewHeight, true, true, false), "no preview, no height to save");
        assert!(!may_save(PreviewHeight, false, true, true));
    }

    #[test]
    fn ap_shell_26_the_right_column_by_case() {
        // (has_asset, anim, inspector, docked, has_preview, recoil)
        assert_eq!(right_contents(false, false, true, true, true, false), Right::Hidden);
        assert_eq!(right_contents(true, true, true, false, false, false), Right::Properties);
        assert_eq!(right_contents(true, true, false, false, false, false), Right::Hidden);
        assert_eq!(right_contents(true, false, true, true, true, true), Right::PreviewOnly);
        assert_eq!(right_contents(true, false, true, false, false, false), Right::InspectorOnly, "a floating preview gives the column to the Inspector");
        assert_eq!(right_contents(true, false, true, true, false, false), Right::Both { folded: true });
        assert_eq!(right_contents(true, false, true, true, true, false), Right::Both { folded: false });
        assert_eq!(right_contents(true, false, false, true, true, false), Right::PreviewOnly);
        assert_eq!(right_contents(true, false, false, false, false, false), Right::Hidden);
    }
}
