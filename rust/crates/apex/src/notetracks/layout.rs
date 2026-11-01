//! The lanes' layout, pure (C# `NotetrackLanes.LayoutFor`, `DrawRuler`, `Snap`, AP-NOTE-23, -27): where each note's
//! pill goes for a width, the ruler's labels, hit testing and the snap of a dragged marker. Text widths come from the
//! caller, so this is tested without a window.

use super::model::{Lane, NoteKind};

/// The label column, then the track; the right inset keeps the last frame's label inside.
pub const LABEL_WIDTH: f32 = 84.;
pub const RIGHT_INSET: f32 = 14.;
pub const TOP: f32 = 6.;
pub const RULER_HEIGHT: f32 = 18.;
pub const LANE_GAP: f32 = 4.;
pub const BOTTOM: f32 = 8.;
pub const PILL_HEIGHT: f32 = 26.;
const ROW_GAP: f32 = 2.;
const LANE_PAD: f32 = 3.;
/// The table's header, and the transport row above the lanes (AP-NOTE-08).
pub const TABLE_HEADER: f32 = 28.;
pub const TRANSPORT_HEIGHT: f32 = 40.;
pub const MIN_LANES_HEIGHT: f32 = 64.;
pub const DRAG_SLOP: f32 = 3.;
const SNAP_PIXELS: f32 = 6.;
pub const FINE_FACTOR: f32 = 0.25;
const MIN_PILL_SPAN: f32 = 64.;
const MAX_ROWS: usize = 3;

/// The least a frame is wide at zoom 1, so a chip's label stays readable; the track scrolls when the frames need more
/// than the lanes have. The zoom runs from half to four times that.
pub const BASE_PX_PER_FRAME: f32 = 14.;
pub const ZOOM_MIN: f32 = 0.5;
pub const ZOOM_MAX: f32 = 4.;
/// The zooms a step goes through, as a browser's do: 50% to 400%.
const ZOOM_LEVELS: [f32; 14] = [0.5, 0.67, 0.75, 0.8, 0.9, 1., 1.1, 1.25, 1.5, 1.75, 2., 2.5, 3., 4.];

/// The whole width of the lanes' content for a viewport: the lanes' own width, or what `last_frame` frames need at
/// `zoom`, whichever is more.
pub fn content_width(viewport: f32, last_frame: i32, zoom: f32) -> f32 {
    if last_frame <= 0 {
        return viewport;
    }
    viewport.max(LABEL_WIDTH + RIGHT_INSET + last_frame as f32 * BASE_PX_PER_FRAME * zoom)
}

/// The farthest the track scrolls.
pub fn max_scroll(content: f32, viewport: f32) -> f32 {
    (content - viewport).max(0.)
}

/// A zoom one step in (`dir` > 0) or out (< 0): the next of the standard levels, so the zoom is always a round
/// number (100%, 110%, 125%…) and a step in and a step out come back to it. Kept in range.
pub fn zoom_step(zoom: f32, dir: i32) -> f32 {
    let next = if dir > 0 {
        ZOOM_LEVELS.iter().copied().find(|&z| z > zoom + 1e-3)
    } else if dir < 0 {
        ZOOM_LEVELS.iter().rev().copied().find(|&z| z < zoom - 1e-3)
    } else {
        Some(zoom)
    };
    next.unwrap_or(zoom).clamp(ZOOM_MIN, ZOOM_MAX)
}

/// The scroll after the track grew from `old` to `new` wide, keeping the frame under `cursor` (a viewport x) where it was.
pub fn zoom_scroll(scroll: f32, cursor: f32, old: f32, new: f32, viewport: f32) -> f32 {
    let t = ((scroll + cursor - LABEL_WIDTH) / (old - LABEL_WIDTH - RIGHT_INSET).max(1.)).clamp(0., 1.);
    let x = LABEL_WIDTH + t * (new - LABEL_WIDTH - RIGHT_INSET).max(1.);
    (x - cursor).clamp(0., max_scroll(new, viewport))
}

/// The scroll that brings content x `x` into the visible track (a page over, with a margin), or the same scroll.
pub fn reveal(scroll: f32, x: f32, content: f32, viewport: f32) -> f32 {
    const MARGIN: f32 = 40.;
    if x >= scroll + LABEL_WIDTH + MARGIN * 0.25 && x <= scroll + viewport - MARGIN * 0.25 {
        return scroll;
    }
    (x - LABEL_WIDTH - MARGIN).clamp(0., max_scroll(content, viewport))
}

