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
//! Beyond the C# (the alias settings are read in [`aliases`](crate::aliases)):
//!
//! * a trigger picks a variant (by weight; uniform for CSV rows), a volume and a pitch in their ranges, then rolls the
//!   row's Probability; a failed roll is a silent take, reported by [`NotetrackTimeline::last_outcome`];
//! * the start delay runs in the mixer, so pausing, a seek, a new clip and closing drop a sound still waiting on it;
//! * a looping row sustains only during playback, restarting rather than stacking when the clip wraps; a user move
//!   (a step, a click, a drag, [`park`](NotetrackTimeline::park)) ends loops, and a loop it triggers plays once;
//! * a Stop Sound or Stop looping sound action silences its alias (playing, looping or waiting);
//! * an audition plays one marker by its GDT id without moving the playhead; repeat take replays each marker's first
//!   take for timing comparisons, and solo lets one marker sound.
//!
//! [`TriggerState`] is the pure rule (marker indices out, no audio); [`NotetrackTimeline`] adds the markers' sound
//! state, the random variant and volume, and the output.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::aliases::{SoundAliasIndex, SoundResolution};
use crate::marker::{NotetrackMarker, NotetrackSource, SoundState, SoundVariant};
use crate::output::{NotetrackAudio, SoundPlay, tag_of};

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
        let nanos =
            std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos() as u64);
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

/// A sound the timeline started: the marker, the variant and everything applied to it.
#[derive(Clone, Debug, PartialEq)]
pub struct SoundStarted {
    /// The marker that sounded.
    pub marker: NotetrackMarker,
    /// The variant picked.
    pub variant: SoundVariant,
    /// The volume picked within the variant's range.
    pub volume: f32,
    /// The pitch shift picked within the variant's range, in cents.
    pub pitch_cents: f32,
    /// The start delay applied.
    pub delay: Duration,
    /// It sustains until stopped (a loop during playback; an audition or a user move plays a loop once).
    pub looping: bool,
    /// The marker's remembered take was played again (repeat take on).
    pub repeated: bool,
    /// A dry sample: the first variant as recorded, nothing applied.
    pub dry: bool,
}

impl SoundStarted {
    /// One line for the diagnostics: which file played and what was applied ("fire_02.wav · vol 63% · pitch +12 ct").
    #[must_use]
    pub fn describe(&self) -> String {
        let file = self.variant.path.file_name().map_or_else(String::new, |f| f.to_string_lossy().into_owned());
        let mut parts = vec![file, format!("vol {}%", (self.volume * 100.0).round() as i32)];
        if self.pitch_cents.abs() >= 0.5 {
            parts.push(format!("pitch {:+} ct", self.pitch_cents.round() as i32));
        }
        if !self.delay.is_zero() {
            parts.push(format!("delay {} ms", self.delay.as_millis()));
        }
        if self.looping {
            parts.push("looping".to_owned());
        }
        if self.repeated {
            parts.push("same take".to_owned());
        }
        if self.dry {
            parts.push("dry".to_owned());
        }
        if !self.variant.approximations.is_empty() {
            parts.push(format!("approximate: {}", self.variant.approximations.join(", ")));
        }
        parts.join("  \u{b7}  ")
    }
}

/// What a marker did the last time it was triggered or auditioned, for the diagnostics.
#[derive(Clone, Debug, PartialEq)]
pub enum SoundOutcome {
    /// It played.
    Started(SoundStarted),
    /// A variant was picked, then its Probability roll said no (the take is silent by design).
    SkippedByChance {
        /// The variant picked.
        variant: SoundVariant,
        /// Its chance of playing.
        chance: f32,
    },
    /// A Stop Sound or Stop looping sound action silenced its alias.
    Stopped {
        /// The alias stopped.
        alias: String,
    },
    /// It can't be heard: pending, unknown alias, no raw file or undecodable.
    Silent(SoundState),
}

/// The key a marker goes by for [`NotetrackTimeline::audition`], solo and takes: its GDT note id (`customnote3`), or an
/// exported note's name; lower-cased.
#[must_use]
pub fn marker_key(m: &NotetrackMarker) -> String {
    m.id.as_deref().unwrap_or(&m.label).trim().to_lowercase()
}

/// The alias a Stop Sound or Stop looping sound marker silences.
fn stop_alias(m: &NotetrackMarker) -> Option<&str> {
    m.action.as_deref().filter(|a| crate::notes::is_stop_sound_action(a))?;
    m.param.as_deref().map(str::trim).filter(|p| !p.is_empty())
}

