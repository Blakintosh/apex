//! What the recoil preview's overlay draws and its readout says (C# `SprayTrace`, AP-PREV-64 and 65), measured from
//! the frames the driver steps: the view angles only, and only while the module says it computes them. Every value is an
//! engine angle in degrees, pitch negative up, yaw positive left.
//!
//! - **Burst**: starts with a round fired while no burst is open; rounds fired before then join it. A new burst clears
//!   the last one.
//! - **Shot peak** (a dot): from the step that fires a round until the step before the next round, the sample farthest
//!   from rest (largest √(pitch² + yaw²)). Rounds fired in the same step share it.
//! - **Climb**: the most the view went up (−pitch, never below 0). **Drift**: the yaw farthest from 0, signed.
//! - **Settle time**: from the start of the step that fired the burst's last round to the first sample from which the
//!   view stays within [`SETTLE_DEGREES`] of rest for [`SETTLE_HOLD_SECONDS`], or until the motion comes to rest. A
//!   burst whose motion comes to rest away from rest, or stops being stepped, first "doesn't return".
//!
//! Time is the sum of the steps' dt. Fixed buffers: adding a step allocates nothing.

use super::api::{Frame, Parts};

/// Within this of rest (degrees) the view counts as back.
pub const SETTLE_DEGREES: f32 = 0.05;

/// How long it must stay there (seconds): a spring passing through 0 hasn't settled.
pub const SETTLE_HOLD_SECONDS: f32 = 0.1;

pub const DOT_CAPACITY: usize = 512;
pub const TRAIL_CAPACITY: usize = 2048;

/// Closer than this (degrees) to the last trail point adds no point.
const TRAIL_STEP: f32 = 0.002;

/// (pitch, yaw).
pub type Vec2 = [f32; 2];

fn length(v: Vec2) -> f32 {
    (v[0] * v[0] + v[1] * v[1]).sqrt()
}

/// The measurements of the last burst.
pub struct SprayTrace {
    dots: Box<[Vec2; DOT_CAPACITY]>,
    dot_peak: Box<[f32; DOT_CAPACITY]>,
    trail: Box<[Vec2; TRAIL_CAPACITY]>,
    dot_start: usize,
    dot_count: usize,
    trail_start: usize,
    trail_count: usize,
    group_first: usize,
    group_size: usize,
    open: bool,
    time: f32,
    last_shot_at: f32,
    within: f32,
    has_burst: bool,
    shots: i32,
    view_supported: bool,
    climb: f32,
    drift: f32,
    settle_ms: Option<f32>,
    does_not_return: bool,
    current: Vec2,
    version: u64,
}

impl Default for SprayTrace {
    fn default() -> Self {
        SprayTrace {
            dots: Box::new([[0.0; 2]; DOT_CAPACITY]),
            dot_peak: Box::new([0.0; DOT_CAPACITY]),
            trail: Box::new([[0.0; 2]; TRAIL_CAPACITY]),
            dot_start: 0,
            dot_count: 0,
            trail_start: 0,
            trail_count: 0,
            group_first: 0,
            group_size: 0,
            open: false,
            time: 0.0,
            last_shot_at: 0.0,
            within: f32::NAN,
            has_burst: false,
            shots: 0,
            view_supported: true,
            climb: 0.0,
            drift: 0.0,
            settle_ms: None,
            does_not_return: false,
            current: [0.0; 2],
            version: 0,
        }
    }
}

impl SprayTrace {
    pub fn new() -> Self {
        Self::default()
    }

    /// A burst has started since the last [`SprayTrace::clear`].
    pub fn has_burst(&self) -> bool {
        self.has_burst
    }

    /// Rounds fired in the burst.
    pub fn shots(&self) -> i32 {
        self.shots
    }

    /// False when the last good step said the module doesn't compute view angles: nothing is measured.
    pub fn view_supported(&self) -> bool {
        self.view_supported
    }

    pub fn climb(&self) -> f32 {
        self.climb
    }

    pub fn drift(&self) -> f32 {
        self.drift
    }

    /// Milliseconds the view took to settle after the last round; `None` until it has.
    pub fn settle_ms(&self) -> Option<f32> {
        self.settle_ms
    }

    pub fn does_not_return(&self) -> bool {
        self.does_not_return
    }

    /// The latest sample (pitch, yaw).
    pub fn current(&self) -> Vec2 {
        self.current
    }

    /// Changes with every step that changed something (the overlay redraws only then).
    pub fn version(&self) -> u64 {
        self.version
    }

    pub fn dot_count(&self) -> usize {
        self.dot_count
    }

    /// Dot `i` (0 = oldest shown).
    pub fn dot(&self, i: usize) -> Vec2 {
        self.dots[(self.dot_start + i) % DOT_CAPACITY]
    }

    pub fn trail_count(&self) -> usize {
        self.trail_count
    }