/// A pointer x in the lanes' own coordinates as an x on the whole track: the label column doesn't scroll.
pub fn to_content(x: f32, scroll: f32) -> f32 {
    if x >= LABEL_WIDTH { x + scroll } else { x }
}

/// A note as the lanes draw it. `frame` is the note's own, even past the clip's end.
#[derive(Clone, Debug, PartialEq)]
pub struct LaneMarker {
    pub key: String,
    pub frame: i32,
    pub lane: Lane,
    pub text: String,
    pub read_only: bool,
    pub can_retime: bool,
    pub problem: bool,
    pub silent: bool,
    pub kind: NoteKind,
    pub tip: String,
}

/// A marker's place.
#[derive(Clone, Debug, PartialEq)]
pub struct Placed {
    /// Index into the markers.
    pub marker: usize,
    pub lane: usize,
    pub row: usize,
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub show_text: bool,
    pub past_end: bool,
    pub label: String,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Layout {
    pub width: f32,
    pub last_frame: i32,
    pub pills: Vec<Placed>,
    pub rows: Vec<usize>,
    pub lane_tops: Vec<f32>,
    pub height: f32,
}

/// The note list's width beside the timeline when there is no properties panel to match (the Preview layout).
pub const NOTE_LIST_DEFAULT: f32 = 520.;

/// The lanes' band in the dock body (AP-NOTE-08): the note list sits beside the timeline, so the lanes have the
/// body's height under the transport row and over the timeline's scroll bar, at least 64 px, and scroll when their
/// layout is taller. An unknown body height gives them their natural height.
pub fn lanes_band(body: f32, natural: f32) -> f32 {
    let avail = body - TRANSPORT_HEIGHT - 2. - titanium::hscroll::BAR;
    if avail <= 0. { natural.max(MIN_LANES_HEIGHT) } else { avail.max(MIN_LANES_HEIGHT) }
}

/// One step of a marker drag (AP-NOTE-27): where the dragged x is now, the frame it drops on and what it snapped to.
#[derive(Clone, Debug, PartialEq)]
pub struct DragStep {
    pub drag_x: f32,
    pub frame: i32,
    pub snapped: Option<String>,
}

/// Whether a press has moved far enough to be a drag (3 px).
pub fn past_slop(press_x: f32, x: f32) -> bool {
    (x - press_x).abs() >= DRAG_SLOP
}

/// A drag tick: `press_x` and `press_frame` are where and on what the marker was grabbed, `drag_x`/`last_x` the
/// running drag position and the last pointer x. Shift moves the marker at a quarter of the pointer's speed; the marker
/// keeps the spot it was grabbed by; the frame is clamped to 1..last; without Alt it snaps (see [`snap`]).
#[allow(clippy::too_many_arguments, reason = "the state of one drag tick, kept flat for the test")]
pub fn drag_step(
    press_x: f32,
    press_frame: i32,
    drag_x: f32,
    last_x: f32,
    x: f32,
    shift: bool,
    alt: bool,
    parked: f64,
    markers: &[LaneMarker],
    last: i32,
    width: f32,
) -> DragStep {
    let dx = x - last_x;
    let drag_x = drag_x + if shift { dx * FINE_FACTOR } else { dx };
    let grab = press_x - x_of(f64::from(press_frame.min(last)), last, width);
    let at = drag_x - grab;
    let mut frame = (frame_at(at, last, width).round() as i32).clamp(1, last.max(1));
    let mut snapped = None;
    if !alt {
        (frame, snapped) = snap(frame, at, parked, markers, last, width);
    }
    DragStep { drag_x, frame, snapped }
}

/// The marker of `lane` nearest `playhead` (a frame past the end counts as the last), for ↑ ↓ (AP-NOTE-28).
pub fn nearest_in_lane(markers: &[LaneMarker], lane: Lane, playhead: f64, last: i32) -> Option<usize> {
    let top = f64::from(last.max(0));
    let d = |f: i32| (f64::from(f).min(top) - playhead).abs();
    markers.iter().enumerate().filter(|(_, m)| m.lane == lane).min_by(|(_, a), (_, b)| d(a.frame).total_cmp(&d(b.frame))).map(|(i, _)| i)
}

pub fn track_width(width: f32) -> f32 {
    (width - LABEL_WIDTH - RIGHT_INSET).max(1.)
}

/// The x of `frame` on the track (past the end, the end).
pub fn x_of(frame: f64, last_frame: i32, width: f32) -> f32 {
    let t = if last_frame > 0 { (frame / f64::from(last_frame)).clamp(0., 1.) as f32 } else { 0. };
    LABEL_WIDTH + t * track_width(width)
}

/// The frame under `x` (unrounded).
pub fn frame_at(x: f32, last_frame: i32, width: f32) -> f64 {
    if last_frame <= 0 {
        return 0.;
    }
    f64::from(((x - LABEL_WIDTH) / track_width(width)).clamp(0., 1.)) * f64::from(last_frame)
}

fn lane_height(rows: usize) -> f32 {
    LANE_PAD * 2. + rows as f32 * PILL_HEIGHT + (rows as f32 - 1.) * ROW_GAP
}

/// A pill's text: "⚠ " for a problem, and a past-end note's frame.
pub fn label(m: &LaneMarker, past_end: bool) -> String {
    let text = if m.problem { format!("⚠ {}", m.text) } else { m.text.clone() };
    if past_end { format!("{text}  → {}", m.frame) } else { text }
}

/// Places every marker (AP-NOTE-23): in its lane, in the first row where its pill (at least 64 px wide, so a name
/// starts to read) clears the one before it, up to three rows, then the emptiest; each pill runs to its text's end
/// or the next pill in its row. A note past the last frame is placed against the right edge.
pub fn layout(lanes: &[Lane], markers: &[LaneMarker], last_frame: i32, width: f32, measure: &dyn Fn(&str) -> f32) -> Layout {
    let right = LABEL_WIDTH + track_width(width);
    struct Item {
        marker: usize,
        x: f32,
        want: f32,
        row: usize,
        past_end: bool,
        label: String,
    }
    let mut by_lane: Vec<Vec<Item>> = lanes.iter().map(|_| Vec::new()).collect();
    let mut order: Vec<usize> = (0..markers.len()).collect();
    order.sort_by(|&a, &b| markers[a].frame.cmp(&markers[b].frame).then_with(|| markers[a].key.cmp(&markers[b].key)));
    for i in order {
        let m = &markers[i];
        let Some(lane) = lanes.iter().position(|l| *l == m.lane) else { continue };
        let past_end = last_frame > 0 && m.frame > last_frame;
        let label = label(m, past_end);
        let want = measure(&label) + 15.;
        by_lane[lane].push(Item { marker: i, x: x_of(f64::from(m.frame), last_frame, width).round(), want, row: 0, past_end, label });
    }
    let mut rows = vec![1; lanes.len()];
    for (lane, list) in by_lane.iter_mut().enumerate() {
        let mut ends: Vec<f32> = Vec::new();
        for item in list.iter_mut() {
            let span = item.want.min(MIN_PILL_SPAN);
            let start = if item.past_end { right - span } else { item.x };
            let row = match ends.iter().position(|e| e + 2. <= start) {
                Some(r) => r,
                None if ends.len() < MAX_ROWS => {
                    ends.push(f32::MIN);
                    ends.len() - 1
                }
                None => ends.iter().enumerate().min_by(|a, b| a.1.total_cmp(b.1)).map_or(0, |(i, _)| i),
            };
            ends[row] = ends[row].max(start + span);
            item.row = row;
        }
        rows[lane] = ends.len().max(1);
    }
    let mut tops = Vec::with_capacity(lanes.len());
    let mut y = TOP + RULER_HEIGHT + LANE_GAP;
    for &r in &rows {
        tops.push(y);
        y += lane_height(r) + LANE_GAP;
    }
    let mut pills = Vec::new();
    for (lane, list) in by_lane.iter().enumerate() {
        for (k, item) in list.iter().enumerate() {
            let top = tops[lane] + LANE_PAD + item.row as f32 * (PILL_HEIGHT + ROW_GAP);
            let (x, w) = if item.past_end {
                // Against the right edge, after whatever precedes it in its row.
                let before = list[..k].iter().filter(|o| o.row == item.row).map(|o| o.x).fold(LABEL_WIDTH - 2., f32::max);
                let w = item.want.min(right + RIGHT_INSET - 2. - (before + 2.)).max(6.);
                (right + RIGHT_INSET - 2. - w, w)
            } else {
                let next = list[k + 1..]
                    .iter()
                    .filter(|o| o.row == item.row)
                    .map(|o| if o.past_end { right - o.want.min(MIN_PILL_SPAN) } else { o.x })
                    .fold(width - 2., f32::min)
                    - 2.;
                (item.x, item.want.min(next - item.x).max(6.))
            };
            pills.push(Placed {
                marker: item.marker,
                lane,
                row: item.row,
                x,
                y: top,
                w,
                show_text: w >= 26.,
                past_end: item.past_end,
                label: item.label.clone(),
            });
        }
    }
    let height = match lanes.len() {
        0 => TOP + RULER_HEIGHT + BOTTOM,
        n => tops[n - 1] + lane_height(rows[n - 1]) + BOTTOM,
    };
    Layout { width, last_frame, pills, rows, lane_tops: tops, height }
}

impl Layout {
    /// The pill under a point (later, rightward pills draw on top), inflated 3 px across and 1 px up and down.
    pub fn hit(&self, x: f32, y: f32) -> Option<&Placed> {
        self.pills.iter().rev().find(|p| x >= p.x - 3. && x <= p.x + p.w + 3. && y >= p.y - 1. && y <= p.y + PILL_HEIGHT + 1.)
    }

