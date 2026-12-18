//! The inputs a weapon preview feeds its simulation, one display frame at a time (C# `RecoilDriver`, AP-PREV-62): the
//! trigger (rounds at the weapon's fire cadence while it is held; a tap fires one), the ADS fraction moving to hip or
//! ADS over the weapon's transition time, and the steps themselves. It asks for frames only while something moves: the
//! trigger is held or a shot is due, ADS is moving, or the motion hasn't come to rest (unchanged for
//! [`SETTLE_SECONDS`]), and never for longer than [`MAX_QUIET_SECONDS`] after the last input.

use super::api::{Frame, Simulation, Vec3};

/// The longest step sent: a hitch is one ordinary step, not a jump through the motion.
pub const MAX_STEP: f32 = 0.1;

/// Shorter frames are added to the next one.
pub const MIN_STEP: f32 = 0.0005;

pub const SETTLE_SECONDS: f32 = 0.25;

pub const MAX_QUIET_SECONDS: f32 = 10.0;

/// Largest change of any output (degrees, inches) between steps that still counts as at rest.
pub const STILLNESS: f32 = 1e-4;

/// A step the driver sent, for the spray trace.
#[derive(Debug, Clone, PartialEq)]
pub struct Stepped {
    pub dt: f32,
    pub ads: f32,
    pub shots: u32,
    pub frame: Frame,
}

/// The driver. UI thread, like the simulation.
pub struct RecoilDriver {
    simulation: Option<Box<dyn Simulation>>,
    held: bool,
    tap_pending: bool,
    was_firing: bool,
    since_shot: f32,
    still: f32,
    quiet: f32,
    carry: f32,
    aim: bool,
    ads: f32,
    rounds: i32,
    frame: Frame,
    /// Seconds between rounds while the trigger is held.
    pub fire_time: f32,
    /// Seconds from hip to ADS and back (0: at once).
    pub ads_in_time: f32,
    pub ads_out_time: f32,
}

impl Default for RecoilDriver {
    fn default() -> Self {
        RecoilDriver {
            simulation: None,
            held: false,
            tap_pending: false,
            was_firing: false,
            since_shot: f32::INFINITY,
            still: SETTLE_SECONDS,
            quiet: MAX_QUIET_SECONDS,
            carry: 0.0,
            aim: false,
            ads: 0.0,
            rounds: 0,
            frame: Frame::default(),
            fire_time: 0.1,
            ads_in_time: 0.0,
            ads_out_time: 0.0,
        }
    }
}

fn alive(s: &Option<Box<dyn Simulation>>) -> bool {
    s.as_ref().is_some_and(|s| s.is_alive())
}

impl RecoilDriver {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn simulation(&self) -> Option<&dyn Simulation> {
        self.simulation.as_deref()
    }

    pub fn simulation_mut(&mut self) -> Option<&mut (dyn Simulation + 'static)> {
        self.simulation.as_deref_mut()
    }

    /// The simulation stepped (`None`: none, the ADS fraction still moves the pose). Setting it starts at rest; the one
    /// it replaces is handed back to be closed.
    pub fn set_simulation(&mut self, simulation: Option<Box<dyn Simulation>>) -> Option<Box<dyn Simulation>> {
        let old = std::mem::replace(&mut self.simulation, simulation);
        self.settle();
        old
    }

    /// Where the ADS fraction is heading: true for ADS, false for hip.
    pub fn aim_down_sights(&self) -> bool {
        self.aim
    }

    pub fn set_aim_down_sights(&mut self, aim: bool) {
        if self.aim == aim {
            return;
        }
        self.aim = aim;
        self.wake();
    }

    /// 0 = hip, 1 = ADS, what the last step sent.
    pub fn ads(&self) -> f32 {
        self.ads
    }

    /// Rounds fired since the trigger was last pressed.
    pub fn rounds(&self) -> i32 {
        self.rounds
    }

    pub fn is_trigger_held(&self) -> bool {
        self.held
    }

    /// The last step's motion (the default before the first).
    pub fn frame(&self) -> &Frame {
        &self.frame
    }

