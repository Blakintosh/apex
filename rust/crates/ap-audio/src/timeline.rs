//! Which notetrack sounds play as the preview's frame moves (C# `NotetrackTimeline`, AP-SND-01 to AP-SND-04, AP-SND-06,
//! AP-SND-10). The rules, ported exactly:
//!
//! * the playback clock plays every sound marker it passes, across a loop wrap too (tail then head), and frame 0's
//!   when playback starts there;
//! * a step of one frame plays the markers it lands past;
//! * a jump (a click on a marker or the track, a key) plays only the markers on the frame it lands on, whole frames
//!   only;
//! * a drag plays each marker at most once per drag, and of several passed in one move only the nearest to the
//!   pointer; the press that starts a drag counts as a jump;
//! * pausing, a new clip and closing silence everything.
//!
//! [`TriggerState`] is the pure rule (marker indices out, no audio); [`NotetrackTimeline`] adds the markers' sound
//! state, the random variant and volume, and the output.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use crate::aliases::{SoundAliasIndex, SoundResolution};
use crate::marker::{NotetrackMarker, NotetrackSource, SoundState, SoundVariant};
use crate::output::NotetrackAudio;

/// Slack for float frames, as the C# rules have it.
const EPS: f64 = 1e-6;

type HeardKey = (NotetrackSource, String, i32);

fn key(m: &NotetrackMarker) -> HeardKey {
    (m.source, m.label.clone(), m.frame)
}

/// The trigger rules over a marker list. Holds what the rules remember between moves.
#[derive(Debug, Default)]
pub struct TriggerState {
    last_frame: Option<f64>,
    /// Markers are replaced as a whole when their aliases resolve (or a file fails to decode), so a drag remembers
    /// what it has heard by identity, not by record value.
    heard_this_drag: HashSet<HeardKey>,
    drag_moved: bool,
    scrubbing: bool,
}

impl TriggerState {
    /// The preview stands on `frame` (the next move is measured from it; showing markers is not a move).
    pub fn stand_on(&mut self, frame: Option<f64>) {
        self.last_frame = frame;
    }

    /// Forgets what the current drag has heard.
    pub fn forget_heard(&mut self) {
        self.heard_this_drag.clear();
    }

    /// Where the preview was last.
    #[must_use]
    pub fn last_frame(&self) -> Option<f64> {
        self.last_frame
    }

    /// True while the user drags the frame slider or the timeline. Changing it starts a fresh drag.
    pub fn set_scrubbing(&mut self, value: bool) {
        if self.scrubbing != value {
            self.scrubbing = value;
            self.heard_this_drag.clear();
            self.drag_moved = false;
        }
    }

    /// True while dragging.
    #[must_use]
    pub fn is_scrubbing(&self) -> bool {
        self.scrubbing
    }

    /// The press that began this drag has landed (the frame it set, if any, was a jump): what follows is the drag.
    pub fn scrub_pressed(&mut self) {
        self.drag_moved = true;
    }

    /// Playback started on `frame`: from the first frame, the markers on frame 0 play, as they do when the loop
    /// wraps there. Returns their indices.
    pub fn playback_started(&mut self, markers: &[NotetrackMarker], frame: f64) -> Vec<usize> {
        self.last_frame = Some(frame);
        if frame.abs() < 1e-3 {
            return indices(markers, |m| m.frame == 0);
        }
        Vec::new()
    }