    pub fn trail_point(&self, i: usize) -> Vec2 {
        self.trail[(self.trail_start + i) % TRAIL_CAPACITY]
    }

    /// One step of the preview: `shots` rounds fired at its start, `frame` what came back.
    pub fn add(&mut self, dt: f32, shots: u32, frame: &Frame) {
        if !frame.ok || !dt.is_finite() || dt <= 0.0 {
            return;
        }
        let view = frame.supported.intersects(Parts::VIEW_ANGLES);
        if view != self.view_supported {
            self.view_supported = view;
            if !view {
                self.clear_marks();
            }
            self.touch();
        }
        self.time += dt;
        if shots > 0 {
            if !self.open {
                self.start_burst();
            }
            self.shots =
                i32::try_from((i64::from(self.shots) + i64::from(shots)).min(i64::from(i32::MAX))).unwrap_or(i32::MAX);
            self.last_shot_at = self.time - dt;
            self.settle_ms = None;
            self.does_not_return = false;
            self.within = f32::NAN;
            if view {
                self.add_dots((shots as usize).min(DOT_CAPACITY));
            }
            self.touch();
        }
        if !view || !self.open {
            return;
        }

        let s = [frame.view_angles[0], frame.view_angles[1]];
        self.current = s;
        let reach = length(s);
        for i in 0..self.group_size {
            let at = (self.group_first + i) % DOT_CAPACITY;
            if reach > self.dot_peak[at] {
                self.dot_peak[at] = reach;
                self.dots[at] = s;
            }
        }
        self.add_trail(s);
        let climb = -s[0];
        if climb > self.climb {
            self.climb = climb;
        }
        if s[1].abs() > self.drift.abs() {
            self.drift = s[1];
        }
        if self.settle_ms.is_none() {
            if reach <= SETTLE_DEGREES {
                if self.within.is_nan() {
                    self.within = self.time;
                }
                if self.time - self.within >= SETTLE_HOLD_SECONDS - 1e-6 {
                    self.settle_ms = Some((self.within - self.last_shot_at) * 1000.0);
                    self.open = false;
                }
            } else {
                self.within = f32::NAN;
            }
        }
        self.touch();
    }

    /// The preview stopped stepping (the motion came to rest, or the quiet limit): a burst resting within
    /// [`SETTLE_DEGREES`] of rest has settled however short its hold, any other unsettled burst doesn't return.
    pub fn rest(&mut self) {
        if !self.open {
            return;
        }
        self.open = false;
        if self.settle_ms.is_none() && self.view_supported && self.shots > 0 {
            if self.within.is_nan() {
                self.does_not_return = true;
            } else {
                self.settle_ms = Some((self.within - self.last_shot_at) * 1000.0);
            }
            self.touch();
        }
    }

    /// Back to nothing measured (Reset, a new simulation).
    pub fn clear(&mut self) {
        self.clear_marks();
        self.open = false;
        self.has_burst = false;
        self.does_not_return = false;
        self.shots = 0;
        self.climb = 0.0;
        self.drift = 0.0;
        self.settle_ms = None;
        self.current = [0.0; 2];
        self.time = 0.0;
        self.last_shot_at = 0.0;
        self.within = f32::NAN;
        self.view_supported = true;
        self.touch();
    }

    fn start_burst(&mut self) {
        self.clear_marks();
        self.open = true;
        self.has_burst = true;
        self.shots = 0;
        self.climb = 0.0;
        self.drift = 0.0;
    }

    fn clear_marks(&mut self) {
        self.dot_start = 0;
        self.dot_count = 0;
        self.trail_start = 0;
        self.trail_count = 0;
        self.group_first = 0;
        self.group_size = 0;
    }

    fn add_dots(&mut self, count: usize) {
        self.group_first = (self.dot_start + self.dot_count) % DOT_CAPACITY;
        self.group_size = count;
        for _ in 0..count {
            let at = (self.dot_start + self.dot_count) % DOT_CAPACITY;
            self.dots[at] = [0.0; 2];
            self.dot_peak[at] = -1.0;
            if self.dot_count < DOT_CAPACITY {
                self.dot_count += 1;
            } else {
                self.dot_start = (self.dot_start + 1) % DOT_CAPACITY;
            }
        }
    }

    fn add_trail(&mut self, s: Vec2) {
        if self.trail_count > 0 {
            let last = self.trail_point(self.trail_count - 1);
            let (dx, dy) = (last[0] - s[0], last[1] - s[1]);
            if dx * dx + dy * dy < TRAIL_STEP * TRAIL_STEP {
                return;
            }
        }
        self.trail[(self.trail_start + self.trail_count) % TRAIL_CAPACITY] = s;
        if self.trail_count < TRAIL_CAPACITY {
            self.trail_count += 1;
        } else {
            self.trail_start = (self.trail_start + 1) % TRAIL_CAPACITY;
        }
    }

    fn touch(&mut self) {
        self.version += 1;
    }
}
