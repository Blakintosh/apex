//! The preview loader's timing and look (new in the port: 0.4.4 said "Loading…" and nothing else). Pure: the render
//! thread's pass (`passes::loader`) and the pane's 2D stand-in both ask a [`LoaderClock`] what to draw at a time on
//! one clock ([`now`]), so a load that starts in the pane and ends in the viewport is one animation.
//!
//! The loader is the empty viewport's background while there is nothing to draw: a deep vignette, a soft diagonal
//! mist in the lighting's and the theme's colours, a quiet plane of round dots and a sparse constellation of softly
//! glowing nodes joined by hairlines, drifting at different depths. It is never drawn over a picture: a reload with a
//! model (or an image) on screen leaves that picture alone, and the status pill alone says it is loading.
//!
//! A load is quiet for [`DEBOUNCE`] (a quick one never shows a loader), then the loader eases in over [`EASE_IN`].
//! When the load ends (or a picture lands under it) it fades out over [`FADE_OUT`].
//!
//! The numbers the loader is drawn from ([`dot_pitch`], [`backdrop`], [`constellation`]) are the same in the
//! shader and in the kit's `LoaderCanvas` (the app's tests hold the two Rust copies to each other, and the pass's own
//! tests the shader to this one).

use std::f32::consts::TAU;
use std::sync::OnceLock;
use std::time::{Duration, Instant};

use ap_render_data::lighting::PreviewLightState;

use crate::environment::Light;

/// A load is not worth a loader until it has run this long (the pane's `LOADING_DELAY_MS`).
pub const DEBOUNCE: Duration = Duration::from_millis(150);
/// The loader comes up over this long.
pub const EASE_IN: Duration = Duration::from_millis(120);
/// The loader goes over this long once there is something to show.
pub const FADE_OUT: Duration = Duration::from_millis(180);

/// The loader's clock: time since the process first asked. Every loader of the app reads this one, so the pane's
/// stand-in and the viewport's pass are in step.
pub fn now() -> Duration {
    static START: OnceLock<Instant> = OnceLock::new();
    START.get_or_init(Instant::now).elapsed()
}

/// What is going on, as the clock is told each time it is asked.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Want {
    /// No load.
    Idle,
    /// A load is running that nobody has waited out yet: the clock waits [`DEBOUNCE`] itself.
    Quiet,
    /// A load whose loader has been showing since this time (its owner waited the debounce).
    Since(Duration),
}

/// One moment of the loader.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LoaderFrame {
    /// The loader is up (easing in, in, or fading out): draw it, at `intensity`.
    pub shown: bool,
    /// 0 (not there) to 1 (the whole picture).
    pub intensity: f32,
    /// More frames are wanted without anything else changing.
    pub animating: bool,
}

impl LoaderFrame {
    pub const OFF: LoaderFrame = LoaderFrame { shown: false, intensity: 0.0, animating: false };

    /// How much of the picture the loader hides, 0 to 1 (the HDR output gives way to it by this much).
    pub fn cover(&self) -> f32 {
        if self.shown { self.intensity.clamp(0.0, 1.0) } else { 0.0 }
    }
}

/// The loader's state machine. Ask it with [`LoaderClock::tick`] every frame drawn.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct LoaderClock {
    /// When the load that isn't showing yet was first seen.
    pending_since: Option<Duration>,
    /// When the loader appeared.
    shown_since: Option<Duration>,
    /// The fade-out: when it began, and the intensity it began from.
    fade: Option<(Duration, f32)>,
    /// This load has had a picture on screen: if the picture goes, the loader eases in from then, not from the
    /// load's start.
    held: bool,
}

