//! The notetracks editor's geometry, pure (AP-NOTE-08, -23, -27): the full-clip ruler (its labels, the marks on
//! occupied frames, counts and clusters, hit testing and a dragged action's frame), the frame cells' window, the
//! responsive breakpoints and the list's columns. Text widths come from the caller, so this is tested without a window.

use ap_timing::RULER_PAD;

/// The widest the timing area (transport, ruler, cells) grows; the list takes the whole width.
pub const TIMING_MAX: f32 = 1040.;
/// The editor's least width.
pub const MIN_WIDTH: f32 = 380.;
/// Below this the transport puts its secondary commands (Loop, Go to frame) in the overflow menu.
pub const COMPACT_BELOW: f32 = 600.;
/// Below this the list drops its Source column.
pub const SOURCE_FROM: f32 = 520.;
/// A press this far from a mark still takes it.
pub const HIT_SLOP: f32 = 7.;
/// Frames closer than this on the ruler are one cluster: never drawn as if they were simultaneous.
pub const CLUSTER_PX: f32 = 4.;
/// Count badges closer than this would overlap: the one with the selection, else the earlier, keeps its badge.
pub const BADGE_APART: f32 = 22.;
pub const DRAG_SLOP: f32 = 3.;
pub const FINE_FACTOR: f32 = 0.25;
const SNAP_PIXELS: f32 = 6.;

/// The frame cells' fixed pitch, and the room their row keeps for the ‹ › nudges beside them.
pub const CELL_PITCH: f32 = 44.;
pub const CELL_RESERVED: f32 = 80.;
pub const CELLS_MIN: usize = 7;
pub const CELLS_MAX: usize = 25;

/// The track's width inside the ruler's insets.
pub fn track_width(width: f32) -> f32 {
    (width - 2. * RULER_PAD).max(1.)
}

/// The x of `frame` on a ruler `width` wide (past the end, the end).
pub fn x_of(frame: f64, last_frame: i32, width: f32) -> f32 {
    let t = if last_frame > 0 { (frame / f64::from(last_frame)).clamp(0., 1.) as f32 } else { 0. };
    RULER_PAD + t * track_width(width)
}

/// The frame under `x` (unrounded).
pub fn frame_at(x: f32, last_frame: i32, width: f32) -> f64 {
    if last_frame <= 0 {
        return 0.;
    }
    f64::from(((x - RULER_PAD) / track_width(width)).clamp(0., 1.)) * f64::from(last_frame)
}

/// How wide one frame is on the ruler.
pub fn frame_px(last_frame: i32, width: f32) -> f32 {
    if last_frame > 0 { track_width(width) / last_frame as f32 } else { 0. }
}

/// The ruler's labels, centred on their frames: 0, a round step that leaves room between them, and the last frame,
/// with any label that would crowd the last one left out.
pub fn ruler_labels(last_frame: i32, width: f32, measure: &dyn Fn(&str) -> f32) -> Vec<(f32, String)> {
    if last_frame <= 0 {
        return Vec::new();
    }
    let last = last_frame.to_string();
    let room = measure(&last) + 18.;
    let per = frame_px(last_frame, width);
    let step = [1, 2, 5, 10, 20, 25, 50, 100, 200, 250, 500, 1000, 2000, 5000].into_iter().find(|&s| s as f32 * per >= room).unwrap_or(10_000);
    let last_x = x_of(f64::from(last_frame), last_frame, width);
    let mut out = Vec::new();
    let mut f = 0;
    while f < last_frame {
        let x = x_of(f64::from(f), last_frame, width);
        if last_x - x < room {
            break;
        }
        out.push((x, f.to_string()));
        f += step;
    }
    out.push((last_x, last));
    out
}

/// One note as the ruler sees it.
#[derive(Clone, Debug, PartialEq)]
pub struct Tick {
    pub key: String,
    pub frame: i32,
    /// An entry action (a cue exported in the xanim otherwise).
    pub editable: bool,
    pub selected: bool,
    pub problem: bool,
    /// Listed under the current filter.
    pub shown: bool,
}

