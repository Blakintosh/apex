//! An anim's playback on the render thread (C# `AnimPreviewViewModel`'s ToolsGfx clock, AP-PREV-29): one pose per
//! display frame, `time = fmod(time + elapsed, duration)`, `t = clamp(time / duration)`. With loop off it holds the
//! last frame and stops.
//!
//! The UI and the render thread share a [`PlaybackClock`] of atomics: the UI plays, pauses, seeks and reads the time
//! back for its slider and readout; the [`PlaybackPose`] the renderer holds advances it each frame it draws, so playing
//! costs the UI thread nothing per frame and a paused anim requests no frames at all.

use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::time::Duration;

use ap_render_data::animation::AnimClock;
use ap_render_data::assets::math::Vec3;

use crate::assets::{ClipPose, Overlay, PreparedModel, PreviewPose, RigPose};
use crate::constants::M4;

/// What the UI and the render thread share about one anim's playback.
pub struct PlaybackClock {
    duration: f32,
    /// Seconds into the clip (f32 bits).
    time: AtomicU32,
    playing: AtomicBool,
    looping: AtomicBool,
    show_joints: AtomicBool,
    /// Bumped by every seek, so the pose applies it once.
    seek: AtomicU64,
}

impl PlaybackClock {
    pub fn new(duration: f32, looping: bool, show_joints: bool) -> Arc<PlaybackClock> {
        Arc::new(PlaybackClock {
            duration,
            time: AtomicU32::new(0f32.to_bits()),
            playing: AtomicBool::new(false),
            looping: AtomicBool::new(looping),
            show_joints: AtomicBool::new(show_joints),
            seek: AtomicU64::new(0),
        })
    }

    pub fn duration(&self) -> f32 {
        self.duration
    }

    /// Seconds into the clip.
    pub fn time(&self) -> f32 {
        f32::from_bits(self.time.load(Ordering::Acquire))
    }

    /// `clamp(time / duration)`.
    pub fn normalized(&self) -> f32 {
        AnimClock::normalized_time(self.time(), self.duration)
    }

    pub fn is_playing(&self) -> bool {
        self.playing.load(Ordering::Acquire)
    }

    pub fn set_playing(&self, on: bool) {
        self.playing.store(on, Ordering::Release);
    }

    pub fn set_looping(&self, on: bool) {
        self.looping.store(on, Ordering::Release);
    }

    pub fn set_show_joints(&self, on: bool) {
        self.show_joints.store(on, Ordering::Release);
    }

    /// Moves to `seconds` (clamped to the clip); the pose takes it on its next frame.
    pub fn seek(&self, seconds: f32) {
        self.time.store(seconds.clamp(0.0, self.duration.max(0.0)).to_bits(), Ordering::Release);
        self.seek.fetch_add(1, Ordering::AcqRel);
    }

    /// The playback step of one frame drawn `elapsed` after the last: the new time and whether playback goes on.
    pub fn advance(time: f32, elapsed: f32, duration: f32, looping: bool) -> (f32, bool) {
        if !looping && time + elapsed >= duration {
            return (duration, false);
        }
        (AnimClock::advance(time, elapsed, duration), true)
    }
}

/// The pose being played: APE's single-model pose, or the composed viewmodel's rig.
pub enum AnimPose {
    Clip(ClipPose),
    Rig(RigPose),
}

impl AnimPose {
    fn inner(&self) -> &dyn PreviewPose {
        match self {
            AnimPose::Clip(p) => p,
            AnimPose::Rig(p) => p,
        }
    }

    fn inner_mut(&mut self) -> &mut dyn PreviewPose {
        match self {
            AnimPose::Clip(p) => p,
            AnimPose::Rig(p) => p,
        }
    }
}

/// A pose on a [`PlaybackClock`].
pub struct PlaybackPose {
    pose: AnimPose,
    clock: Arc<PlaybackClock>,
    seen_seek: u64,
    last: Option<Duration>,
}

impl PlaybackPose {
    pub fn new(pose: AnimPose, clock: Arc<PlaybackClock>) -> PlaybackPose {
        let mut p = PlaybackPose { pose, clock, seen_seek: u64::MAX, last: None };
        p.apply(p.clock.time());
        p
    }

    pub fn pose_mut(&mut self) -> &mut AnimPose {
        &mut self.pose
    }

    fn apply(&mut self, seconds: f32) {
        let t = AnimClock::normalized_time(seconds, self.clock.duration);
        self.pose.inner_mut().set_time(t);
    }
}

impl PreviewPose for PlaybackPose {
    fn model(&self) -> &Arc<PreparedModel> {
        self.pose.inner().model()
    }

    fn attached(&self) -> &[Arc<PreparedModel>] {
        self.pose.inner().attached()
    }

    fn bones(&mut self, member: usize, lod: usize) -> Option<Rc<[u8]>> {
        self.pose.inner_mut().bones(member, lod)
    }

    fn framing_bounds(&mut self) -> Option<(Vec3, Vec3)> {
        self.pose.inner_mut().framing_bounds()
    }

    fn overlay(&mut self) -> Option<Overlay> {
        if let AnimPose::Rig(r) = &mut self.pose {
            r.show_joints = self.clock.show_joints.load(Ordering::Acquire);
        }
        self.pose.inner_mut().overlay()
    }

    fn view_tag(&mut self) -> Option<M4> {
        self.pose.inner_mut().view_tag()
    }

    fn time(&self) -> f32 {
        self.pose.inner().time()
    }

    fn set_time(&mut self, t: f32) {
        self.pose.inner_mut().set_time(t);
    }

    fn seconds(&self) -> f32 {
        self.pose.inner().seconds()
    }

    fn tick(&mut self, now: Duration) -> bool {
        let seek = self.clock.seek.load(Ordering::Acquire);
        if seek != self.seen_seek {
            self.seen_seek = seek;
            self.last = None;
            self.apply(self.clock.time());
        }
        if !self.clock.is_playing() {
            self.last = None;
            return false;
        }
        let elapsed = self.last.map_or(0.0, |l| now.saturating_sub(l).as_secs_f32());
        self.last = Some(now);
        let before = self.clock.time.load(Ordering::Acquire);
        let looping = self.clock.looping.load(Ordering::Acquire);
        let (time, goes_on) = PlaybackClock::advance(f32::from_bits(before), elapsed, self.clock.duration, looping);
        // A seek or pause from the UI between the read and here wins.
        if self.clock.time.compare_exchange(before, time.to_bits(), Ordering::AcqRel, Ordering::Acquire).is_err() {
            return self.clock.is_playing();
        }
        if !goes_on {
            self.clock.set_playing(false);
        }
        self.apply(time);
        goes_on
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ap_prev_29_the_clock_wraps_and_loop_off_holds_the_last_frame() {
        assert!(PlaybackClock::advance(0.9, 0.2, 1.0, true).1);
        assert!((PlaybackClock::advance(0.9, 0.2, 1.0, true).0 - 0.1).abs() < 1e-6);
        assert_eq!(PlaybackClock::advance(0.9, 0.2, 1.0, false), (1.0, false));
        assert_eq!(PlaybackClock::advance(0.1, 0.2, 1.0, false), (0.3, true));
        let c = PlaybackClock::new(2.0, true, false);
        c.seek(5.0);
        assert_eq!(c.time(), 2.0);
        assert_eq!(c.normalized(), 1.0);
        c.seek(-1.0);
        assert_eq!(c.time(), 0.0);
    }
}