    /// True while the next display frame has something to do.
    pub fn needs_frames(&self) -> bool {
        self.ads != if self.aim { 1.0 } else { 0.0 }
            || (alive(&self.simulation)
                && (self.held || self.tap_pending || (self.quiet < MAX_QUIET_SECONDS && self.still < SETTLE_SECONDS)))
    }

    /// The trigger goes down: a round as soon as the cadence allows, then one per fire time while held.
    pub fn press_trigger(&mut self) {
        if !alive(&self.simulation) || self.held {
            return;
        }
        if !self.needs_frames() {
            self.since_shot = f32::INFINITY;
        }
        self.held = true;
        self.tap_pending = true;
        self.rounds = 0;
        self.wake();
    }

    pub fn release_trigger(&mut self) {
        self.held = false;
    }

    /// Back to the state right after the simulation was made (a fresh burst); the ADS fraction stays.
    pub fn reset(&mut self) {
        if let Some(s) = self.simulation.as_mut() {
            s.reset();
        }
        self.rounds = 0;
        self.settle();
    }

    fn settle(&mut self) {
        self.held = false;
        self.tap_pending = false;
        self.was_firing = false;
        self.since_shot = f32::INFINITY;
        self.still = SETTLE_SECONDS;
        self.quiet = MAX_QUIET_SECONDS;
        self.carry = 0.0;
        self.frame = Frame::default();
    }

    fn wake(&mut self) {
        self.still = 0.0;
        self.quiet = 0.0;
    }

    /// One display frame of `seconds` (clamped to [`MAX_STEP`]): moves the ADS fraction, fires the rounds that are due
    /// at the start of the step, steps the simulation. Returns whether another frame is needed, and the step sent.
    pub fn step(&mut self, seconds: f32) -> (bool, Option<Stepped>) {
        if !seconds.is_finite() || seconds <= 0.0 {
            return (self.needs_frames(), None);
        }
        let dt = (seconds + self.carry).min(MAX_STEP);
        if dt < MIN_STEP {
            self.carry = dt;
            return (self.needs_frames(), None);
        }
        self.carry = 0.0;

        let target = if self.aim { 1.0 } else { 0.0 };
        if self.ads != target {
            let time = if self.aim { self.ads_in_time } else { self.ads_out_time };
            self.ads = if time <= 0.0 {
                target
            } else if self.aim {
                (self.ads + dt / time).min(1.0)
            } else {
                (self.ads - dt / time).max(0.0)
            };
        }

        let mut shots = 0u32;
        let firing = self.held || self.tap_pending;
        if firing && self.since_shot >= self.fire_time {
            // A fresh press starts on the beat; only a held trigger keeps a backlog from a long frame.
            if !self.was_firing {
                self.since_shot = self.fire_time;
            }
            while self.since_shot >= self.fire_time {
                shots += 1;
                self.since_shot -= self.fire_time;
                if !self.held {
                    break;
                }
            }
            self.tap_pending = false;
            self.rounds += i32::try_from(shots).unwrap_or(i32::MAX);
        }
        self.was_firing = self.held;

        let mut stepped = None;
        if let Some(sim) = self.simulation.as_mut().filter(|s| s.is_alive()) {
            let frame = sim.step(dt, self.ads, shots);
            self.still = if !frame.ok || change(&self.frame, &frame) < STILLNESS { self.still + dt } else { 0.0 };
            self.frame = frame;
            stepped = Some(Stepped { dt, ads: self.ads, shots, frame: self.frame.clone() });
        }
        self.since_shot += dt;
        self.quiet = if shots > 0 || self.held || self.ads != target { 0.0 } else { self.quiet + dt };
        (self.needs_frames(), stepped)
    }
}

fn max_abs(a: &Vec3, b: &Vec3, d: &mut Vec3) {
    for i in 0..3 {
        d[i] = d[i].max((a[i] - b[i]).abs());
    }
}

fn change(a: &Frame, b: &Frame) -> f32 {
    let mut d = [0.0f32; 3];
    max_abs(&a.view_angles, &b.view_angles, &mut d);
    max_abs(&a.view_origin, &b.view_origin, &mut d);
    max_abs(&a.gun_angles, &b.gun_angles, &mut d);
    max_abs(&a.gun_origin, &b.gun_origin, &mut d);
    d[0].max(d[1].max(d[2]))
}
