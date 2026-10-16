//! APE's preview clock (C# `AnimClock`; animation.md 6): wall-clock seconds at rate 1, wrapped with `fmodf` over the
//! longest playing anim (always loops, regardless of the GDT `looping` flag); each anim samples at `t = clamp(time /
//! duration, 0, 1)`; step buttons move +-1/30 s; the overlay shows frame `(int)(N * t)`.

pub struct AnimClock;

impl AnimClock {
    /// The +- step of APE's frame buttons (seconds, independent of the anim's rate).
    pub const STEP_SECONDS: f32 = 0.033333;

    /// `Anim_PreviewSlotSetTime`: `clamp(time / duration, 0, 1)`.
    pub fn normalized_time(time: f32, duration: f32) -> f32 {
        if duration > 0.0 { (time / duration).clamp(0.0, 1.0) } else { 0.0 }
    }

    /// `Anim_PreviewUpdateTick`: `fmodf(time + elapsed, loopLength)`.
    pub fn advance(time: f32, elapsed_seconds: f32, loop_length: f32) -> f32 {
        if loop_length > 0.0 { (time + elapsed_seconds) % loop_length } else { 0.0 }
    }

    /// The frame number APE's overlay prints ("Frame: %i").
    pub fn display_frame(frame_count: i32, t: f32) -> i32 {
        (frame_count as f32 * t) as i32
    }
}
