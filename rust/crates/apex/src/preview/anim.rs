//! An anim preview's transport (C# `AnimPreviewViewModel`'s playback, AP-PREV-27 to -33): the frame the slider
//! shows, play and pause, steps, the readout, and the notetrack timeline whose sounds play as the frame passes them.
//! The clock itself runs on the render thread ([`ap_render::preview::playback`]); while playing, the pane reads it back
//! a frame at a time for the slider and the sounds, and stops reading when it pauses (an idle anim costs nothing).

use std::sync::Arc;

use ap_audio::{NotetrackTimeline, SeededChooser};
use ap_render::preview::playback::PlaybackClock;
use titanium::prelude::*;

use super::text;

/// How often the readout follows the clock while playing.
pub const LABEL_MS: u64 = 100;
/// How often a playing anim's frame is read back (sounds and the slider).
pub const POLL_MS: u64 = 16;
/// After its last view lets go, a view taking over (the preview moving between the dock and its window) has this long
/// to show it before playback stops (AP-PREV-32; the C# posts the stop at background priority).
pub const TAKEOVER_GRACE_MS: u64 = 60;

/// Whether playback stops once the takeover grace is over: no view drew the pane since it let go (`drawn_then` and
/// `drawn_now` count the pane's draws).
pub fn stops_after_grace(drawn_then: u64, drawn_now: u64) -> bool {
    drawn_now == drawn_then
}

/// Play a short part of this clip with the normal render clock. The range is temporary,
/// independent of the session loop setting. Hold the final pose for any missing post-roll
/// so an action on the very last frame can still be heard.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct ReviewRange {
    pub start: i32,
    pub target: i32,
    pub end: i32,
    tail_ms: u64,
    reached_at: Option<u64>,
}

impl ReviewRange {
    pub fn around(frame: i32, last: i32, duration: f32) -> Option<Self> {
        if last <= 0 || !duration.is_finite() || duration <= 0.0 || !(0..=last).contains(&frame) {
            return None;
        }
        let ms_per_frame = 1000.0 * f64::from(duration) / f64::from(last);
        let pad = ((400.0 / ms_per_frame).round() as i32).max(1);
        let end = frame.saturating_add(pad).min(last);
        let tail_ms = if end == last { (400.0 - f64::from(end - frame) * ms_per_frame).max(0.0).round() as u64 } else { 0 };
        Some(Self { start: (frame - pad).max(0), target: frame, end, tail_ms, reached_at: None })
    }

    pub fn finished(&mut self, frame: f64, now: u64) -> bool {
        if frame < f64::from(self.end) {
            return false;
        }
        now.saturating_sub(*self.reached_at.get_or_insert(now)) >= self.tail_ms
    }
}

/// A loaded clip's transport.
pub struct Anim {
    pub clock: Arc<PlaybackClock>,
    /// N (frames as APE counts them) and the clip's rate.
    pub frames: i32,
    pub fps: f32,
    pub duration: f32,
    /// The slider's last frame (N − 1).
    pub last_frame: i32,
    /// Where the slider is: (N − 1)·t, whole except while playing.
    pub frame: f64,
    pub playing: bool,
    pub(super) review: Option<ReviewRange>,
    /// Local review options never change ordinary Play or the user's session loop preference.
    pub(super) repeat_range: bool,
    pub(super) repeat_take: bool,
    pub has_view_tag: bool,
    pub timeline: NotetrackTimeline,
    /// Dropped on a newer edit or clip. An old lookup cannot mark a newly added alias missing.
    pub alias_lookup: Option<Task<()>>,
    /// The exported notetracks: a GDT notetrack edit rebuilds the markers from them.
    pub export_notes: Vec<(String, i32)>,
    pub label: SharedString,
    pub label_at: u64,
    pub poll: Option<Task<()>>,
    /// Playback paused by a scrub, to resume when it ends.
    pub resume_after_scrub: bool,
    pub scrubbing: bool,
    /// What the hands and gun boxes say when empty ("Drawing …").
    pub drawn_hands: Option<String>,
    pub drawn_gun: Option<String>,
}

impl Anim {
    /// A press on a scrub surface (AP-PREV-31): true when it begins a scrub; playback is to pause, and to resume at its end
    /// if it was playing.
    pub fn scrub_begin(&mut self) -> bool {
        if self.scrubbing {
            return false;
        }
        self.scrubbing = true;
        self.resume_after_scrub = self.playing && self.review.is_none();
        true
    }

    /// The scrub ended, by a release or a lost capture: true when playback is to resume.
    pub fn scrub_end(&mut self) -> bool {
        if !self.scrubbing {
            return false;
        }
        self.scrubbing = false;
        std::mem::take(&mut self.resume_after_scrub)
    }

    /// The view went away (AP-SND-03): playback stops and every sound is silenced, paused or not (a click or a step can
    /// have started one while it was paused).
    pub fn quiet(&mut self) {
        self.review = None;
        self.timeline.set_solo(None);
        self.resume_after_scrub = false;
        self.scrubbing = false;
        self.timeline.set_scrubbing(false);
        self.playing = false;
        self.poll = None;
        self.clock.set_playing(false);
        self.timeline.silence();
    }