/// A mark on the ruler: the notes on one frame, or a cluster of frames closer than [`CLUSTER_PX`].
#[derive(Clone, Debug, PartialEq)]
pub struct Mark {
    /// The frames it covers, ascending (one unless a cluster).
    pub frames: Vec<i32>,
    /// Its notes: the entry's actions first, then cues, each in frame order.
    pub keys: Vec<String>,
    /// How many entry actions it has.
    pub actions: usize,
    pub x: f32,
    /// A cluster's width (0 for one frame).
    pub span: f32,
    pub hollow: bool,
    pub selected: bool,
    pub problem: bool,
    pub faint: bool,
    /// "3" for three actions on one frame, "…" for a cluster; `None` when one action, or crowded out.
    pub badge: Option<String>,
}

impl Mark {
    pub fn is_cluster(&self) -> bool {
        self.frames.len() > 1
    }
}

/// The ruler's marks for `ticks` (AP-NOTE-23): one per occupied frame, counts where actions coincide, clusters where
/// frames share a pixel, and badges thinned so none overlap (the selection's kept first).
pub fn marks(ticks: &[Tick], last_frame: i32, width: f32) -> Vec<Mark> {
    let mut sorted: Vec<&Tick> = ticks.iter().collect();
    sorted.sort_by_key(|t| (t.frame, !t.editable));
    // By exact frame.
    let mut frames: Vec<Vec<&Tick>> = Vec::new();
    for t in sorted {
        match frames.last_mut() {
            Some(g) if g[0].frame == t.frame => g.push(t),
            _ => frames.push(vec![t]),
        }
    }
    // Frames too close to tell apart merge into clusters.
    let mut groups: Vec<Vec<Vec<&Tick>>> = Vec::new();
    for g in frames {
        let x = x_of(f64::from(g[0].frame), last_frame, width);
        match groups.last_mut() {
            Some(c) if x - x_of(f64::from(c.last().map_or(0, |l| l[0].frame)), last_frame, width) < CLUSTER_PX => c.push(g),
            _ => groups.push(vec![g]),
        }
    }
    let mut out: Vec<Mark> = groups
        .into_iter()
        .map(|c| {
            let frames: Vec<i32> = c.iter().map(|g| g[0].frame).collect();
            let all: Vec<&Tick> = c.iter().flatten().copied().collect();
            let mut keys: Vec<String> = all.iter().filter(|t| t.editable).map(|t| t.key.clone()).collect();
            keys.extend(all.iter().filter(|t| !t.editable).map(|t| t.key.clone()));
            let actions = all.iter().filter(|t| t.editable).count();
            let (x0, x1) = (x_of(f64::from(frames[0]), last_frame, width), x_of(f64::from(*frames.last().unwrap_or(&0)), last_frame, width));
            let cluster = frames.len() > 1;
            Mark {
                badge: if cluster { Some("\u{2026}".into()) } else { (actions > 1).then(|| actions.to_string()) },
                keys,
                actions,
                x: (x0 + x1) / 2.,
                span: if cluster { (x1 - x0).max(5.) } else { 0. },
                hollow: actions == 0,
                selected: all.iter().any(|t| t.selected),
                problem: all.iter().any(|t| t.problem),
                faint: !all.iter().any(|t| t.shown),
                frames,
            }
        })
        .collect();
    // Thin the badges: the selection's first, then left to right.
    let mut kept: Vec<f32> = Vec::new();
    let mut order: Vec<usize> = (0..out.len()).collect();
    order.sort_by_key(|&i| !out[i].selected);
    for i in order {
        if out[i].badge.is_none() {
            continue;
        }
        if kept.iter().any(|k| (k - out[i].x).abs() < BADGE_APART) {
            out[i].badge = None;
        } else {
            kept.push(out[i].x);
        }
    }
    out
}

/// The mark under a press at `x` (the nearest within reach).
pub fn hit(marks: &[Mark], x: f32) -> Option<usize> {
    marks
        .iter()
        .enumerate()
        .map(|(i, m)| (i, (m.x - x).abs(), HIT_SLOP.max(m.span / 2. + 3.)))
        .filter(|(_, d, reach)| d <= reach)
        .min_by(|a, b| a.1.total_cmp(&b.1))
        .map(|(i, _, _)| i)
}