    /// The lane under `y`.
    pub fn lane_at(&self, y: f32) -> Option<usize> {
        (0..self.lane_tops.len())
            .find(|&i| y >= self.lane_tops[i] - LANE_GAP / 2. && y < self.lane_tops[i] + lane_height(self.rows[i]) + LANE_GAP / 2.)
    }

    pub fn lane_height(&self, i: usize) -> f32 {
        lane_height(self.rows[i])
    }
}

/// The ruler's labels (AP-NOTE-23): at a round step that leaves room between them, the last frame always at the end.
pub fn ruler(last_frame: i32, width: f32, measure: &dyn Fn(&str) -> f32) -> Vec<(f32, String)> {
    if last_frame <= 0 {
        return Vec::new();
    }
    let track = track_width(width);
    let last = last_frame.to_string();
    let widest = measure(&last) + 24.;
    let step = [1, 2, 5, 10, 20, 25, 50, 100, 200, 250, 500, 1000, 2000, 5000]
        .into_iter()
        .find(|&s| s as f32 * track / last_frame as f32 >= widest)
        .unwrap_or(10_000);
    let last_x = LABEL_WIDTH + track - measure(&last);
    let mut out = Vec::new();
    let mut f = 0;
    while f < last_frame {
        let label = f.to_string();
        let x = x_of(f64::from(f), last_frame, width);
        if x + measure(&label) + 8. > last_x {
            break;
        }
        out.push((x, label));
        f += step;
    }
    out.push((last_x, last));
    out
}

/// The frame a drag at `x` lands on (AP-NOTE-27): where the playhead was parked, or an exported note's frame, when
/// one is within 6 px; otherwise `frame`. Returns what it snapped to.
pub fn snap(frame: i32, x: f32, parked: f64, markers: &[LaneMarker], last_frame: i32, width: f32) -> (i32, Option<String>) {
    let mut targets: Vec<(i32, String)> = Vec::new();
    let parked = parked.round() as i32;
    if parked >= 1 {
        targets.push((parked, "playhead".into()));
    }
    for m in markers {
        if m.read_only && m.frame >= 1 && m.frame <= last_frame {
            targets.push((m.frame, m.text.clone()));
        }
    }
    let best = targets
        .into_iter()
        .map(|(f, name)| ((x_of(f64::from(f), last_frame, width) - x).abs(), f, name))
        .filter(|(d, _, _)| *d <= SNAP_PIXELS)
        .min_by(|a, b| a.0.total_cmp(&b.0));
    match best {
        Some((_, f, name)) => (f, Some(name)),
        None => (frame, None),
    }
}

/// The lanes' accessible help (AP-NOTE-30): "3 notes. Frame 12 of 54. Selected: <tip's first line>".
pub fn announce(count: usize, frame: f64, last_frame: i32, selected_tip: Option<&str>) -> String {
    let notes = if count == 1 { "1 note".to_owned() } else { format!("{count} notes") };
    let at = if last_frame > 0 { format!(" Frame {} of {last_frame}.", frame.round()) } else { String::new() };
    let selected = selected_tip.map(|t| format!(" Selected: {}", t.lines().next().unwrap_or(""))).unwrap_or_default();
    format!("{notes}.{at}{selected}")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn m(key: &str, frame: i32, lane: Lane, text: &str) -> LaneMarker {
        LaneMarker {
            key: key.into(),
            frame,
            lane,
            text: text.into(),
            read_only: lane == Lane::FromAnim,
            can_retime: lane != Lane::FromAnim,
            problem: false,
            silent: false,
            kind: NoteKind::Notify,
            tip: text.into(),
        }
    }

    /// 6 px a character.
    fn measure(s: &str) -> f32 {
        s.chars().count() as f32 * 6.
    }

    #[test]
    fn zoom_gives_each_frame_its_least_width_and_scrolls_when_the_lanes_are_short() {
        // 84 frames at 14 px: 1176 plus the label column and the inset; a 600 px viewport scrolls, a 2000 px one doesn't.
        let need = LABEL_WIDTH + RIGHT_INSET + 84. * BASE_PX_PER_FRAME;
        assert_eq!(content_width(600., 84, 1.), need);
        assert_eq!(content_width(2000., 84, 1.), 2000.);
        assert_eq!(content_width(600., 0, 1.), 600.);
        assert_eq!(max_scroll(need, 600.), need - 600.);
        assert_eq!(max_scroll(500., 600.), 0.);
        // Half the zoom is half the frame width.
        assert_eq!(content_width(600., 84, 0.5), LABEL_WIDTH + RIGHT_INSET + 84. * 7.);
    }

    #[test]
    fn zoom_steps_stay_in_range_and_come_back() {
        assert_eq!(zoom_step(1., 1), 1.1);
        assert_eq!(zoom_step(zoom_step(1., 1), -1), 1.);
        // Out four steps and back in four lands on 100%, not 99%.
        let out = (0..4).fold(1., |z, _| zoom_step(z, -1));
        assert_eq!(out, 0.67);
        assert_eq!((0..4).fold(out, |z, _| zoom_step(z, 1)), 1.);
        // An odd zoom steps to the next level.
        assert_eq!(zoom_step(0.99, 1), 1.);
        assert_eq!(zoom_step(ZOOM_MAX, 1), ZOOM_MAX);
        assert_eq!(zoom_step(ZOOM_MIN, -1), ZOOM_MIN);
        assert_eq!(zoom_step(1., 0), 1.);
    }

    #[test]
    fn zoom_keeps_the_frame_under_the_cursor() {
        let (viewport, last) = (600., 100);
        let (old, new) = (content_width(viewport, last, 1.), content_width(viewport, last, 2.));
        let (cursor, scroll) = (300., 100.);
        let frame = frame_at(to_content(cursor, scroll), last, old);
        let now = zoom_scroll(scroll, cursor, old, new, viewport);
        let after = frame_at(to_content(cursor, now), last, new);
        assert!((frame - after).abs() < 0.01, "{frame} vs {after}");
        // Never scrolled past either end.
        assert_eq!(zoom_scroll(0., LABEL_WIDTH, old, new, viewport), 0.);
        assert!(zoom_scroll(9999., 599., old, new, viewport) <= max_scroll(new, viewport));
    }

    #[test]
    fn reveal_pages_to_a_playhead_out_of_view_and_leaves_one_in_view() {
        let (content, viewport) = (2000., 600.);
        assert_eq!(reveal(0., 300., content, viewport), 0.);
        assert_eq!(reveal(0., 900., content, viewport), 900. - LABEL_WIDTH - 40.);
        assert_eq!(reveal(500., 120., content, viewport), 0.);
        assert_eq!(reveal(0., 5000., content, viewport), max_scroll(content, viewport));
        // The label column doesn't scroll.
        assert_eq!(to_content(40., 300.), 40.);
        assert_eq!(to_content(200., 300.), 500.);
    }

    #[test]
    fn ap_note_23_pills_stack_into_rows_then_share_the_emptiest() {
        let lanes = [Lane::Notes];
        // Five notes on one frame: three rows, then the emptiest row again.
        let markers: Vec<LaneMarker> = (0..5).map(|i| m(&format!("n{i}"), 10, Lane::Notes, "Sound · a")).collect();
        let l = layout(&lanes, &markers, 100, 498., &measure);
        assert_eq!(l.rows, [3]);
        let rows: Vec<usize> = l.pills.iter().map(|p| p.row).collect();
        assert_eq!(rows, [0, 1, 2, 0, 0]);
        // The lane is three pills tall, the dock below it.
        assert!((l.height - (TOP + RULER_HEIGHT + LANE_GAP + 3. * 2. + 3. * PILL_HEIGHT + 2. * 2. + BOTTOM)).abs() < 1e-3);
    }

    #[test]
    fn ap_note_23_a_pill_runs_to_its_text_or_the_next_pill_and_drops_text_when_narrow() {
        let lanes = [Lane::Notes];
        // Track 400 px wide over 100 frames: 4 px a frame.
        let markers = vec![m("a", 10, Lane::Notes, "Sound · long_alias_name"), m("b", 15, Lane::Notes, "Show Weapon"), m("c", 80, Lane::Notes, "x")];
        let l = layout(&lanes, &markers, 100, 498., &measure);
        let a = &l.pills[0];
        assert_eq!((a.x, a.row), (124., 0));
        // b is 20 px on: within 64 px, so it goes to a second row; a runs to its text's end (23 chars · 6 + 15).
        assert_eq!(l.pills[1].row, 1);
        assert!((a.w - (23. * 6. + 15.)).abs() < 1e-3);
        // c follows a in row 0, and a stops 2 px short of it when the text would reach it.
        assert_eq!(l.pills[2].row, 0);
        // "x" makes a 21 px pill: under 26 px a pill draws no text.
        assert!(!l.pills[2].show_text);
        assert!(a.show_text);
    }

    #[test]
    fn ap_note_23_a_note_past_the_end_is_pinned_right_with_its_frame() {
        let lanes = [Lane::Notes];
        let markers = vec![m("a", 140, Lane::Notes, "Sound")];
        let l = layout(&lanes, &markers, 100, 498., &measure);
        let p = &l.pills[0];
        assert!(p.past_end);
        assert_eq!(p.label, "Sound  → 140");
        assert!((p.x + p.w - (498. - 2.)).abs() < 1e-3);
    }

    #[test]
    fn ap_note_23_the_ruler_steps_round_and_ends_on_the_last_frame() {
        let r = ruler(54, 498., &measure);
        // "54" is 12 px + 24 = 36 px a label; 400/54 px a frame → a step of 5.
        assert_eq!(r[0], (LABEL_WIDTH, "0".to_owned()));
        assert_eq!(r[1].1, "5");
        assert_eq!(r.last().unwrap().1, "54");
        assert!((r.last().unwrap().0 - (LABEL_WIDTH + 400. - 12.)).abs() < 1e-3);
        assert!(ruler(0, 498., &measure).is_empty());
    }

    #[test]
    fn ap_note_23_a_problem_label_and_the_lanes_without_markers() {
        let mut p = m("a", 1, Lane::Notes, "Sound");
        p.problem = true;
        assert_eq!(label(&p, false), "⚠ Sound");
        let l = layout(&[Lane::Notes, Lane::Fx, Lane::Sound], &[], 0, 498., &measure);
        assert_eq!(l.rows, [1, 1, 1]);
        assert_eq!(l.lane_tops[0], TOP + RULER_HEIGHT + LANE_GAP);
    }

    #[test]
    fn ap_note_27_snaps_to_the_parked_playhead_and_exports_within_six_px() {
        let markers = vec![m("e", 50, Lane::FromAnim, "fire")];
        // 4 px a frame: frame 52 is 8 px from 50.
        assert_eq!(snap(51, x_of(51., 100, 498.), 0., &markers, 100, 498.), (50, Some("fire".into())));
        assert_eq!(snap(52, x_of(52., 100, 498.), 0., &markers, 100, 498.), (52, None));
        assert_eq!(snap(20, x_of(21., 100, 498.), 21.4, &markers, 100, 498.), (21, Some("playhead".into())));
    }

    #[test]
    fn ap_note_08_the_lanes_have_the_body_under_the_transport_and_scroll_when_squeezed() {
        // The list is beside them, so the lanes take the whole height under the transport row.
        assert!((lanes_band(600., 100.) - (600. - TRANSPORT_HEIGHT - 2. - titanium::hscroll::BAR)).abs() < 1e-3);
        // Tight: never below 64 (they scroll).
        assert_eq!(lanes_band(90., 180.), MIN_LANES_HEIGHT);
        // Unknown height: their natural height.
        assert_eq!(lanes_band(0., 90.), 90.);
    }

    #[test]
    fn ap_note_27_a_drag_starts_after_three_px_keeps_its_grab_clamps_and_goes_quarter_speed_with_shift() {
        assert!(!past_slop(100., 102.9) && past_slop(100., 103.) && past_slop(100., 97.));
        let markers = [m("a", 40, Lane::Notes, "a")];
        let (last, width) = (100, 1000.);
        let x40 = x_of(40., last, width);
        // Grabbed 5 px right of the pill's frame; moving by one frame's width moves the frame by one.
        let per_frame = track_width(width) / 100.;
        let s = drag_step(x40 + 5., 40, x40 + 5., x40 + 5., x40 + 5. + per_frame * 10., false, true, 0., &markers, last, width);
        assert_eq!(s.frame, 50);
        assert!(s.snapped.is_none());
        // Shift: a quarter of the way.
        let s = drag_step(x40 + 5., 40, x40 + 5., x40 + 5., x40 + 5. + per_frame * 40., true, true, 0., &markers, last, width);
        assert_eq!(s.frame, 50);
        // Clamped to 1..last.
        let s = drag_step(x40, 40, x40, x40, x40 - 5000., false, true, 0., &markers, last, width);
        assert_eq!(s.frame, 1);
        let s = drag_step(x40, 40, x40, x40, x40 + 5000., false, true, 0., &markers, last, width);
        assert_eq!(s.frame, last);
    }

    #[test]
    fn ap_note_28_up_down_pick_the_note_nearest_the_playhead_in_the_lane() {
        let markers = [m("a", 10, Lane::Notes, "a"), m("b", 60, Lane::Notes, "b"), m("c", 30, Lane::FromAnim, "c")];
        assert_eq!(nearest_in_lane(&markers, Lane::Notes, 50., 100), Some(1));
        assert_eq!(nearest_in_lane(&markers, Lane::Notes, 20., 100), Some(0));
        assert_eq!(nearest_in_lane(&markers, Lane::FromAnim, 0., 100), Some(2));
        assert_eq!(nearest_in_lane(&markers, Lane::Notes, 0., 100).map(|i| markers[i].key.as_str()), Some("a"));
        assert_eq!(nearest_in_lane(&[], Lane::Notes, 0., 100), None);
    }

    #[test]
    fn ap_note_14_hits_prefer_the_pill_drawn_on_top_and_lanes_answer_by_y() {
        let lanes = [Lane::Notes, Lane::Fx];
        let markers = vec![m("a", 10, Lane::Notes, "Sound"), m("b", 10, Lane::Fx, "Play Fx")];
        let l = layout(&lanes, &markers, 100, 498., &measure);
        let b = l.pills.iter().find(|p| p.marker == 1).unwrap();
        assert_eq!(l.hit(b.x + 2., b.y + 5.).map(|p| p.marker), Some(1));
        assert_eq!(l.lane_at(b.y + 5.), Some(1));
        assert_eq!(l.hit(400., b.y + 5.), None);
        assert!((frame_at(x_of(37., 100, 498.), 100, 498.) - 37.).abs() < 1e-3);
    }

    #[test]
    fn ap_note_30_the_lanes_announce_count_frame_and_selection() {
        assert_eq!(announce(3, 12.2, 54, Some("Sound · wpn_fire  ·  frame 3  ·  Note 1\n⚠ x")), "3 notes. Frame 12 of 54. Selected: Sound · wpn_fire  ·  frame 3  ·  Note 1");
        assert_eq!(announce(1, 0., 0, None), "1 note.");
    }
}