    pub fn new(clock: Arc<PlaybackClock>, frames: i32, fps: f32, duration: f32, audio: Box<dyn ap_audio::NotetrackAudio>) -> Anim {
        let mut a = Anim {
            clock,
            frames,
            fps,
            duration,
            last_frame: (frames - 1).max(0),
            frame: 0.0,
            playing: false,
            review: None,
            repeat_range: false,
            repeat_take: false,
            has_view_tag: false,
            timeline: NotetrackTimeline::new(audio, Box::new(SeededChooser::from_entropy())),
            alias_lookup: None,
            export_notes: Vec::new(),
            label: SharedString::default(),
            label_at: 0,
            poll: None,
            resume_after_scrub: false,
            scrubbing: false,
            drawn_hands: None,
            drawn_gun: None,
        };
        a.update_label();
        a
    }

    /// Seek without firing any action, even at zero.
    pub fn park(&mut self, frame: i32) {
        self.frame = f64::from(frame.clamp(0, self.last_frame));
        self.timeline.park(self.frame);
        self.clock.seek(self.seconds_at(self.frame));
        self.update_label();
    }

    /// Begin a pass through the current review range. Retrigger actions on its first
    /// frame once, including startup actions when the range begins at zero.
    pub(super) fn start_pass(&mut self) {
        if let Some(range) = self.review.as_mut() {
            range.reached_at = None;
            let start = range.start;
            self.timeline.silence();
            self.park(start);
            if start > 0 {
                self.timeline.park(self.frame - 1.0);
                self.timeline.frame_changed(self.frame, true);
                return;
            }
        } else {
            self.timeline.set_repeat_take(false);
        }
        self.timeline.playback_started(self.frame);
    }

    /// The readout uses the same zero-based frame numbers as the ruler.
    pub fn update_label(&mut self) {
        self.label = text::transport(self.frame, self.frames, self.clock.time(), self.duration, self.fps).into();
    }

    /// The seconds a slider frame stands for: (frame / (N − 1)) · duration.
    pub fn seconds_at(&self, frame: f64) -> f32 {
        if self.last_frame <= 0 {
            return 0.0;
        }
        ((frame / f64::from(self.last_frame)).clamp(0.0, 1.0) as f32) * self.duration
    }

    /// The slider frame of the clock's time: (N − 1)·t.
    pub fn frame_of_clock(&self) -> f64 {
        f64::from(self.clock.normalized()) * f64::from(self.last_frame)
    }
}

/// The frame a step lands on: whole, wrapping at either end (AP-PREV-28). `None` while there is nothing to step.
pub fn stepped(frame: f64, delta: i32, last_frame: i32) -> Option<f64> {
    if last_frame <= 0 {
        return None;
    }
    let n = i64::from(last_frame) + 1;
    let next = (frame.round() as i64) + i64::from(delta);
    Some((((next % n) + n) % n) as f64)
}