/// The note a press on a mark selects: the first entry action there, or the next one after the selection when it
/// is already there (a second click walks the stack); a cue-only mark selects its first cue.
pub fn pick_in_mark(mark: &Mark, selected: Option<&str>) -> Option<String> {
    let pool: Vec<&String> = if mark.actions > 0 { mark.keys.iter().take(mark.actions).collect() } else { mark.keys.iter().collect() };
    let at = selected.and_then(|s| pool.iter().position(|k| k.as_str() == s));
    let next = match at {
        Some(i) => pool.get((i + 1) % pool.len()),
        None => pool.first(),
    };
    next.map(|k| (*k).clone())
}

/// Whether a press has moved far enough to be a drag.
pub fn past_slop(press_x: f32, x: f32) -> bool {
    (x - press_x).abs() >= DRAG_SLOP
}

/// A dragged action's frame (AP-NOTE-27): the pointer's travel since the press (a quarter of it with Shift, `fine`
/// travel accumulated by the caller), from the frame it was grabbed on, clamped to 1..last, snapped to an exported cue
/// or the parked playhead within 6 px unless Alt is held.
#[allow(clippy::too_many_arguments, reason = "the state of one drag tick, kept flat for the test")]
pub fn drag_frame(from: i32, travel: f32, alt: bool, parked: f64, cues: &[i32], last_frame: i32, width: f32) -> (i32, Option<i32>) {
    let x = x_of(f64::from(from.min(last_frame)), last_frame, width) + travel;
    let frame = (frame_at(x, last_frame, width).round() as i32).clamp(1, last_frame.max(1));
    if alt {
        return (frame, None);
    }
    let parked = parked.round() as i32;
    let best = cues
        .iter()
        .copied()
        .chain((parked >= 1).then_some(parked))
        .filter(|&f| f >= 1 && f <= last_frame)
        .map(|f| ((x_of(f64::from(f), last_frame, width) - x).abs(), f))
        .filter(|(d, _)| *d <= SNAP_PIXELS)
        .min_by(|a, b| a.0.total_cmp(&b.0));
    match best {
        Some((_, f)) => (f, Some(f)),
        None => (frame, None),
    }
}

/// The live label of a dragged action: "25  +2".
pub fn live_label(from: i32, to: i32) -> String {
    let d = to - from;
    if d == 0 { to.to_string() } else { format!("{to}  {d:+}") }
}

// ── The frame cells ──────────────────────────────────────────────────────────────────────────────────────────────

/// How many cells fit a timing area `width` wide: an odd count at a fixed pitch, 7 to 25.
pub fn cell_count(width: f32) -> usize {
    let n = (((width - CELL_RESERVED) / CELL_PITCH).floor().max(0.)) as usize;
    let n = n.clamp(CELLS_MIN, CELLS_MAX);
    if n.is_multiple_of(2) { n - 1 } else { n }
}

/// The first frame of `n` cells centred on `anchor`, kept within `lo..=hi` where the range allows.
pub fn cell_window(anchor: i32, n: usize, lo: i32, hi: i32) -> i32 {
    let n = n as i32;
    let first = anchor - n / 2;
    if hi - lo < n { lo } else { first.clamp(lo, hi - n + 1) }
}

/// The cell under `x`.
pub fn cell_at(x: f32, pitch: f32, n: usize) -> usize {
    if pitch <= 0. || n == 0 {
        return 0;
    }
    ((x / pitch).floor().max(0.) as usize).min(n - 1)
}

/// The cells' pitch: their share of `width`, never under the fixed pitch's 80% nor over 1.5 times it.
pub fn cell_pitch(width: f32, n: usize) -> f32 {
    if n == 0 {
        return CELL_PITCH;
    }
    (width / n as f32).clamp(CELL_PITCH * 0.8, CELL_PITCH * 1.5)
}

// ── Responsive layout and the list ───────────────────────────────────────────────────────────────────────────────