    /// The preview's frame moved to `frame`. `from_clock` is true only for the playback clock's own advance
    /// (fractional frames, and a move backwards is the loop wrapping); a key, a click or a drag while playing is a
    /// user move like any other. Returns the indices of the markers that sound, in order.
    pub fn frame_changed(
        &mut self,
        markers: &[NotetrackMarker],
        last_frame_index: i32,
        frame: f64,
        from_clock: bool,
    ) -> Vec<usize> {
        let from = self.last_frame;
        self.last_frame = Some(frame);
        let Some(prev) = from else { return Vec::new() };
        #[allow(clippy::float_cmp)]
        if prev == frame || markers.is_empty() {
            return Vec::new();
        }

        if self.scrubbing && !self.drag_moved && (frame - prev).abs() > 1.0 + EPS {
            // The press that starts a drag jumps: only what is on the frame it lands on (heard once for the drag).
            self.drag_moved = true;
            let landed = landed(markers, frame);
            for &i in &landed {
                self.heard_this_drag.insert(key(&markers[i]));
            }
            return landed;
        }
        if self.scrubbing {
            self.drag_moved = true;
            // Of the markers this move passed that this drag has not yet heard, only the nearest to the pointer plays.
            let passed: Vec<usize> = passed(markers, prev, frame)
                .into_iter()
                .filter(|&i| !self.heard_this_drag.contains(&key(&markers[i])))
                .collect();
            for &i in &passed {
                self.heard_this_drag.insert(key(&markers[i]));
            }
            let Some(nearest) = passed.iter().map(|&i| (f64::from(markers[i].frame) - frame).abs()).reduce(f64::min)
            else {
                return Vec::new();
            };
            #[allow(clippy::float_cmp)]
            return passed.into_iter().filter(|&i| (f64::from(markers[i].frame) - frame).abs() == nearest).collect();
        }
        if from_clock {
            // The clock only runs forwards: a move back is the loop wrapping, which plays the tail and the head.
            return if frame >= prev {
                passed(markers, prev, frame)
            } else {
                let mut tail = passed(markers, prev, f64::from(last_frame_index) + 0.5);
                tail.extend(passed(markers, -0.5, frame));
                tail
            };
        }
        if (frame - prev).abs() <= 1.0 + EPS {
            return passed(markers, prev, frame); // a step
        }
        landed(markers, frame) // a jump: only what is on the frame it lands on
    }
}

fn indices(markers: &[NotetrackMarker], keep: impl Fn(&NotetrackMarker) -> bool) -> Vec<usize> {
    markers.iter().enumerate().filter(|(_, m)| keep(m)).map(|(i, _)| i).collect()
}

fn landed(markers: &[NotetrackMarker], frame: f64) -> Vec<usize> {
    if (frame - frame.round()).abs() < 1e-3 {
        let whole = frame.round() as i32;
        indices(markers, |m| m.frame == whole)
    } else {
        Vec::new()
    }
}

/// Markers strictly after `from` up to and including `to`, either direction.
fn passed(markers: &[NotetrackMarker], from: f64, to: f64) -> Vec<usize> {
    if to >= from {
        indices(markers, |m| f64::from(m.frame) > from + EPS && f64::from(m.frame) <= to + EPS)
    } else {
        indices(markers, |m| f64::from(m.frame) < from - EPS && f64::from(m.frame) >= to - EPS)
    }
}

/// Picks among variants and volumes (seedable in tests).
pub trait Chooser {
    /// A number in `0..n` (`n > 0`).
    fn below(&mut self, n: usize) -> usize;
    /// A number in `[0, 1)`.
    fn unit(&mut self) -> f32;
}

/// A small seedable generator (SplitMix64).
#[derive(Clone, Debug)]
pub struct SeededChooser(u64);

impl SeededChooser {
    /// A generator from `seed`.
    #[must_use]
    pub fn new(seed: u64) -> Self {
        Self(seed)
    }

    /// A generator seeded from the clock and a process counter, so every pane and run picks differently (the C#
    /// timeline draws from `Random.Shared`; only tests want a fixed seed).
    #[must_use]
    pub fn from_entropy() -> Self {
        use std::sync::atomic::{AtomicU64, Ordering};
        static COUNTER: AtomicU64 = AtomicU64::new(0);
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos() as u64);
        let n = COUNTER.fetch_add(1, Ordering::Relaxed);
        Self(nanos ^ n.wrapping_mul(0x2545_F491_4F6C_DD1D) ^ u64::from(std::process::id()).rotate_left(32))
    }

    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }
}

impl Chooser for SeededChooser {
    fn below(&mut self, n: usize) -> usize {
        (self.next() % n.max(1) as u64) as usize
    }

    fn unit(&mut self) -> f32 {
        (self.next() >> 40) as f32 / (1_u64 << 24) as f32
    }
}