/// Home and End: the first or last frame (`None` while there is nothing to go to).
pub fn gone_to(frame: i32, last_frame: i32) -> Option<f64> {
    (last_frame > 0).then(|| f64::from(frame.clamp(0, last_frame)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn play_around_includes_the_target_and_both_ends_without_wrapping() -> Result<(), &'static str> {
        let mut middle = ReviewRange::around(23, 79, 80.0 / 30.0).ok_or("missing middle range")?;
        assert_eq!((middle.start, middle.target, middle.end), (11, 23, 35));
        assert!(!middle.finished(34.9, 100));
        assert!(middle.finished(35., 101));
        assert_eq!(ReviewRange::around(0, 79, 80.0 / 30.0).map(|r| r.start), Some(0));
        let mut last = ReviewRange::around(79, 79, 80.0 / 30.0).ok_or("missing end range")?;
        assert_eq!((last.start, last.end), (67, 79));
        assert!(!last.finished(79., 100));
        assert!(!last.finished(79., 499));
        assert!(last.finished(79., 500));
        assert!(ReviewRange::around(80, 79, 2.).is_none());
        assert!(ReviewRange::around(0, 0, 2.).is_none());
        assert!(ReviewRange::around(0, 79, 0.).is_none());
        Ok(())
    }

    #[test]
    fn scrubbing_interrupts_a_short_review_and_parking_keeps_the_pose_in_sync() {
        let mut a = Anim::new(PlaybackClock::new(2., true, false), 61, 30., 2., Box::new(Mute));
        a.playing = true;
        a.review = ReviewRange::around(7, 60, 2.);
        assert!(a.scrub_begin());
        assert!(!a.scrub_end());
        a.quiet();
        assert!(a.review.is_none());
        a.park(25);
        assert_eq!(a.frame, 25.);
        assert!((a.frame_of_clock() - 25.).abs() < 1e-5);
        assert!(a.label.starts_with("25 / 60"));
        a.park(-1);
        assert_eq!(a.frame_of_clock(), 0.);
    }

    #[test]
    fn a_review_replays_the_first_event_once_and_the_return_seek_is_silent() {
        use ap_audio::{NotetrackMarker, NotetrackSource, SoundState, SoundVariant};
        use std::sync::atomic::{AtomicUsize, Ordering};

        struct Plays(Arc<AtomicUsize>);
        impl ap_audio::NotetrackAudio for Plays {
            fn play(&self, _: &std::path::Path, _: f32) {
                self.0.fetch_add(1, Ordering::Relaxed);
            }
            fn stop_all(&self) {}
        }

        let count = Arc::new(AtomicUsize::new(0));
        let mut a = Anim::new(PlaybackClock::new(2., true, false), 61, 30., 2., Box::new(Plays(count.clone())));
        let notes = [0, 11, 23].map(|frame| {
            let mut m = NotetrackMarker::new(frame, format!("cue {frame}"), NotetrackSource::Gdt);
            m.id = Some(format!("customnote{frame}"));
            m.action = Some("Sound".into());
            m.param = Some("cue".into());
            m.sound_state = SoundState::Playable;
            m.variants.push(SoundVariant::new("cue.wav", 1., 1.));
            m
        });
        a.timeline.load(notes.to_vec(), 60, true, 0.);
        a.review = ReviewRange::around(23, 60, 2.);
        a.start_pass();
        assert_eq!(a.frame, 11.);
        assert_eq!(count.load(Ordering::Relaxed), 1);
        a.timeline.frame_changed(23., true);
        a.park(23);
        assert_eq!(count.load(Ordering::Relaxed), 2);
        a.start_pass();
        assert_eq!(count.load(Ordering::Relaxed), 3);
        a.park(0);
        assert_eq!(count.load(Ordering::Relaxed), 3);
        a.review = ReviewRange::around(0, 60, 2.);
        a.start_pass();
        assert_eq!(count.load(Ordering::Relaxed), 4);
    }

    #[test]
    fn ap_prev_28_steps_wrap_and_nothing_moves_without_frames() {
        assert_eq!(stepped(0.0, -1, 9), Some(9.0));
        assert_eq!(stepped(9.0, 1, 9), Some(0.0));
        assert_eq!(stepped(4.4, 1, 9), Some(5.0));
        assert_eq!(stepped(3.0, 1, 0), None);
        assert_eq!(gone_to(i32::MAX, 9), Some(9.0));
        assert_eq!(gone_to(0, 9), Some(0.0));
        assert_eq!(gone_to(0, 0), None);
    }

    #[test]
    fn ap_prev_29_the_slider_frame_is_n_minus_one_times_t() {
        struct Silent;
        impl ap_audio::NotetrackAudio for Silent {
            fn play(&self, _: &std::path::Path, _: f32) {}
            fn stop_all(&self) {}
        }
        let clock = PlaybackClock::new(2.0, true, false);
        let a = Anim::new(clock.clone(), 61, 30.0, 2.0, Box::new(Silent));
        clock.seek(1.0);
        assert!((a.frame_of_clock() - 30.0).abs() < 1e-6);
        assert!((a.seconds_at(60.0) - 2.0).abs() < 1e-6);
        assert_eq!(a.label.as_ref(), "00 / 60 · 0.00s / 2.00s · 30 fps");
    }

    struct Mute;
    impl ap_audio::NotetrackAudio for Mute {
        fn play(&self, _: &std::path::Path, _: f32) {}
        fn stop_all(&self) {}
    }

    #[test]
    fn ap_prev_31_a_scrub_that_paused_playback_resumes_it_on_release_or_lost_capture_and_a_paused_one_does_not() {
        let mut a = Anim::new(PlaybackClock::new(2.0, true, false), 61, 30.0, 2.0, Box::new(Mute));
        a.playing = true;
        assert!(a.scrub_begin());
        a.playing = false; // the press paused it
        assert!(!a.scrub_begin(), "a drag's moves are not new presses");
        assert!(a.scrub_end(), "it was playing: resume");
        assert!(!a.scrub_end(), "the capture lost after the release resumes nothing twice");
        assert!(a.scrub_begin());
        assert!(!a.scrub_end(), "paused before the press: stays paused");
    }

    #[test]
    fn ap_prev_32_playback_stops_after_the_grace_only_when_no_view_took_the_pane_over() {
        assert!(stops_after_grace(7, 7));
        assert!(!stops_after_grace(7, 8));
    }

    #[test]
    fn ap_snd_03_a_detached_paused_view_silences_what_a_step_started() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        struct Counting(Arc<AtomicUsize>);
        impl ap_audio::NotetrackAudio for Counting {
            fn play(&self, _: &std::path::Path, _: f32) {}
            fn stop_all(&self) {
                self.0.fetch_add(1, Ordering::Relaxed);
            }
        }
        let stops = Arc::new(AtomicUsize::new(0));
        let mut a = Anim::new(PlaybackClock::new(2.0, true, false), 61, 30.0, 2.0, Box::new(Counting(stops.clone())));
        assert!(!a.playing, "already paused");
        a.quiet();
        assert_eq!(stops.load(Ordering::Relaxed), 1);
    }
}