fn smoothstep(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

fn eased(now: Duration, since: Duration) -> f32 {
    smoothstep(now.saturating_sub(since).as_secs_f32() / EASE_IN.as_secs_f32())
}

impl LoaderClock {
    /// What to draw at `now`. `covered`: a picture is on screen (the previous model, an image), which the loader
    /// never draws over.
    pub fn tick(&mut self, now: Duration, want: Want, covered: bool) -> LoaderFrame {
        let loading = want != Want::Idle;
        if !loading || covered {
            self.pending_since = None;
            self.held = loading;
            if let Some(since) = self.shown_since.take() {
                let from = self.intensity(now, since);
                if from > 0.0 {
                    self.fade = Some((now, from));
                }
            }
        } else if self.shown_since.is_none() {
            match want {
                Want::Since(at) => self.shown_since = Some(if self.held { now } else { at.min(now) }),
                _ => {
                    let first = *self.pending_since.get_or_insert(now);
                    if now.saturating_sub(first) >= DEBOUNCE {
                        self.shown_since = Some(first + DEBOUNCE);
                    }
                }
            }
            if self.shown_since.is_some() {
                self.pending_since = None;
                self.held = false;
            }
        }
        self.frame(now)
    }

    /// The fade's intensity at `now`; 0 once it is over.
    fn fading(&self, now: Duration) -> f32 {
        self.fade.map_or(0.0, |(since, from)| from * (1.0 - smoothstep(now.saturating_sub(since).as_secs_f32() / FADE_OUT.as_secs_f32())))
    }

    /// A loader shown since `since`, at `now`: its ease, and no lower than a fade it took over from (no dip to
    /// nothing when a load starts while the last one's loader is still going).
    fn intensity(&self, now: Duration, since: Duration) -> f32 {
        eased(now, since).max(self.fading(now))
    }

    fn frame(&mut self, now: Duration) -> LoaderFrame {
        if let Some(since) = self.shown_since {
            return LoaderFrame { shown: true, intensity: self.intensity(now, since), animating: true };
        }
        if self.fade.is_some() {
            let left = self.fading(now);
            if left > 0.0 {
                return LoaderFrame { shown: true, intensity: left, animating: true };
            }
            self.fade = None;
        }
        // A load being waited out needs a frame when its wait is over.
        LoaderFrame { animating: self.pending_since.is_some(), ..LoaderFrame::OFF }
    }

    /// A loader that has been showing somewhere else since `since` (the pane's stand-in, before there was a viewport)
    /// carries on here.
    pub fn adopt(&mut self, since: Duration) {
        if self.shown_since.is_none() {
            self.shown_since = Some(since);
            self.pending_since = None;
            self.fade = None;
            self.held = false;
        }
    }

    /// Nothing showing, nothing waited for (the loader is switched off).
    pub fn reset(&mut self) {
        *self = LoaderClock::default();
    }

    /// The loader is on screen (in, or fading out).
    pub fn is_showing(&self) -> bool {
        self.shown_since.is_some() || self.fade.is_some()
    }

    /// When the loader appeared, while a load is showing.
    pub fn shown_since(&self) -> Option<Duration> {
        self.shown_since
    }
}

/// The colours the loader is drawn in: the UI theme's, as display (sRGB) values 0 to 1.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LoaderLook {
    /// The empty viewport's colour at its edges and at its centre.
    pub background: [f32; 3],
    pub background_lift: [f32; 3],
    /// The theme's accent, and a lighter step of it.
    pub accent: [f32; 3],
    pub accent_lift: [f32; 3],
    /// A dot of the plane.
    pub dot: [f32; 3],
    /// A light theme: the mist darkens, not brightens.
    pub light: bool,
}

impl Default for LoaderLook {
    /// Graphite, for a renderer no UI has dressed.
    fn default() -> Self {
        let c = |r: u8, g: u8, b: u8| [f32::from(r) / 255.0, f32::from(g) / 255.0, f32::from(b) / 255.0];
        LoaderLook { background: c(18, 20, 24), background_lift: c(26, 29, 36), accent: c(98, 154, 248), accent_lift: c(130, 198, 255), dot: c(188, 204, 224), light: false }
    }
}