/// The timing area's width in an editor `width` wide.
pub fn timing_width(width: f32) -> f32 {
    width.min(TIMING_MAX)
}

/// Whether secondary commands go in the overflow menu.
pub fn compact(width: f32) -> bool {
    width < COMPACT_BELOW
}

/// A column of the list.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Column {
    Frame,
    Action,
    Params,
    Source,
    Problem,
}

impl Column {
    pub fn title(self) -> &'static str {
        match self {
            Column::Frame => "Frame",
            Column::Action => "Action",
            Column::Params => "Parameter",
            Column::Source => "Source",
            Column::Problem => "",
        }
    }
}

/// A column's place in a row: its left edge from the row's own and its width.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ColumnBox {
    pub column: Column,
    pub x: f32,
    pub w: f32,
}

const COL_FRAME: f32 = 64.;
const COL_ACTION_MIN: f32 = 112.;
const COL_ACTION_MAX: f32 = 176.;
const COL_SOURCE: f32 = 52.;
const COL_PARAMS_MIN: f32 = 120.;

/// The list's columns at `width` (AP-NOTE-08): Frame, Action and Parameter always (Parameter takes the room), Source
/// from [`SOURCE_FROM`], the problem glyph last. The header and every row lay out from this one answer.
pub fn list_columns(width: f32) -> Vec<ColumnBox> {
    use titanium::notes::{ROW_GAP, ROW_PAD};
    let glyph = titanium::tokens::Width::IconSlot.px();
    let inner = (width - 2. * ROW_PAD).max(0.);
    let source = width >= SOURCE_FROM;
    let fixed = COL_FRAME + glyph + ROW_GAP * if source { 4. } else { 3. } + if source { COL_SOURCE } else { 0. };
    let rest = (inner - fixed).max(0.);
    let action = (rest - COL_PARAMS_MIN).clamp(COL_ACTION_MIN, COL_ACTION_MAX).min(rest * 0.45).max(COL_ACTION_MIN.min(rest)).floor();
    let params = (rest - action).max(0.).floor();
    let mut widths = vec![(Column::Frame, COL_FRAME), (Column::Action, action), (Column::Params, params)];
    if source {
        widths.push((Column::Source, COL_SOURCE));
    }
    widths.push((Column::Problem, glyph));
    let mut x = ROW_PAD;
    widths
        .into_iter()
        .map(|(column, w)| {
            let b = ColumnBox { column, x, w };
            x += w + ROW_GAP;
            b
        })
        .collect()
}