/// A sound the timeline started: the marker, the file and the volume.
#[derive(Clone, Debug, PartialEq)]
pub struct SoundStarted {
    /// The marker that sounded.
    pub marker: NotetrackMarker,
    /// The variant picked.
    pub variant: SoundVariant,
    /// The volume picked within the variant's range.
    pub volume: f32,
}

/// The notetrack timeline under the xanim preview: the markers of the loaded clip and the sounds they play as the
/// frame moves past them.
pub struct NotetrackTimeline {
    audio: Box<dyn NotetrackAudio>,
    chooser: Box<dyn Chooser>,
    state: TriggerState,
    markers: Vec<NotetrackMarker>,
    last_frame_index: i32,
    generation: u64,
    /// Files the output could not decode. It reports each (it caches the failure), so the timeline keeps them and
    /// flags any marker built later (a reload, an alias resolving) that would use one.
    undecodable: HashSet<PathBuf>,
}

impl NotetrackTimeline {
    /// A timeline playing through `audio`, picking variants with `chooser`.
    #[must_use]
    pub fn new(audio: Box<dyn NotetrackAudio>, chooser: Box<dyn Chooser>) -> Self {
        Self {
            audio,
            chooser,
            state: TriggerState::default(),
            markers: Vec::new(),
            last_frame_index: 0,
            generation: 0,
            undecodable: HashSet::new(),
        }
    }

    /// The markers, by frame.
    #[must_use]
    pub fn markers(&self) -> &[NotetrackMarker] {
        &self.markers
    }

    /// The clip's last frame (the timeline spans 0..=last).
    #[must_use]
    pub fn last_frame_index(&self) -> i32 {
        self.last_frame_index
    }

    /// Shows a clip's markers, the preview standing on `current_frame` (showing them is not a move). Sound markers
    /// start pending; with `has_aliases` false they are unknown aliases at once, otherwise the host looks them up
    /// ([`pending_aliases`](Self::pending_aliases), [`apply_resolutions`](Self::apply_resolutions)) with the
    /// generation this returns, so a result for a clip since replaced is dropped.
    pub fn load(
        &mut self,
        markers: Vec<NotetrackMarker>,
        last_frame: i32,
        has_aliases: bool,
        current_frame: f64,
    ) -> u64 {
        self.generation += 1;
        self.silence();
        self.state.stand_on(Some(current_frame));
        self.state.forget_heard();
        self.last_frame_index = last_frame;
        let mut list: Vec<NotetrackMarker> = markers.into_iter().map(|m| self.without_undecodable(m)).collect();
        list.sort_by_key(|m| (m.frame, m.source)); // stable, as OrderBy/ThenBy is
        if !has_aliases {
            for m in &mut list {
                if m.sound_state == SoundState::Pending {
                    m.sound_state = SoundState::UnknownAlias;
                }
            }
        }
        self.markers = list;
        self.generation
    }

    /// The GDT entry's actions changed (an edit): new markers, same clip and frame, nothing reloaded.
    pub fn reload(&mut self, markers: Vec<NotetrackMarker>, has_aliases: bool) -> u64 {
        let frame = self.state.last_frame().unwrap_or(0.0);
        self.load(markers, self.last_frame_index, has_aliases, frame)
    }

    /// Drops the clip.
    pub fn clear(&mut self) {
        self.generation += 1;
        self.silence();
        self.state.stand_on(None);
        self.markers.clear();
        self.last_frame_index = 0;
    }

    /// The distinct aliases of the markers still pending (case-insensitive), for the host to resolve off the UI thread.
    #[must_use]
    pub fn pending_aliases(&self) -> Vec<String> {
        let mut seen = HashSet::new();
        self.markers
            .iter()
            .filter(|m| m.sound_state == SoundState::Pending)
            .filter_map(|m| m.param.clone())
            .filter(|a| seen.insert(a.to_lowercase()))
            .collect()
    }

