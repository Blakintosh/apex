//! How the window's width and height are shared out (AP-SHELL-24, -25, -26, -28, AP-SET-10, AP-SET-11): pure
//! arithmetic, so the rules are tested without a window.
//!
//! The window is laid out as APE lays out its own: a left column holding the Preview over the asset list over the
//! Filters, then the card (a 1 px border on its left) holding the open assets' tabs and the editor, with the status bar
//! across the foot. An xanim's editor adds its properties panel on the card's right. Every part has a size from the
//! first frame, worked out from the saved sizes alone: nothing here depends on what has loaded.

use ap_files::settings::{EXPLORER_WIDTH_RANGE, RIGHT_COLUMN_WIDTH_RANGE};

/// The smallest the window goes, and the size a first run opens at, centred (AP-SHELL-01, AP-SET-11).
pub const MIN_WINDOW: (f32, f32) = (1100.0, 640.0);
pub const FIRST_RUN: (f32, f32) = (1600.0, 1000.0);

/// The left column's range.
pub const LEFT_MIN: f32 = EXPLORER_WIDTH_RANGE.0 as f32;
pub const LEFT_MAX: f32 = EXPLORER_WIDTH_RANGE.1 as f32;
/// The editor always keeps this much.
pub const EDITOR_MIN: f32 = 420.0;
/// The working room an xanim's notetracks keep beside its properties: below it (plus the properties' saved width) the
/// editor switches between Notetracks and Properties instead of showing both.
pub const ANIM_WORK_MIN: f32 = 760.0;
/// The range of an xanim's properties panel.
pub const RIGHT_MIN: f32 = RIGHT_COLUMN_WIDTH_RANGE.0 as f32;
pub const RIGHT_MAX: f32 = RIGHT_COLUMN_WIDTH_RANGE.1 as f32;
/// In the Preview layout the editor keeps at most this much (and at least [`EDITOR_MIN`]); the left column, which is
/// all preview then, takes the rest.
pub const EDITOR_PREVIEW_MAX: f32 = 760.0;
/// The card's left border: it runs to the window's right edge, its right border just outside it.
pub const CARD_CHROME: f32 = 1.0;
/// What a splitter takes in its row: nothing, it lies over the seam (`titanium::workspace::seam`).
pub const HANDLE: f32 = 0.0;
/// The Preview's row folded to one strip: a pane header (36: a 28 px control and 4 above and below) and its hairline,
/// while the preview is switched off (its header says so). The card beside it starts with its own 1 px top border, then its top row, so the strip's
/// hairline and the top row's fall on the same line only when the strip is that border taller than the row:
/// [`CARD_CHROME`] + [`TOP_ROW`].
pub const PREVIEW_FOLDED: f32 = 37.0;
/// The shortest the preview is dragged to.
pub const PREVIEW_MIN: f32 = 120.0;
/// The asset list always keeps this much of the column: seven rows. The list is how assets are found, so in a short
/// window the preview gives way before the list drops to two or three rows.
pub const LIST_MIN: f32 = 210.0;
/// The top row of the card (the open assets' tabs, the session chip), its hairline included: the height of the title
/// bar above it. Under the card's top border its hairline meets a pane header's beside it ([`PREVIEW_FOLDED`]).
pub const TOP_ROW: f32 = 36.0;
/// The title bar (the menus, the search box, Undo and Redo, the caption buttons, which are as tall as it is).
pub const TITLE_BAR: f32 = 36.0;
/// No permanent footer bar: version and problems sit in the title bar and transient news floats over the editor's
/// bottom-right corner.
pub const STATUS_BAR: f32 = 0.0;
/// The Filters box under the asset list: its header (36) and four rows (Name, Types, GDTs and Values at a control's
/// 28, 4 between them, 8 above and below). A fixed height, so the list above it is the same height whatever the
/// Filters hold.
pub const FILTERS_HEIGHT: f32 = 188.0;

/// What the widths are worked out from.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Inputs {
    /// The window's width.
    pub window: f32,
    /// The left column's saved width.
    pub left_saved: f64,
    /// An xanim's properties panel is showing on the card's right.
    pub right_shown: bool,
    /// That panel's saved width.
    pub right_saved: f64,
    /// The Preview layout: the left column is all preview and takes the room beside a capped editor.
    pub preview_layout: bool,
}