/// The two colours a lighting state lends the loader (a warm gold morning, a studio white-blue day, a burnt copper
/// sunset, a deep indigo night); an SSI's sky is taken as Day.
pub fn light_tints(light: &Light) -> ([f32; 3], [f32; 3]) {
    let c = |r: u8, g: u8, b: u8| [f32::from(r) / 255.0, f32::from(g) / 255.0, f32::from(b) / 255.0];
    match light {
        Light::Preset(PreviewLightState::Morning) => (c(255, 204, 148), c(152, 188, 242)),
        Light::Preset(PreviewLightState::Sunset) => (c(255, 136, 76), c(196, 98, 168)),
        Light::Preset(PreviewLightState::Night) => (c(86, 118, 245), c(148, 96, 232)),
        Light::Preset(PreviewLightState::Day) | Light::Ssi(_) => (c(168, 212, 255), c(232, 242, 255)),
    }
}

// ── The picture ─────────────────────────────────────────────────────────────────────────────────────────────────
// Kept in step with `SOURCE` in `passes::loader` and with titanium's `loader_canvas`.

/// The dot plane's pitch in logical pixels for a viewport `width` logical pixels wide: 16, or 12 in a small pane.
pub fn dot_pitch(width: f32) -> f32 {
    if width < 300.0 { 12.0 } else { 16.0 }
}

/// A dot's radius, logical pixels.
pub const DOT_RADIUS: f32 = 0.8;

/// The most nodes and edges the constellation has (the shader's arrays).
pub const MAX_NODES: usize = 30;
pub const MAX_EDGES: usize = 96;

/// A small integer hash, 0 to 1 (integer steps, so a shader computes the same one).
pub fn hash(a: u32, b: u32) -> f32 {
    let mut h = a.wrapping_mul(374_761_393).wrapping_add(b.wrapping_mul(668_265_263));
    h = (h ^ (h >> 13)).wrapping_mul(1_274_126_177);
    h ^= h >> 16;
    (h & 0xFFFF) as f32 / 65535.0
}