    /// Applies resolved aliases (keyed by lower-cased alias) to the pending markers, if `generation` is still the
    /// clip's. A pending alias missing from `found` is an unknown alias. Returns whether it applied.
    pub fn apply_resolutions(&mut self, generation: u64, found: &HashMap<String, SoundResolution>) -> bool {
        if generation != self.generation {
            return false; // a newer clip owns the timeline
        }
        let markers = std::mem::take(&mut self.markers);
        self.markers = markers
            .into_iter()
            .map(|mut m| {
                if m.sound_state == SoundState::Pending {
                    match m.param.as_deref().and_then(|a| found.get(&a.to_lowercase())) {
                        Some(r) => {
                            m.sound_state = r.state;
                            m.variants.clone_from(&r.variants);
                            m = self.without_undecodable(m);
                        }
                        None => m.sound_state = SoundState::UnknownAlias,
                    }
                }
                m
            })
            .collect();
        true
    }

    /// Looks the pending aliases up in `index` and applies them. Blocking (reads CSVs): call off the UI thread, or
    /// use the two steps above to resolve elsewhere.
    pub fn resolve_with(&mut self, generation: u64, index: &SoundAliasIndex) -> bool {
        let found: HashMap<String, SoundResolution> =
            self.pending_aliases().into_iter().map(|a| (a.to_lowercase(), index.resolve(&a))).collect();
        self.apply_resolutions(generation, &found)
    }

    /// The press that began this drag has landed.
    pub fn scrub_pressed(&mut self) {
        self.state.scrub_pressed();
    }

    /// True while the user drags the frame slider or the timeline.
    pub fn set_scrubbing(&mut self, value: bool) {
        self.state.set_scrubbing(value);
    }

    /// Playback started on `frame`.
    pub fn playback_started(&mut self, frame: f64) -> Vec<SoundStarted> {
        let hits = self.state.playback_started(&self.markers, frame);
        self.play_all(&hits)
    }

    /// The preview's frame moved to `frame`; see [`TriggerState::frame_changed`]. Returns what started.
    pub fn frame_changed(&mut self, frame: f64, from_clock: bool) -> Vec<SoundStarted> {
        let hits = self.state.frame_changed(&self.markers, self.last_frame_index, frame, from_clock);
        self.play_all(&hits)
    }

    fn play_all(&mut self, hits: &[usize]) -> Vec<SoundStarted> {
        let mut started = Vec::new();
        for &i in hits {
            let marker = &self.markers[i];
            if marker.sound_state != SoundState::Playable || marker.variants.is_empty() {
                continue;
            }
            let variant = marker.variants[self.chooser.below(marker.variants.len())].clone();
            let volume = variant.volume_min + self.chooser.unit() * (variant.volume_max - variant.volume_min);
            self.audio.play(&variant.path, volume);
            started.push(SoundStarted { marker: marker.clone(), variant, volume });
        }
        started
    }

    /// A file the output could not decode: that variant is dropped, and a marker left with none is flagged as silent,
    /// as an unknown alias is.
    pub fn mark_undecodable(&mut self, path: &Path) {
        if !self.undecodable.insert(path.to_path_buf()) {
            return;
        }
        if self.markers.iter().any(|m| m.variants.iter().any(|v| v.path == path)) {
            let markers = std::mem::take(&mut self.markers);
            self.markers = markers.into_iter().map(|m| self.without_undecodable(m)).collect();
        }
    }

    fn without_undecodable(&self, mut m: NotetrackMarker) -> NotetrackMarker {
        if self.undecodable.is_empty() || !m.variants.iter().any(|v| self.undecodable.contains(&v.path)) {
            return m;
        }
        m.variants.retain(|v| !self.undecodable.contains(&v.path));
        if m.variants.is_empty() {
            m.sound_state = SoundState::Undecodable;
        }
        m
    }

    /// Stops every sound (pause, stop, a new clip).
    pub fn silence(&self) {
        self.audio.stop_all();
    }

    /// The marker before (`direction < 0`) or after (`> 0`) `frame` (keyboard navigation), or `None` at either end.
    #[must_use]
    pub fn neighbour(&self, frame: f64, direction: i32) -> Option<&NotetrackMarker> {
        if direction > 0 {
            self.markers.iter().find(|m| f64::from(m.frame) > frame + 1e-3)
        } else {
            self.markers.iter().rev().find(|m| f64::from(m.frame) < frame - 1e-3)
        }
    }
}