/// What each part gets.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Fit {
    /// The left column's width.
    pub sidebar: f32,
    /// The properties panel's width (0 when there is none).
    pub right: f32,
    /// The editor's width.
    pub editor: f32,
}

fn clamp(value: f64, range: (f64, f64)) -> f32 {
    value.clamp(range.0, range.1) as f32
}

/// The widths for `i` (AP-SHELL-24, -25): the saved widths, shrunk until the editor keeps [`EDITOR_MIN`], the
/// properties panel first and then the left column. In the Preview layout the editor takes 760 at most and the left
/// column the rest. Run again on every width change; the result is never saved.
pub fn fit(i: &Inputs) -> Fit {
    let mut left = clamp(i.left_saved, EXPLORER_WIDTH_RANGE);
    let mut right = if i.right_shown { clamp(i.right_saved, RIGHT_COLUMN_WIDTH_RANGE) } else { 0.0 };
    if i.preview_layout {
        let editor = (i.window - LEFT_MIN - CARD_CHROME - right).clamp(EDITOR_MIN, EDITOR_PREVIEW_MAX);
        return Fit { sidebar: (i.window - CARD_CHROME - right - editor).max(LEFT_MIN), right, editor };
    }
    let mut over = left + CARD_CHROME + EDITOR_MIN + right - i.window;
    if over > 0.0 && i.right_shown {
        let take = over.min(right - RIGHT_MIN);
        right -= take;
        over -= take;
    }
    if over > 0.0 {
        left -= over.min(left - LEFT_MIN);
    }
    Fit { sidebar: left, right, editor: (i.window - left - CARD_CHROME - right).max(EDITOR_MIN) }
}

/// What the left column's splitter, and the preview's corner grip, may make its width: the saved range, and no more
/// than leaves the editor its minimum beside a properties panel `right` wide (0 for none).
pub fn left_limits(window: f32, right: f32) -> (f32, f32) {
    (LEFT_MIN, LEFT_MAX.min((window - EDITOR_MIN - CARD_CHROME - right).max(LEFT_MIN)))
}

/// What the properties panel's splitter may make it: 280 to 900, and no more than leaves the notetracks their working
/// room (`body − 761`, as the one pixel the splitter's own line takes), so a drag never tips the editor over into
/// switching between the two.
pub fn right_limits(body: f32) -> (f32, f32) {
    (RIGHT_MIN, RIGHT_MAX.min((body - ANIM_WORK_MIN - 1.0).max(RIGHT_MIN)))
}

/// Whether an xanim's properties show beside its notetracks (else the editor switches between them): the editor's
/// room `editor` (what the window leaves it with no properties column) holds [`ANIM_WORK_MIN`] plus the properties'
/// saved width. The left column is never narrowed to make the room.
pub fn anim_alongside(editor: f32, right_saved: f64) -> bool {
    editor - HANDLE >= ANIM_WORK_MIN + clamp(right_saved, RIGHT_COLUMN_WIDTH_RANGE)
}

/// What the preview's height may be in a left column `column` high whose Filters box is `filters` high: 120 to what
/// leaves the asset list its seven rows.
pub fn preview_limits(column: f32, filters: f32) -> (f32, f32) {
    (PREVIEW_MIN, (column - filters - LIST_MIN).max(PREVIEW_MIN))
}

/// The preview's height as drawn: the height asked for (saved, or 16:9 of the column), within [`preview_limits`]. The
/// asset list takes what the preview and the Filters leave.
pub fn preview_row(column: f32, filters: f32, wanted: f32) -> f32 {
    let (min, max) = preview_limits(column, filters);
    wanted.clamp(min, max)
}

/// How tall the Preview's row is drawn.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum PreviewRow {
    /// It takes the whole column: the Preview layout, where the column is all preview.
    Fill,
    /// This many px, the asset list taking the rest.
    Height(f32),
}