fn mix(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

fn mix3(a: [f32; 3], b: [f32; 3], t: f32) -> [f32; 3] {
    [mix(a[0], b[0], t), mix(a[1], b[1], t), mix(a[2], b[2], t)]
}

fn smooth(e0: f32, e1: f32, x: f32) -> f32 {
    smoothstep((x - e0) / (e1 - e0))
}

/// The two colours the mist and the constellation are in: the theme's accent leaning to the lighting's.
pub fn tints_of(look: &LoaderLook, tints: ([f32; 3], [f32; 3])) -> ([f32; 3], [f32; 3]) {
    (mix3(look.accent, tints.0, 0.4), mix3(look.accent_lift, tints.1, 0.5))
}

/// The empty viewport under the loader at a point `at` (logical pixels) of a viewport `extent` across, at `time`
/// seconds: the vignette and the mist. Also how much mist is there (0 to about 1), which lifts the dots in it.
pub fn backdrop(at: (f32, f32), extent: (f32, f32), time: f32, look: &LoaderLook, tints: ([f32; 3], [f32; 3])) -> ([f32; 3], f32) {
    let (w, h) = (extent.0.max(1.0), extent.1.max(1.0));
    let (nx, ny) = (at.0 / w, at.1 / h);
    // The vignette: the lift in the middle, deepening to past the background in the corners.
    let centre = smooth(0.0, 1.0, 1.0 - ((nx - 0.5) * 1.2).hypot((ny - 0.47) * 1.35));
    let corner = look.background.map(|c| c * if look.light { 0.97 } else { 0.78 });
    let base = mix3(corner, look.background_lift, centre);
    // The mist: a soft band rising to the right, drifting, its density stirred slowly along it.
    let (qx, qy) = ((at.0 - w * 0.5) / h, (at.1 - h * 0.5) / h);
    let t = time;
    let (ox, oy) = (0.05 * (t * 0.11).sin(), 0.04 * (t * 0.083).cos());
    let (dx, dy) = (0.85, -0.527);
    let along = (qx - ox) * dx + (qy - oy) * dy;
    let across = (qx - ox) * -dy + (qy - oy) * dx;
    let band = (-(across / 0.25).powi(2)).exp();
    let stir = 0.68 + 0.32 * (along * 2.6 + t * 0.17).sin() * (across * 4.2 - t * 0.13).cos();
    let (bx, by) = (-0.18 + 0.06 * (t * 0.07).sin(), 0.06 + 0.04 * (t * 0.09).cos());
    let bloom = (-((qx - bx).powi(2) + (qy - by).powi(2)) / 0.07).exp();
    let breath = 0.92 + 0.08 * (t * 0.23).sin();
    let mist = (band * stir * 0.8 + bloom * 0.35) * breath;
    let (a, b) = tints_of(look, tints);
    let tint = mix3(a, b, smooth(-0.55, 0.65, along + 0.08 * (t * 0.06).sin()));
    let amount = mist * 0.13;
    let mut out = [0.0; 3];
    for i in 0..3 {
        // Light is added on a dark theme (a screen) and taken away on a light one (a multiply towards the tint).
        out[i] = if look.light { base[i] * (1.0 - amount * 1.6 * (1.0 - tint[i])) } else { 1.0 - (1.0 - base[i]) * (1.0 - (tint[i] * amount)) };
    }
    (out, mist)
}

/// The centre of the plane's dot (`column`, `row`), logical pixels: half a pixel into its cell's middle pixel, so at
/// 100% scale a dot is centred on a pixel, not smeared over four.
pub fn dot_centre(column: u32, row: u32, pitch: f32) -> (f32, f32) {
    ((column as f32 + 0.5) * pitch + 0.5, (row as f32 + 0.5) * pitch + 0.5)
}

/// How much a dot of the plane at `n` (0 to 1 across the viewport each way) shows, 0 to 1, with `mist` of mist on it.
pub fn dot_alpha(n: (f32, f32), mist: f32) -> f32 {
    let fade = 1.0 - smooth(0.2, 0.78, ((n.0 - 0.5) * 1.1).hypot(n.1 - 0.5)) * 0.75;
    (0.07 + mist * 0.12) * fade
}

/// How much of the constellation shows at `n`: all of it in the middle, less towards the frame.
pub fn network_fade(n: (f32, f32)) -> f32 {
    1.0 - smooth(0.3, 0.8, (n.0 - 0.5).hypot((n.1 - 0.5) * 1.1)) * 0.6
}

/// A line of the constellation's full width, logical pixels, at `scale` physical pixels to the logical: a hairline,
/// and never thinner than a physical pixel.
pub fn hairline(scale: f32) -> f32 {
    0.75f32.max(1.0 / scale.max(0.25))
}

/// One node of the constellation at a moment: where it is (logical pixels), its core's radius and how bright it is
/// (0 to 1, its depth and its breath).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Node {
    pub x: f32,
    pub y: f32,
    pub radius: f32,
    pub glow: f32,
}

/// A hairline between two nodes, how much it shows (0 to 1), and the position (0 to 1 along `a` → `b`) of a quiet
/// travelling light pulse when one is crossing it (`-1.0` when idle).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Edge {
    pub a: (f32, f32),
    pub b: (f32, f32),
    pub alpha: f32,
    pub pulse: f32,
}