fn sound_tag(m: &NotetrackMarker) -> u64 {
    tag_of(m.param.as_deref().unwrap_or(&m.label))
}

#[derive(Clone, Copy, Default)]
struct Mode {
    /// Playback: a looping row sustains.
    sustain_loops: bool,
    /// An audition: plays even when the Probability roll says no, and replaces what the alias was playing.
    force: bool,
    /// The first variant as recorded.
    dry: bool,
}

struct Take {
    variant: SoundVariant,
    volume: f32,
    cents: f32,
    passed: bool,
    repeated: bool,
}

#[derive(Clone, Debug)]
struct StoredTake {
    path: PathBuf,
    volume: f32,
    cents: f32,
    passed: bool,
}

/// The index of the variant to play: uniform (one `below` draw, as the C# picked) unless the weights differ, then
/// weighted (one `unit` draw).
fn pick(chooser: &mut dyn Chooser, variants: &[SoundVariant]) -> usize {
    let weight = |v: &SoundVariant| if v.weight.is_finite() { v.weight.max(0.0) } else { 0.0 };
    let first = weight(&variants[0]);
    let total: f32 = variants.iter().map(weight).sum();
    #[allow(clippy::float_cmp)]
    let uniform = variants.iter().all(|v| weight(v) == first);
    if uniform || total <= 0.0 {
        return chooser.below(variants.len());
    }
    let mut r = chooser.unit() * total;
    let mut last = 0;
    for (i, v) in variants.iter().enumerate() {
        let w = weight(v);
        if w > 0.0 {
            if r < w {
                return i;
            }
            r -= w;
            last = i;
        }
    }
    last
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
    /// Play each marker's first take again (variant, volume, pitch, chance), for timing comparisons.
    repeat_take: bool,
    /// The remembered takes by [`marker_key`]; a take whose file the marker no longer has is picked afresh.
    takes: HashMap<String, StoredTake>,
    /// Only this marker sounds (by [`marker_key`]).
    solo: Option<String>,
    /// What each marker did last, by [`marker_key`].
    outcomes: HashMap<String, SoundOutcome>,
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
            repeat_take: false,
            takes: HashMap::new(),
            solo: None,
            outcomes: HashMap::new(),
        }
    }

    /// The markers, by frame.
    #[must_use]
    pub fn markers(&self) -> &[NotetrackMarker] {
        &self.markers
    }

    /// Follow a silent editor seek. In particular, parking on frame zero must not fire startup
    /// notes or count as a scrub across the intervening frames. Like any seek it drops sounds still waiting on their
    /// start delay and ends loops; one-shots already sounding play out.
    pub fn park(&mut self, frame: f64) {
        self.audio.cancel_pending();
        self.state.stand_on(Some(frame));
    }

    /// The clip's last frame (the timeline spans 0..=last).
    #[must_use]
    pub fn last_frame_index(&self) -> i32 {
        self.last_frame_index
    }

    /// Shows a clip's markers, the preview standing on `current_frame` (showing them is not a move). Sound markers
    /// start pending; with `has_aliases` false they are unknown aliases at once, otherwise the host looks them up
    /// ([`pending_aliases`](Self::pending_aliases), [`apply_resolutions`](Self::apply_resolutions)) with the
    /// generation this returns, so a result for a clip since replaced is dropped. Silences everything; remembered
    /// takes are kept (a take is only reused while its marker still has that file).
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
        self.outcomes.clear();
        self.markers = self.prepared(markers, has_aliases, &HashMap::new());
        self.generation
    }

    /// The GDT entry's actions changed (an edit) on the same clip: new markers, same clip and frame. Unlike
    /// [`load`](Self::load) nothing is silenced and nothing already resolved is looked up again: a marker whose alias
    /// any current marker has resolved takes that result, so moving one action leaves every other sound (and the
    /// generation) as it was. Only an alias no marker plays any more is stopped (a removed loop). Returns the
    /// generation to resolve the still-pending aliases with.
    pub fn reload(&mut self, markers: Vec<NotetrackMarker>, has_aliases: bool) -> u64 {
        let frame = self.state.last_frame().unwrap_or(0.0);
        self.state.stand_on(Some(frame));
        self.state.forget_heard();
        let known: HashMap<String, (SoundState, Vec<SoundVariant>)> = self
            .markers
            .iter()
            .filter(|m| m.is_sound() && m.sound_state != SoundState::Pending)
            .filter_map(|m| Some((m.param.as_deref()?.to_lowercase(), (m.sound_state, m.variants.clone()))))
            .collect();
        let aliases = |list: &[NotetrackMarker]| -> HashSet<String> {
            list.iter().filter(|m| m.is_sound()).filter_map(|m| m.param.as_deref()).map(str::to_lowercase).collect()
        };
        let before = aliases(&self.markers);
        let list = self.prepared(markers, has_aliases, &known);
        for gone in before.difference(&aliases(&list)) {
            self.audio.stop_tag(tag_of(gone));
        }
        // Moving an action preserves its take. Reusing the slot for another alias
        // must discard it, even if both aliases point at the same WAV.
        let previous: HashMap<_, _> = self.markers.iter().map(|m| (marker_key(m), sound_tag(m))).collect();
        let retained: HashSet<_> = list.iter().filter_map(|m| {
            let key = marker_key(m);
            (previous.get(&key) == Some(&sound_tag(m))).then_some(key)
        }).collect();
        self.outcomes.retain(|k, _| retained.contains(k));
        self.takes.retain(|k, _| retained.contains(k));
        self.markers = list;
        self.generation
    }

    /// Markers sorted for the timeline, with what is already known applied.
    fn prepared(
        &self,
        markers: Vec<NotetrackMarker>,
        has_aliases: bool,
        known: &HashMap<String, (SoundState, Vec<SoundVariant>)>,
    ) -> Vec<NotetrackMarker> {
        let mut list: Vec<NotetrackMarker> = markers
            .into_iter()
            .map(|mut m| {
                if m.sound_state == SoundState::Pending
                    && let Some((state, variants)) = m.param.as_deref().and_then(|a| known.get(&a.to_lowercase()))
                {
                    m.sound_state = *state;
                    m.variants.clone_from(variants);
                }
                self.without_undecodable(m)
            })
            .collect();
        list.sort_by_key(|m| (m.frame, m.source)); // stable, as OrderBy/ThenBy is
        if !has_aliases {
            for m in &mut list {
                if m.sound_state == SoundState::Pending {
                    m.sound_state = SoundState::UnknownAlias;
                }
            }
        }
        list
    }

    /// Drops the clip.
    pub fn clear(&mut self) {
        self.generation += 1;
        self.silence();
        self.state.stand_on(None);
        self.markers.clear();
        self.last_frame_index = 0;
        self.outcomes.clear();
        self.takes.clear();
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
        self.play_all(&hits, true)
    }

    /// The preview's frame moved to `frame`; see [`TriggerState::frame_changed`]. Returns what started. A user move
    /// (`from_clock` false) is a seek first: sounds still waiting on their start delay are dropped and loops end, and
    /// a looping row it triggers plays once.
    pub fn frame_changed(&mut self, frame: f64, from_clock: bool) -> Vec<SoundStarted> {
        if !from_clock {
            self.audio.cancel_pending();
        }
        let hits = self.state.frame_changed(&self.markers, self.last_frame_index, frame, from_clock);
        self.play_all(&hits, from_clock)
    }

    /// Plays only the marker `key` names (its GDT note id, see [`marker_key`]) as playback would, its loop once and
    /// its Probability roll ignored, without moving the playhead or touching what the trigger rules remember. Solo
    /// does not apply. With repeat take on it plays the marker's remembered take. Replaces what that alias was
    /// playing. False when no such marker can be heard ([`last_outcome`](Self::last_outcome) says why).
    pub fn audition(&mut self, key: &str) -> bool {
        self.audition_with(key, Mode { force: true, ..Mode::default() })
    }

    /// [`audition`](Self::audition) as a dry sample: the first variant as recorded, full volume, no pitch, delay or
    /// loop (to tell the alias's settings from the file).
    pub fn audition_dry(&mut self, key: &str) -> bool {
        self.audition_with(key, Mode { force: true, dry: true, ..Mode::default() })
    }

    fn audition_with(&mut self, key: &str, mode: Mode) -> bool {
        let key = key.trim().to_lowercase();
        let Some(i) = self.markers.iter().position(|m| marker_key(m) == key) else { return false };
        self.sound(i, mode).is_some()
    }

    /// Plays each marker's first take again on every trigger (the same variant, volume, pitch and chance outcome),
    /// so a retimed action can be compared with what it was. Turning it on or off forgets the takes.
    pub fn set_repeat_take(&mut self, on: bool) {
        if self.repeat_take != on {
            self.repeat_take = on;
            self.takes.clear();
        }
    }

    /// True while takes repeat.
    #[must_use]
    pub fn repeat_take(&self) -> bool {
        self.repeat_take
    }

    /// Forgets the remembered takes: the next trigger of each marker picks afresh (and, with repeat take on, is
    /// remembered in turn).
    pub fn fresh_take(&mut self) {
        self.takes.clear();
    }

    /// Only the marker `key` names sounds (its starts and stops); `None` lets every marker sound again. Auditions
    /// ignore it. Does not silence what is already playing.
    pub fn set_solo(&mut self, key: Option<String>) {
        self.solo = key.map(|k| k.trim().to_lowercase());
    }

    /// The soloed marker's key.
    #[must_use]
    pub fn solo(&self) -> Option<&str> {
        self.solo.as_deref()
    }

    /// What the marker `key` names did the last time it was triggered or auditioned on this clip.
    #[must_use]
    pub fn last_outcome(&self, key: &str) -> Option<&SoundOutcome> {
        self.outcomes.get(&key.trim().to_lowercase())
    }

    fn play_all(&mut self, hits: &[usize], sustain_loops: bool) -> Vec<SoundStarted> {
        let mut started = Vec::new();
        for &i in hits {
            let key = marker_key(&self.markers[i]);
            if self.solo.as_ref().is_some_and(|s| *s != key) {
                continue;
            }
            if let Some(alias) = stop_alias(&self.markers[i]).map(str::to_owned) {
                self.audio.stop_tag(tag_of(&alias));
                self.outcomes.insert(key, SoundOutcome::Stopped { alias });
                continue;
            }
            if let Some(s) = self.sound(i, Mode { sustain_loops, ..Mode::default() }) {
                started.push(s);
            }
        }
        started
    }

    /// Plays marker `i` as `mode` says, recording the outcome.
    fn sound(&mut self, i: usize, mode: Mode) -> Option<SoundStarted> {
        let key = marker_key(&self.markers[i]);
        let marker = &self.markers[i];
        if marker.sound_state != SoundState::Playable || marker.variants.is_empty() {
            if marker.is_sound() {
                self.outcomes.insert(key, SoundOutcome::Silent(marker.sound_state));
            }
            return None;
        }
        let take = if mode.dry {
            Take { variant: marker.variants[0].clone(), volume: 1.0, cents: 0.0, passed: true, repeated: false }
        } else {
            self.take(i, &key)
        };
        if !take.passed && !mode.force {
            let chance = take.variant.chance;
            self.outcomes.insert(key, SoundOutcome::SkippedByChance { variant: take.variant, chance });
            return None;
        }
        let marker = &self.markers[i];
        let tag = sound_tag(marker);
        let looping = take.variant.looping && mode.sustain_loops && !mode.dry;
        let delay =
            if mode.dry { Duration::ZERO } else { Duration::from_millis(u64::from(take.variant.start_delay_ms)) };
        if looping || mode.force {
            self.audio.stop_tag(tag); // a loop restarted (the clip wrapped) or an audition repeated never stacks
        }
        self.audio.play_sound(&SoundPlay {
            path: take.variant.path.clone(),
            volume: take.volume,
            rate: SoundVariant::rate_for_cents(take.cents),
            delay,
            looping,
            tag,
        });
        let started = SoundStarted {
            marker: marker.clone(),
            variant: take.variant,
            volume: take.volume,
            pitch_cents: take.cents,
            delay,
            looping,
            repeated: take.repeated,
            dry: mode.dry,
        };
        self.outcomes.insert(key, SoundOutcome::Started(started.clone()));
        Some(started)
    }

    /// The variant, volume, pitch and chance roll for marker `i`: its remembered take when repeating, else drawn in
    /// that order (the variant and volume draws are the C#'s; pitch and chance draw only when the row has them).
    fn take(&mut self, i: usize, key: &str) -> Take {
        let variants = &self.markers[i].variants;
        if self.repeat_take
            && let Some(t) = self.takes.get(key)
            && let Some(v) = variants.iter().find(|v| v.path == t.path)
        {
            return Take { variant: v.clone(), volume: t.volume, cents: t.cents, passed: t.passed, repeated: true };
        }
        let variant = variants[pick(self.chooser.as_mut(), variants)].clone();
        let volume = variant.volume_min + self.chooser.unit() * (variant.volume_max - variant.volume_min);
        let cents = if variant.pitch_max > variant.pitch_min {
            variant.pitch_min + self.chooser.unit() * (variant.pitch_max - variant.pitch_min)
        } else {
            variant.pitch_min
        };
        let passed = variant.chance >= 1.0 || self.chooser.unit() < variant.chance;
        if self.repeat_take {
            self.takes.insert(key.to_owned(), StoredTake { path: variant.path.clone(), volume, cents, passed });
        }
        Take { variant, volume, cents, passed, repeated: false }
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

    /// Stops every sound (pause, stop, a new clip): playing, looping, waiting on a start delay or still queued.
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