/// The ruler's accessible value (AP-NOTE-30): "12 notes. Frame 12 of 54. Selected: <tip's first line>".
pub fn announce(count: usize, frame: f64, last_frame: i32, selected_tip: Option<&str>) -> String {
    let notes = if count == 1 { "1 note".to_owned() } else { format!("{count} notes") };
    let at = if last_frame > 0 { format!(" Frame {} of {last_frame}.", frame.round()) } else { String::new() };
    let selected = selected_tip.map(|t| format!(" Selected: {}", t.lines().next().unwrap_or(""))).unwrap_or_default();
    format!("{notes}.{at}{selected}")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn t(key: &str, frame: i32, editable: bool) -> Tick {
        Tick { key: key.into(), frame, editable, selected: false, problem: false, shown: true }
    }

    fn measure(s: &str) -> f32 {
        s.chars().count() as f32 * 6.
    }

    /// The reload clip of the proposal: three actions at 23, two at 44, one at 47, six exported cues.
    fn reload() -> Vec<Tick> {
        let mut v = vec![t("a", 23, true), t("b", 23, true), t("c", 23, true), t("d", 44, true), t("e", 44, true), t("f", 47, true)];
        for (i, f) in [23, 23, 44, 44, 47, 60].into_iter().enumerate() {
            v.push(t(&format!("export:{i}"), f, false));
        }
        v
    }

    #[test]
    fn ap_note_23_the_whole_clip_fits_at_the_narrowest_editor() {
        // 79 frames in 420 px: every frame on the ruler, no scrolling, the last frame inside the right inset.
        let w = MIN_WIDTH;
        assert!((x_of(79., 79, w) - (w - RULER_PAD)).abs() < 1e-3);
        assert!((x_of(0., 79, w) - RULER_PAD).abs() < 1e-3);
        assert!((frame_at(x_of(37., 79, w), 79, w) - 37.).abs() < 1e-3);
        assert_eq!(x_of(200., 79, w), x_of(79., 79, w), "past the end draws at the end");
    }

    #[test]
    fn ap_note_23_counts_mean_actions_on_exactly_that_frame() {
        let m = marks(&reload(), 79, 680.);
        let at = |f: i32| m.iter().find(|m| m.frames == [f]).unwrap();
        assert_eq!(at(23).badge.as_deref(), Some("3"));
        assert_eq!(at(44).badge.as_deref(), Some("2"));
        assert_eq!(at(47).badge, None, "one action: no count");
        assert_eq!(at(23).keys[..3], ["a", "b", "c"], "actions before cues");
        assert!(at(60).hollow && at(60).badge.is_none(), "a cue-only frame is hollow and counts nothing");
        assert!(!at(23).hollow);
    }

    #[test]
    fn ap_note_23_frames_sharing_a_pixel_cluster_and_never_read_as_one_frame() {
        // 2000 frames in 420 px: frames 100 and 101 are 0.2 px apart.
        let m = marks(&[t("a", 100, true), t("b", 101, true), t("c", 1500, true)], 2000, 420.);
        assert_eq!(m.len(), 2);
        assert_eq!(m[0].frames, [100, 101]);
        assert!(m[0].is_cluster() && m[0].span > 0.);
        assert_eq!(m[0].badge.as_deref(), Some("\u{2026}"), "a cluster lists its frames, it doesn't count them as one");
        assert_eq!(m[1].badge, None);
    }

    #[test]
    fn ap_note_23_crowded_badges_keep_the_selection_then_the_earlier() {
        // At 420 px, 44 and 47 are 15 px apart: only one badge.
        let mut ticks = vec![t("a", 44, true), t("b", 44, true), t("c", 47, true), t("d", 47, true)];
        let m = marks(&ticks, 79, 420.);
        assert_eq!((m[0].badge.as_deref(), m[1].badge.as_deref()), (Some("2"), None));
        ticks[2].selected = true;
        let m = marks(&ticks, 79, 420.);
        assert_eq!((m[0].badge.as_deref(), m[1].badge.as_deref()), (None, Some("2")));
        assert!(m[1].selected);
    }

    #[test]
    fn ap_note_14_a_press_walks_the_stack_and_hits_the_nearest_mark() {
        let m = marks(&reload(), 79, 680.);
        let i = hit(&m, x_of(23., 79, 680.) + 3.).unwrap();
        assert_eq!(m[i].frames, [23]);
        assert_eq!(pick_in_mark(&m[i], None).as_deref(), Some("a"));
        assert_eq!(pick_in_mark(&m[i], Some("a")).as_deref(), Some("b"));
        assert_eq!(pick_in_mark(&m[i], Some("c")).as_deref(), Some("a"), "wraps");
        assert_eq!(hit(&m, x_of(10., 79, 680.)), None);
        let cue = m.iter().find(|m| m.frames == [60]).unwrap();
        assert_eq!(pick_in_mark(cue, None).as_deref(), Some("export:5"));
    }

    #[test]
    fn ap_note_23_labels_start_at_zero_end_on_the_last_frame_and_never_crowd_it() {
        let l = ruler_labels(79, 680., &measure);
        assert_eq!(l[0].1, "0");
        assert_eq!(l.last().unwrap().1, "79");
        for pair in l.windows(2) {
            assert!(pair[1].0 - pair[0].0 >= measure(&pair[1].1).max(measure(&pair[0].1)), "{pair:?}");
        }
        assert!(ruler_labels(0, 680., &measure).is_empty());
    }

    #[test]
    fn ap_note_27_a_drag_moves_by_frames_clamps_and_snaps_to_cues() {
        let (last, w) = (79, 680.);
        let per = frame_px(last, w);
        assert_eq!(drag_frame(23, per * 2., true, 0., &[], last, w), (25, None));
        assert_eq!(drag_frame(23, -5000., true, 0., &[], last, w), (1, None));
        assert_eq!(drag_frame(23, 5000., true, 0., &[], last, w), (79, None));
        // A cue at 26 is within 6 px of 25.
        assert!(per * 0.6 <= 6.);
        assert_eq!(drag_frame(23, per * 2.4, false, 0., &[26], last, w), (26, Some(26)));
        assert_eq!(drag_frame(23, per * 2., false, 0., &[40], last, w), (25, None), "a far cue doesn't pull");
        assert_eq!(drag_frame(23, per * 2.4, false, 26., &[], last, w), (26, Some(26)), "the parked playhead pulls too");
        assert_eq!(drag_frame(23, per * 2., true, 0., &[26], last, w).0, 25, "Alt keeps the exact frame");
        assert_eq!(live_label(23, 25), "25  +2");
        assert_eq!(live_label(23, 20), "20  -3");
        assert_eq!(live_label(23, 23), "23");
    }

    #[test]
    fn ap_note_27_cells_follow_the_editor_width() {
        assert_eq!(cell_count(MIN_WIDTH), 7);
        assert_eq!(cell_count(680.), 13);
        assert_eq!(cell_count(5000.), CELLS_MAX);
        assert_eq!(cell_count(100.), CELLS_MIN);
        assert!(cell_count(901.) % 2 == 1);
    }

    #[test]
    fn ap_note_27_the_cell_window_centres_on_its_anchor_inside_the_clip() {
        assert_eq!(cell_window(23, 13, 1, 79), 17, "17..29 around 23, as the proposal's drag");
        assert_eq!(cell_window(2, 13, 1, 79), 1);
        assert_eq!(cell_window(78, 13, 1, 79), 67);
        assert_eq!(cell_window(3, 13, 0, 5), 0, "a clip shorter than the cells starts at its first frame");
        assert_eq!(cell_at(0., 44., 13), 0);
        assert_eq!(cell_at(44. * 3.5, 44., 13), 3);
        assert_eq!(cell_at(9999., 44., 13), 12);
        assert!((cell_pitch(13. * 44., 13) - 44.).abs() < 1e-3);
    }

    #[test]
    fn ap_note_08_the_list_keeps_frame_action_and_parameter_readable_at_every_width() {
        use titanium::notes::{ROW_GAP, ROW_PAD};
        let mut width = MIN_WIDTH;
        while width <= 2400. {
            let cols = list_columns(width);
            for pair in cols.windows(2) {
                assert!(pair[0].x + pair[0].w + ROW_GAP <= pair[1].x + 1e-3, "{width}: {:?} runs into {:?}", pair[0], pair[1]);
            }
            let last = cols.last().unwrap();
            assert!(last.x + last.w <= width - ROW_PAD + 1e-3, "{width}: past the edge");
            let w = |c: Column| cols.iter().find(|b| b.column == c).map(|b| b.w);
            assert!(w(Column::Action).unwrap() >= COL_ACTION_MIN, "{width}");
            assert!(w(Column::Params).unwrap() >= 100., "{width}: Parameter {}", w(Column::Params).unwrap());
            assert_eq!(w(Column::Source).is_some(), width >= SOURCE_FROM, "{width}");
            width += 20.;
        }
    }

    #[test]
    fn ap_note_08_timing_caps_and_compacts() {
        assert_eq!(timing_width(2400.), TIMING_MAX);
        assert_eq!(timing_width(700.), 700.);
        assert!(compact(MIN_WIDTH) && !compact(680.));
    }

    #[test]
    fn ap_note_30_the_ruler_announces_count_frame_and_selection() {
        assert_eq!(announce(3, 12.2, 54, Some("Sound · wpn_fire  ·  frame 3  ·  Note 1\n⚠ x")), "3 notes. Frame 12 of 54. Selected: Sound · wpn_fire  ·  frame 3  ·  Note 1");
        assert_eq!(announce(1, 0., 0, None), "1 note.");
    }
}