/// The constellation of a viewport `extent` across (logical pixels) at `time` seconds: a layered field of nodes on a
/// jittered grid overhanging the frame, drifting smoothly by depth, linked by proximity hairlines that form and
/// dissolve as nodes pass each other, with quiet light pulses gliding along strands and gently waking the nodes they
/// reach.
pub fn constellation(extent: (f32, f32), time: f32) -> (Vec<Node>, Vec<Edge>) {
    let (w, h) = (extent.0.max(1.0), extent.1.max(1.0));
    let columns = ((w / 120.0).round() as usize).clamp(2, 6);
    let rows = ((h / 100.0).round() as usize).clamp(2, 5);
    // Overhang the frame slightly so outer strands enter and leave cleanly.
    let (cw, ch) = (w * 1.18 / columns as f32, h * 1.18 / rows as f32);
    let (x0, y0) = (-w * 0.09, -h * 0.09);
    let t = time;
    // Gentle parallax sway: nearer nodes travel further than distant ones.
    let (sx, sy) = ((t * 0.16).sin() * 11.0, (t * 0.12).cos() * 8.0);
    let count = (columns * rows).min(MAX_NODES);
    let mut nodes = Vec::with_capacity(count);
    let mut depth = Vec::with_capacity(count);
    for r in 0..rows {
        for c in 0..columns {
            if nodes.len() == MAX_NODES {
                break;
            }
            let k = (r * columns + c) as u32;
            let (h1, h2, h3, h4) = (hash(k, 1), hash(k, 2), hash(k, 3), hash(k, 4));
            let z = h3;
            let orbit = (0.14 + 0.16 * z) * cw.min(ch);
            let x = x0 + (c as f32 + 0.16 + 0.68 * h1) * cw + orbit * (t * (0.16 + 0.18 * h2) + h4 * TAU).sin() + sx * z;
            let y = y0 + (r as f32 + 0.16 + 0.68 * h2) * ch + orbit * (t * (0.14 + 0.17 * h1) + h3 * TAU).cos() + sy * z;
            let breath = 0.84 + 0.16 * (t * (0.55 + 0.45 * h4) + h1 * TAU).sin();
            nodes.push(Node { x, y, radius: 1.15 + 1.35 * z, glow: (0.42 + 0.50 * z) * breath });
            depth.push(z);
        }
    }
    // Proximity-based links: strands form and dissolve organically as nodes drift.
    let reach = 1.44 * cw.max(ch);
    let mut raw: Vec<(usize, usize, Edge)> = Vec::new();
    for i in 0..nodes.len() {
        for j in (i + 1)..nodes.len() {
            let (a, b) = (nodes[i], nodes[j]);
            let length = (b.x - a.x).hypot(b.y - a.y);
            if length >= reach {
                continue;
            }
            let alpha = smooth(reach, reach * 0.38, length) * (0.42 + 0.58 * depth[i].min(depth[j]));
            if alpha <= 0.008 {
                continue;
            }
            // Occasional quiet light pulse gliding along strong strands.
            let pair = (i as u32).wrapping_mul(37).wrapping_add(j as u32);
            let seed = hash(pair, 9);
            let period = 3.2 + 4.4 * hash(pair, 10);
            let phase = (t / period + seed).rem_euclid(1.0);
            let pulse = if alpha > 0.24 && phase < 0.24 {
                let p = phase / 0.24;
                if seed < 0.5 { p } else { 1.0 - p }
            } else {
                -1.0
            };
            raw.push((i, j, Edge { a: (a.x, a.y), b: (b.x, b.y), alpha, pulse }));
        }
    }
    if raw.len() > MAX_EDGES {
        raw.sort_by(|x, y| y.2.alpha.total_cmp(&x.2.alpha));
        raw.truncate(MAX_EDGES);
    }
    // A travelling pulse gently wakes the node it departs from or arrives at.
    for &(i, j, e) in &raw {
        if e.pulse >= 0.0 {
            let wake_a = (1.0 - smooth(0.0, 0.24, e.pulse)) * e.alpha * 0.36;
            let wake_b = smooth(0.76, 1.0, e.pulse) * e.alpha * 0.36;
            nodes[i].glow = (nodes[i].glow + wake_a).min(1.0);
            nodes[j].glow = (nodes[j].glow + wake_b).min(1.0);
        }
    }
    let edges = raw.into_iter().map(|(_, _, e)| e).collect();
    (nodes, edges)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ms(n: u64) -> Duration {
        Duration::from_millis(n)
    }

    #[test]
    fn a_load_shorter_than_the_debounce_never_shows_a_loader() {
        let mut c = LoaderClock::default();
        for t in [0, 40, 149] {
            let f = c.tick(ms(t), Want::Quiet, false);
            assert_eq!((f.shown, f.intensity), (false, 0.0), "{t} ms");
            assert!(f.animating, "a frame is wanted when the wait is over");
        }
        // It ended at 149 ms: nothing was shown, so nothing fades, and no more frames are asked for.
        assert_eq!(c.tick(ms(149), Want::Idle, true), LoaderFrame::OFF);
        assert!(!c.is_showing());
        assert_eq!(c.tick(ms(5000), Want::Idle, true), LoaderFrame::OFF);
    }

    #[test]
    fn past_the_debounce_the_loader_eases_in_over_120_ms() {
        let mut c = LoaderClock::default();
        c.tick(ms(1000), Want::Quiet, false);
        let at = |c: &mut LoaderClock, t: u64| c.tick(ms(t), Want::Quiet, false);
        let first = at(&mut c, 1150);
        assert_eq!((first.shown, first.intensity), (true, 0.0), "it appears at 150 ms, from nothing");
        let half = at(&mut c, 1210).intensity;
        assert!((half - 0.5).abs() < 1e-3, "halfway through the ease: {half}");
        assert!(at(&mut c, 1180).intensity < half && half < at(&mut c, 1240).intensity);
        assert_eq!(at(&mut c, 1270).intensity, 1.0);
        assert_eq!(at(&mut c, 9000).intensity, 1.0, "and stays in while the load runs");
        // A late first frame past the debounce doesn't restart the ease from that frame: it started at 150 ms.
        let mut late = LoaderClock::default();
        late.tick(ms(0), Want::Quiet, false);
        assert_eq!(late.tick(ms(400), Want::Quiet, false).intensity, 1.0);
    }

    #[test]
    fn a_loader_its_owner_debounced_starts_at_the_time_it_is_given() {
        let mut c = LoaderClock::default();
        let f = c.tick(ms(2060), Want::Since(ms(2000)), false);
        assert!(f.shown && (f.intensity - 0.5).abs() < 1e-3, "{f:?}");
        assert_eq!(c.shown_since(), Some(ms(2000)));
        // A time in the future (two clocks read a moment apart) is taken as now.
        let mut ahead = LoaderClock::default();
        assert_eq!(ahead.tick(ms(10), Want::Since(ms(50)), false).intensity, 0.0);
        assert_eq!(ahead.shown_since(), Some(ms(10)));
    }

    #[test]
    fn a_picture_on_screen_is_never_drawn_over() {
        // A reload with the previous model drawn: nothing, and no frames asked for on the loader's account.
        let mut hot = LoaderClock::default();
        for t in [0, 200, 900] {
            assert_eq!(hot.tick(ms(t), Want::Quiet, true), LoaderFrame::OFF);
            assert_eq!(hot.tick(ms(t), Want::Since(ms(0)), true), LoaderFrame::OFF);
        }
        assert!(!hot.is_showing());
        // The picture goes mid-load (the render was cleared): the loader eases in from then, not at once.
        let f = hot.tick(ms(1000), Want::Since(ms(0)), false);
        assert!(f.shown && f.intensity == 0.0, "{f:?}");
        assert_eq!(hot.tick(ms(1120), Want::Since(ms(0)), false).intensity, 1.0);
        // A picture landing under a loader that is up (the first frame of the new model) fades it.
        let f = hot.tick(ms(1200), Want::Since(ms(0)), true);
        assert!(f.shown && f.intensity == 1.0 && f.animating, "{f:?}");
        assert!(hot.tick(ms(1290), Want::Since(ms(0)), true).intensity < 0.6);
    }

    #[test]
    fn the_end_of_a_shown_load_is_a_short_fade_and_then_nothing() {
        let mut c = LoaderClock::default();
        c.tick(ms(1000), Want::Since(ms(0)), false);
        let start = c.tick(ms(1000), Want::Idle, true);
        assert_eq!(start, LoaderFrame { shown: true, intensity: 1.0, animating: true });
        let mid = c.tick(ms(1090), Want::Idle, true);
        assert!((mid.intensity - 0.5).abs() < 1e-3 && mid.animating, "{mid:?}");
        assert!(c.is_showing());
        let end = c.tick(ms(1000) + FADE_OUT, Want::Idle, true);
        assert_eq!(end, LoaderFrame::OFF, "settled: no loader and no more frames");
        assert!(!c.is_showing());
    }

    #[test]
    fn a_load_that_ends_mid_ease_fades_from_where_it_got_to() {
        let mut c = LoaderClock::default();
        c.tick(ms(60), Want::Since(ms(0)), false);
        let f = c.tick(ms(60), Want::Idle, true);
        assert!((f.intensity - 0.5).abs() < 1e-3, "{f:?}");
        assert!((c.tick(ms(150), Want::Idle, true).intensity - 0.25).abs() < 1e-3, "half the fade: half of that");
    }

    #[test]
    fn a_new_load_during_the_fade_takes_over_without_a_dip() {
        let mut c = LoaderClock::default();
        c.tick(ms(1000), Want::Since(ms(0)), false);
        c.tick(ms(1000), Want::Idle, false);
        let fading = c.tick(ms(1040), Want::Idle, false).intensity;
        let mut last = fading;
        // The new load shows from 1050: the loader never drops below the fade, and is back in full by the ease's end.
        for t in (1050..1200).step_by(10) {
            let f = c.tick(ms(t), Want::Since(ms(1050)), false);
            assert!(f.shown && f.intensity >= c.fading(ms(t)) - 1e-6, "{t}: {f:?}");
            last = f.intensity;
        }
        assert_eq!(last, 1.0);
        // A quiet reload under the fade waits its own debounce; the fade carries on meanwhile.
        let mut q = LoaderClock::default();
        q.tick(ms(1000), Want::Since(ms(0)), false);
        q.tick(ms(1000), Want::Idle, false);
        let f = q.tick(ms(1050), Want::Quiet, false);
        assert!(f.shown && f.intensity > 0.0 && f.intensity < 1.0, "{f:?}");
        assert!(!q.tick(ms(1199), Want::Quiet, false).shown, "the fade is over, the debounce not yet");
        assert!(q.tick(ms(1201), Want::Quiet, false).shown);
    }

    #[test]
    fn a_loader_adopted_from_the_pane_carries_on_and_fades_when_the_model_lands() {
        let mut c = LoaderClock::default();
        c.adopt(ms(100));
        // The model's GPU copy is still being made: no second debounce, no second ease.
        let f = c.tick(ms(400), Want::Quiet, false);
        assert_eq!((f.shown, f.intensity), (true, 1.0));
        let fade = c.tick(ms(450), Want::Idle, true);
        assert!(fade.shown && fade.animating && fade.intensity == 1.0);
        // Adopting does nothing to a loader that is already showing.
        let mut own = LoaderClock::default();
        own.tick(ms(500), Want::Since(ms(400)), false);
        own.adopt(ms(0));
        assert_eq!(own.shown_since(), Some(ms(400)));
    }

    #[test]
    fn reset_drops_everything_and_the_cover_is_the_intensity() {
        let mut c = LoaderClock::default();
        c.tick(ms(1000), Want::Since(ms(0)), false);
        c.reset();
        assert_eq!(c.tick(ms(1001), Want::Idle, false), LoaderFrame::OFF);
        assert_eq!(LoaderFrame::OFF.cover(), 0.0);
        assert_eq!(LoaderFrame { shown: true, intensity: 0.4, animating: true }.cover(), 0.4);
        assert_eq!(LoaderFrame { shown: false, intensity: 0.4, animating: true }.cover(), 0.0);
    }

    #[test]
    fn the_dots_are_quiet_and_sparse() {
        assert_eq!((dot_pitch(299.0), dot_pitch(300.0), dot_pitch(1600.0)), (12.0, 16.0, 16.0));
        for n in [(0.5, 0.5), (0.0, 0.0), (1.0, 0.3)] {
            for mist in [0.0, 0.6, 1.2] {
                let a = dot_alpha(n, mist);
                assert!(a > 0.0 && a < 0.25, "{n:?} {mist}: {a}");
            }
        }
        assert!(dot_alpha((0.0, 0.0), 0.0) < dot_alpha((0.5, 0.5), 0.0), "fainter in the corners");
        assert!(dot_alpha((0.5, 0.5), 0.0) < dot_alpha((0.5, 0.5), 1.0), "lifted in the mist");
    }

    fn look(light: bool) -> LoaderLook {
        if light { LoaderLook { background: [0.9, 0.92, 0.94], background_lift: [0.96, 0.97, 0.98], accent: [0.2, 0.4, 0.85], accent_lift: [0.35, 0.55, 0.95], dot: [0.45, 0.48, 0.55], light } } else { LoaderLook::default() }
    }

    #[test]
    fn the_backdrop_is_a_vignette_and_a_mist_that_brightens_a_dark_theme_and_darkens_a_light_one() {
        let tints = light_tints(&Light::default());
        let (w, h) = (900.0, 600.0);
        let lum = |c: [f32; 3]| c[0] * 0.2126 + c[1] * 0.7152 + c[2] * 0.0722;
        for light in [false, true] {
            let l = look(light);
            let (corner, _) = backdrop((0.0, 0.0), (w, h), 2.0, &l, tints);
            let (middle, mist) = backdrop((w * 0.5, h * 0.47), (w, h), 2.0, &l, tints);
            assert!(mist > 0.3, "the mist crosses the middle: {mist}");
            assert!(corner.iter().chain(&middle).all(|v| (0.0..=1.0).contains(v)));
            if light {
                assert!(lum(middle) < lum(l.background_lift) + 1e-4, "a multiply never brightens");
                assert!(lum(middle) > 0.8, "and a light theme stays light: {middle:?}");
            } else {
                assert!(lum(corner) < lum(l.background), "the corners deepen past the background");
                assert!(lum(middle) > lum(l.background_lift), "the mist lifts the middle");
                assert!(lum(middle) - lum(l.background_lift) < 0.08, "a notch, not a glow: {middle:?}");
            }
        }
        // It drifts.
        let l = look(false);
        assert_ne!(backdrop((300.0, 300.0), (w, h), 1.0, &l, tints), backdrop((300.0, 300.0), (w, h), 9.0, &l, tints));
    }

    #[test]
    fn the_constellation_is_sparse_bounded_and_drifts_slowly() {
        for extent in [(180.0, 120.0), (640.0, 480.0), (1280.0, 720.0), (3840.0, 2160.0)] {
            let (nodes, edges) = constellation(extent, 12.0);
            assert!((4..=MAX_NODES).contains(&nodes.len()), "{extent:?}: {} nodes", nodes.len());
            assert!(edges.len() <= MAX_EDGES && edges.len() >= nodes.len() / 2, "{extent:?}: {} edges", edges.len());
            assert!(edges.iter().all(|e| e.alpha > 0.0 && e.alpha <= 1.0));
            assert!(nodes.iter().all(|n| n.radius >= 1.15 && n.radius <= 2.51 && n.glow > 0.0 && n.glow <= 1.0));
            assert!(edges.iter().all(|e| e.pulse == -1.0 || (0.0..=1.0).contains(&e.pulse)));
            // Most nodes are in the frame; a few overhang it.
            let inside = nodes.iter().filter(|n| n.x >= 0.0 && n.y >= 0.0 && n.x <= extent.0 && n.y <= extent.1).count();
            assert!(inside * 2 > nodes.len(), "{extent:?}");
        }
        // The same moment is the same picture; a sixtieth of a second moves no node by a pixel.
        assert_eq!(constellation((800.0, 600.0), 3.0), constellation((800.0, 600.0), 3.0));
        let (a, _) = constellation((800.0, 600.0), 3.0);
        let (b, _) = constellation((800.0, 600.0), 3.0 + 1.0 / 60.0);
        assert!(a.iter().zip(&b).all(|(p, q)| (p.x - q.x).hypot(p.y - q.y) < 1.0));
        let (c, _) = constellation((800.0, 600.0), 13.0);
        assert!(a.iter().zip(&c).any(|(p, q)| (p.x - q.x).hypot(p.y - q.y) > 4.0), "but it does move");
        assert_eq!(hash(0, 0), 0.0);
        assert_ne!(light_tints(&Light::Preset(PreviewLightState::Morning)), light_tints(&Light::Preset(PreviewLightState::Night)));
        assert_eq!(light_tints(&Light::Ssi("x".into())), light_tints(&Light::Preset(PreviewLightState::Day)));
    }
}