/// The Preview's row (AP-SHELL-23, AP-PREV-58): the whole column in the Preview layout; folded to its header strip
/// ([`PREVIEW_FOLDED`]) while the preview is switched off, so the asset list gets the room instead of an empty pane;
/// otherwise `fitted`, the saved height within [`preview_limits`], whatever the open asset is (an xanim's preview stays
/// here too), so switching tabs never moves the asset list.
pub fn preview_slot(maximized: bool, off: bool, fitted: f32) -> PreviewRow {
    if maximized {
        PreviewRow::Fill
    } else if off {
        PreviewRow::Height(PREVIEW_FOLDED)
    } else {
        PreviewRow::Height(fitted)
    }
}

/// The splitters that save a size.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Splitter {
    Left,
    Right,
    PreviewHeight,
}

/// Whether a drag of `splitter` is saved (AP-SET-10): each splitter saves only its own size, and none of them in the
/// Preview layout, whose sizes are worked out from the window.
pub fn may_save(splitter: Splitter, edit_layout: bool) -> bool {
    match splitter {
        Splitter::Left | Splitter::Right | Splitter::PreviewHeight => edit_layout,
    }
}

/// What the card holds on the editor's right (AP-SHELL-26).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Right {
    /// Nothing: the editor runs to the window's edge.
    Hidden,
    /// An xanim's properties panel, beside its notetracks.
    Properties,
}

/// The card's right (AP-SHELL-26) from what the app knows: only an xanim has anything there, while its panel is on
/// and there is room for it beside the notetracks (`alongside`, [`anim_alongside`]).
pub fn right_contents(has_asset: bool, anim: bool, panel: bool, alongside: bool) -> Right {
    if has_asset && anim && panel && alongside { Right::Properties } else { Right::Hidden }
}

/// What an xanim's editor shows under its header (the proposal's layout contract).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AnimBody {
    /// The notetracks with the properties beside them (on the card's right).
    Both,
    /// One at a time, behind a Notetracks / Properties switch: `true` while Properties is chosen.
    Switched(bool),
    /// The notetracks alone (the properties panel is off, Ctrl+Shift+B).
    Notetracks,
}

/// The xanim editor's body: both when the properties are on and fit beside the notetracks, else a switch between them
/// (`properties` is the tab's choice), else the notetracks alone.
pub fn anim_body(panel: bool, alongside: bool, properties: bool) -> AnimBody {
    match (panel, alongside) {
        (false, _) => AnimBody::Notetracks,
        (true, true) => AnimBody::Both,
        (true, false) => AnimBody::Switched(properties),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn inputs(window: f32) -> Inputs {
        Inputs { window, left_saved: 420.0, right_shown: false, right_saved: 352.0, preview_layout: false }
    }

    #[test]
    fn ap_shell_01_the_window_opens_1600_by_1000_and_never_below_1100_by_640() {
        assert_eq!(FIRST_RUN, (1600.0, 1000.0));
        assert_eq!(MIN_WINDOW, (1100.0, 640.0));
    }

    #[test]
    fn ap_shell_24_a_wide_window_keeps_the_saved_widths() {
        let f = fit(&inputs(1600.0));
        assert_eq!((f.sidebar, f.right), (420.0, 0.0));
        assert_eq!(f.editor, 1600.0 - 420.0 - CARD_CHROME);
        let f = fit(&Inputs { right_shown: true, ..inputs(1600.0) });
        assert_eq!((f.sidebar, f.right), (420.0, 352.0));
        assert_eq!(f.editor, 1600.0 - 420.0 - CARD_CHROME - 352.0);
    }

    #[test]
    fn ap_shell_24_the_panel_shrinks_first_then_the_left_column() {
        let with_panel = |window| Inputs { right_shown: true, ..inputs(window) };
        // 1200 wide: 420 + 1 + 420 + 352 = 1193, so it fits.
        assert_eq!(fit(&with_panel(1200.0)).right, 352.0);
        // 1150: 43 over; the panel gives 43 and the left column is untouched.
        let f = fit(&with_panel(1150.0));
        assert_eq!((f.sidebar, f.right, f.editor), (420.0, 309.0, 420.0));
        // 1100, the smallest window: 93 over; the panel can only give 72 (to 280), the left column the other 21.
        let f = fit(&with_panel(1100.0));
        assert_eq!((f.sidebar, f.right, f.editor), (399.0, 280.0, 420.0));
        // Never below the minimums, however small the window; the editor then overflows its room.
        let f = fit(&with_panel(500.0));
        assert_eq!((f.sidebar, f.right), (320.0, 280.0));
    }

    #[test]
    fn ap_shell_24_the_smallest_window_fits_every_saved_left_width_beside_the_editor() {
        // The widest saved column in the smallest window: the column gives way, the editor keeps its 420.
        let f = fit(&Inputs { left_saved: 900.0, ..inputs(MIN_WINDOW.0) });
        assert_eq!((f.sidebar, f.editor), (MIN_WINDOW.0 - CARD_CHROME - 420.0, 420.0));
    }

    #[test]
    fn ap_shell_25_the_preview_layout_caps_the_editor_at_760() {
        let f = fit(&Inputs { preview_layout: true, ..inputs(1600.0) });
        assert_eq!(f.editor, 760.0);
        assert_eq!(f.sidebar, 1600.0 - CARD_CHROME - 760.0);
        // Narrower: the editor gives way, down to 420, and the preview to the column's 320.
        let f = fit(&Inputs { preview_layout: true, ..inputs(1000.0) });
        assert_eq!((f.sidebar, f.editor), (320.0, 1000.0 - 320.0 - CARD_CHROME));
        let f = fit(&Inputs { preview_layout: true, ..inputs(700.0) });
        assert_eq!((f.sidebar, f.editor), (320.0, 420.0));
    }

    #[test]
    fn ap_shell_28_the_grip_and_splitter_limits() {
        // 280 to min(900, body - 761): the notetracks keep their working room.
        assert_eq!(right_limits(1200.0), (280.0, 439.0));
        assert_eq!(right_limits(2000.0), (280.0, 900.0));
        assert_eq!(right_limits(600.0), (280.0, 280.0));
        // The left column keeps the editor 420 beside the panel.
        assert_eq!(left_limits(1100.0, 300.0), (320.0, 1100.0 - 420.0 - CARD_CHROME - 300.0));
        // A wide window: the column may take all but the editor's 420 (0.4.4 stopped at 900).
        assert_eq!(left_limits(3000.0, 0.0), (320.0, 3000.0 - 420.0 - CARD_CHROME));
        assert_eq!(left_limits(600.0, 0.0), (320.0, 320.0));
    }

    #[test]
    fn ap_shell_28_the_preview_leaves_the_asset_list_its_room() {
        // 120 to the column less the Filters and the list's 210, and never inverted.
        assert_eq!(preview_limits(900.0, 180.0), (120.0, 510.0));
        assert_eq!(preview_limits(300.0, 180.0), (120.0, 120.0));
        assert_eq!(preview_row(900.0, 180.0, 236.0), 236.0);
        assert_eq!(preview_row(900.0, 180.0, 800.0), 510.0);
        assert_eq!(preview_row(900.0, 180.0, 40.0), 120.0);
        // The smallest window (640 high, less the title bar and the status bar): the preview at its 16:9 of a 420
        // column (273) gives way, and the list keeps its seven rows.
        let column = MIN_WINDOW.1 - TITLE_BAR - STATUS_BAR;
        let preview = preview_row(column, FILTERS_HEIGHT, 273.0);
        assert!(column - FILTERS_HEIGHT - preview >= LIST_MIN);
    }

    #[test]
    fn ap_shell_23_the_title_bar_the_top_row_and_a_folded_preview_line_up() {
        assert_eq!(TITLE_BAR, 36.0);
        assert_eq!(TOP_ROW, 36.0);
        // The left column and the card both start under the 36 px title bar. The card's top border is at y 36 and
        // its top row's hairline at 36 + 1 + 35 = 72; a folded preview's 36 px header puts its hairline at 36 + 36 =
        // 72 too.
        let top_row_line = TITLE_BAR + CARD_CHROME + (TOP_ROW - 1.0);
        let folded_line = TITLE_BAR + (PREVIEW_FOLDED - 1.0);
        assert_eq!(top_row_line, 72.0);
        assert_eq!(folded_line, top_row_line);
        // The tab strip is the row less its hairline.
        assert_eq!(TOP_ROW - 1.0, 35.0);
    }

    #[test]
    fn ap_prev_58_an_xanim_keeps_the_preview_row_where_every_asset_has_it() {
        // (maximized, off, fitted): an xanim's tab draws the same row as a model's, so the asset list never moves.
        assert_eq!(preview_slot(false, false, 236.0), PreviewRow::Height(236.0));
        assert_eq!(preview_slot(false, true, 236.0), PreviewRow::Height(PREVIEW_FOLDED));
        // The Preview layout: the column is all preview.
        assert_eq!(preview_slot(true, false, 236.0), PreviewRow::Fill);
        let fitted = preview_row(900.0, FILTERS_HEIGHT, 251.0);
        assert_eq!(preview_slot(false, false, fitted), PreviewRow::Height(251.0));
    }

    #[test]
    fn anim_properties_show_beside_the_notetracks_only_with_working_room() {
        // The smallest window: 1100 - 420 - 1 = 679 for the editor, short of 760 + 352: switched.
        let room = |window: f32| fit(&inputs(window)).editor;
        assert!(!anim_alongside(room(MIN_WINDOW.0), 352.0));
        // 1600: 1179 >= 1112: both.
        assert!(anim_alongside(room(FIRST_RUN.0), 352.0));
        // The boundary is the saved width (clamped) plus 760.
        assert!(anim_alongside(760.0 + 352.0, 352.0));
        assert!(!anim_alongside(760.0 + 351.0, 352.0));
        assert!(anim_alongside(760.0 + 280.0, 10.0), "a saved width below the range counts as 280");
        // Showing both never narrows the left column: the fitted sidebar is the saved one.
        let f = fit(&Inputs { right_shown: true, ..inputs(FIRST_RUN.0) });
        assert_eq!(f.sidebar, 420.0);
        assert!(f.editor >= ANIM_WORK_MIN);
        // Ultrawide: both, with the saved widths.
        let f = fit(&Inputs { right_shown: true, ..inputs(3440.0) });
        assert_eq!((f.sidebar, f.right), (420.0, 352.0));
        // A drag of the properties' splitter can't take the notetracks below their room.
        let (_, max) = right_limits(room(FIRST_RUN.0));
        assert!(anim_alongside(room(FIRST_RUN.0), f64::from(max)));
    }

    #[test]
    fn anim_body_switches_at_narrow_widths_and_shows_both_at_wide() {
        assert_eq!(anim_body(true, true, false), AnimBody::Both);
        assert_eq!(anim_body(true, true, true), AnimBody::Both);
        assert_eq!(anim_body(true, false, false), AnimBody::Switched(false));
        assert_eq!(anim_body(true, false, true), AnimBody::Switched(true));
        assert_eq!(anim_body(false, true, true), AnimBody::Notetracks);
        assert_eq!(anim_body(false, false, true), AnimBody::Notetracks);
    }

    #[test]
    fn ap_set_10_a_size_is_saved_in_the_edit_layout_only() {
        use Splitter::{Left, PreviewHeight, Right};
        for s in [Left, Right, PreviewHeight] {
            assert!(may_save(s, true));
            assert!(!may_save(s, false), "the Preview layout's sizes are worked out from the window");
        }
    }

    #[test]
    fn ap_shell_26_only_an_xanim_has_a_panel_on_the_right() {
        // (has_asset, anim, panel, alongside)
        assert_eq!(right_contents(false, false, true, true), Right::Hidden);
        assert_eq!(right_contents(true, false, true, true), Right::Hidden);
        assert_eq!(right_contents(true, true, true, true), Right::Properties);
        assert_eq!(right_contents(true, true, false, true), Right::Hidden);
        assert_eq!(right_contents(false, true, true, true), Right::Hidden);
        // No room beside the notetracks: the editor switches between them instead.
        assert_eq!(right_contents(true, true, true, false), Right::Hidden);
    }
}
