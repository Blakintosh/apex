//! The alias playback description end to end through the timeline, deterministically (a seeded chooser and a
//! recording output): pitch and volume ranges, the Probability roll apart from selection weights, start delays,
//! looping and stopping by alias, the seeks that cancel, auditions, repeat takes and solo, and an edit that leaves
//! unrelated sounds alone.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::float_cmp)]

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use ap_audio::{
    Chooser, NotetrackAudio, NotetrackMarker, NotetrackSource, NotetrackTimeline, SeededChooser, SoundOutcome,
    SoundPlay, SoundResolution, SoundState, SoundVariant, tag_of,
};

#[derive(Clone, Debug, PartialEq)]
enum Event {
    Play(SoundPlay),
    StopAll,
    StopTag(u64),
    Cancel,
}

#[derive(Clone, Default)]
struct Log(Arc<Mutex<Vec<Event>>>);

impl Log {
    fn take(&self) -> Vec<Event> {
        std::mem::take(&mut *self.0.lock().unwrap())
    }

    fn plays(&self) -> Vec<SoundPlay> {
        self.take().into_iter().filter_map(|e| if let Event::Play(p) = e { Some(p) } else { None }).collect()
    }
}

impl NotetrackAudio for Log {
    fn play(&self, path: &Path, volume: f32) {
        self.play_sound(&SoundPlay::once(path, volume));
    }

    fn stop_all(&self) {
        self.0.lock().unwrap().push(Event::StopAll);
    }

    fn play_sound(&self, sound: &SoundPlay) {
        self.0.lock().unwrap().push(Event::Play(sound.clone()));
    }

    fn stop_tag(&self, tag: u64) {
        self.0.lock().unwrap().push(Event::StopTag(tag));
    }

    fn cancel_pending(&self) {
        self.0.lock().unwrap().push(Event::Cancel);
    }
}

fn note(id: &str, frame: i32, action: &str, alias: &str, variants: Vec<SoundVariant>) -> NotetrackMarker {
    let mut m = NotetrackMarker::new(frame, id, NotetrackSource::Gdt);
    m.id = Some(id.into());
    m.action = Some(action.into());
    m.param = Some(alias.into());
    m.sound_state = if variants.is_empty() { SoundState::None } else { SoundState::Playable };
    m.variants = variants;
    m
}

fn sound(id: &str, frame: i32, variants: Vec<SoundVariant>) -> NotetrackMarker {
    note(id, frame, "Sound", id, variants)
}

fn wav(name: &str) -> SoundVariant {
    SoundVariant::new(PathBuf::from(format!("{name}.wav")), 1.0, 1.0)
}

fn timeline(seed: u64) -> (NotetrackTimeline, Log) {
    let log = Log::default();
    (NotetrackTimeline::new(Box::new(log.clone()), Box::new(SeededChooser::new(seed))), log)
}

/// Steps back and forth over frame 1 `n` times; every forward step triggers the marker there.
fn trigger(t: &mut NotetrackTimeline, n: usize) {
    for _ in 0..n {
        t.frame_changed(0.0, false);
        t.frame_changed(1.0, false);
    }
}

#[test]
fn changing_a_slots_alias_resets_its_take_even_when_the_file_is_shared() {
    let (mut t, log) = timeline(7);
    let slot = "customnote0";
    t.load(vec![note(slot, 1, "Sound", "loud", vec![wav("sample")])], 10, true, 0.0);
    t.set_repeat_take(true);
    assert!(t.audition(slot));
    let quiet = SoundVariant::new("sample.wav", 0.25, 0.25);
    t.reload(vec![note(slot, 1, "Sound", "quiet", vec![quiet])], true);
    assert!(t.last_outcome(slot).is_none());
    assert!(t.audition(slot));
    assert_eq!(log.plays().iter().map(|p| p.volume).collect::<Vec<_>>(), [1.0, 0.25]);
}

#[test]
fn pitch_and_volume_are_drawn_within_their_ranges_and_pitch_becomes_the_rate() {
    let (mut t, log) = timeline(7);
    let v = SoundVariant { pitch_min: -200.0, pitch_max: 300.0, ..SoundVariant::new("a.wav", 0.25, 0.75) };
    t.load(vec![sound("customnote0", 1, vec![v])], 10, true, 0.0);
    trigger(&mut t, 400);
    let plays = log.plays();
    assert_eq!(plays.len(), 400);
    let cents: Vec<f32> = plays.iter().map(|p| 1200.0 * p.rate.log2()).collect();
    assert!(cents.iter().all(|c| (-200.01..300.01).contains(c)), "{cents:?}");
    assert!(cents.iter().any(|c| *c < -150.0) && cents.iter().any(|c| *c > 250.0), "the whole range is used");
    assert!(plays.iter().all(|p| (0.25..0.75).contains(&p.volume)));
    // Same seed, same takes: the draws are deterministic.
    let (mut again, log2) = timeline(7);
    again.load(
        vec![sound(
            "customnote0",
            1,
            vec![SoundVariant { pitch_min: -200.0, pitch_max: 300.0, ..SoundVariant::new("a.wav", 0.25, 0.75) }],
        )],
        10,
        true,
        0.0,
    );
    trigger(&mut again, 400);
    assert_eq!(log2.plays(), plays);
}

#[test]
fn a_row_without_pitch_or_chance_draws_exactly_what_the_csharp_did() {
    // The C# drew `below(variants)` then `unit()` for the volume; a plain row must keep that sequence.
    let (mut t, log) = timeline(42);
    let variants = vec![SoundVariant::new("a.wav", 0.2, 0.8), SoundVariant::new("b.wav", 0.2, 0.8)];
    t.load(vec![sound("customnote0", 1, variants.clone())], 10, true, 0.0);
    trigger(&mut t, 50);
    let mut c = SeededChooser::new(42);
    for p in log.plays() {
        let v = &variants[c.below(2)];
        assert_eq!(p.path, v.path);
        assert_eq!(p.volume, 0.2 + c.unit() * 0.6);
        assert_eq!((p.rate, p.delay, p.looping), (1.0, Duration::ZERO, false));
    }
}

#[test]
fn probability_is_the_chance_a_trigger_plays_and_a_skip_is_reported() {
    let (mut t, log) = timeline(3);
    let half = SoundVariant { chance: 0.5, ..wav("a") };
    let never = SoundVariant { chance: 0.0, ..wav("b") };
    t.load(vec![sound("customnote0", 1, vec![half]), sound("customnote1", 2, vec![never])], 10, true, 0.0);
    trigger(&mut t, 1000);
    let heard = log.plays().len();
    assert!((420..580).contains(&heard), "about half of 1000: {heard}");
    t.frame_changed(1.0, false);
    t.frame_changed(2.0, false);
    assert!(log.plays().is_empty(), "chance 0 never plays");
    assert!(
        matches!(t.last_outcome("customnote1"), Some(SoundOutcome::SkippedByChance { chance, .. }) if *chance == 0.0)
    );
    // An audition plays it anyway: it was asked for.
    assert!(t.audition("CustomNote1"));
    assert_eq!(log.plays().len(), 1);
}

#[test]
fn selection_weights_pick_variants_in_proportion_and_are_not_the_chance() {
    let (mut t, log) = timeline(11);
    let a = SoundVariant { weight: 3.0, ..wav("a") };
    let b = SoundVariant { weight: 1.0, ..wav("b") };
    let none = SoundVariant { weight: 0.0, ..wav("c") };
    t.load(vec![sound("customnote0", 1, vec![a, b, none])], 10, true, 0.0);
    trigger(&mut t, 4000);
    let mut count: HashMap<PathBuf, usize> = HashMap::new();
    for p in log.plays() {
        *count.entry(p.path).or_default() += 1;
    }
    let total: usize = count.values().sum();
    assert_eq!(total, 4000, "a weight never silences a trigger");
    let a = count[Path::new("a.wav")] as f32 / 4000.0;
    assert!((a - 0.75).abs() < 0.03, "a is 3 of 4: {a}");
    assert!(!count.contains_key(Path::new("c.wav")), "weight 0 is never picked");
}

#[test]
fn the_start_delay_travels_with_the_play_and_a_user_move_or_park_cancels_waits_and_loops() {
    let (mut t, log) = timeline(1);
    let delayed = SoundVariant { start_delay_ms: 125, ..wav("a") };
    t.load(vec![sound("customnote0", 1, vec![delayed])], 10, true, 0.0);
    assert_eq!(log.take(), [Event::StopAll], "a new clip silences everything");
    t.playback_started(0.0);
    t.frame_changed(1.5, true);
    assert_eq!(
        log.take(),
        [Event::Play(SoundPlay {
            delay: Duration::from_millis(125),
            tag: tag_of("customnote0"),
            ..SoundPlay::once(Path::new("a.wav"), 1.0)
        })]
    );
    t.frame_changed(3.0, false);
    assert_eq!(log.take(), [Event::Cancel], "a user move is a seek");
    t.park(0.0);
    assert_eq!(log.take(), [Event::Cancel]);
    t.frame_changed(1.0, true);
    assert_eq!(log.plays().len(), 1, "park stood on 0 without firing; the clock then passed 1");
}

#[test]
fn a_loop_sustains_only_in_playback_restarts_on_wrap_and_a_stop_action_ends_it() {
    let (mut t, log) = timeline(1);
    let looping = SoundVariant { looping: true, ..wav("hum") };
    let markers = vec![
        note("customnote0", 2, "Start looping sound", "amb_hum", vec![looping]),
        note("customnote1", 6, "Stop looping sound", "AMB_HUM", Vec::new()),
    ];
    t.load(markers, 10, true, 0.0);
    log.take();
    let tag = tag_of("amb_hum");
    t.playback_started(0.0);
    t.frame_changed(3.0, true);
    let events = log.take();
    assert_eq!(events[0], Event::StopTag(tag), "a loop restarts rather than stacks");
    assert!(matches!(&events[1], Event::Play(p) if p.looping && p.tag == tag));
    t.frame_changed(7.0, true);
    assert_eq!(log.take(), [Event::StopTag(tag)], "the stop action ends it");
    assert!(matches!(t.last_outcome("customnote1"), Some(SoundOutcome::Stopped { alias }) if alias == "AMB_HUM"));
    // A step onto it while paused plays the loop once.
    t.frame_changed(1.0, false);
    t.frame_changed(2.0, false);
    let plays = log.plays();
    assert!(plays.len() == 1 && !plays[0].looping);
    // Pausing silences everything, loops and waits included.
    t.silence();
    assert_eq!(log.take(), [Event::StopAll]);
}

#[test]
fn audition_plays_one_marker_by_id_without_moving_the_playhead() {
    let (mut t, log) = timeline(5);
    let markers = vec![
        sound("customnote0", 4, vec![wav("a")]),
        sound(
            "customnote1",
            4,
            vec![SoundVariant { looping: true, start_delay_ms: 40, pitch_min: 100.0, pitch_max: 100.0, ..wav("b") }],
        ),
    ];
    t.load(markers, 10, true, 3.0);
    log.take();
    assert!(t.audition("customnote1"));
    let events = log.take();
    assert_eq!(events[0], Event::StopTag(tag_of("customnote1")), "a repeated audition replaces its alias");
    let Event::Play(p) = &events[1] else { panic!("{events:?}") };
    assert_eq!(p.path, Path::new("b.wav"));
    assert!(!p.looping, "an audition plays a loop once");
    assert_eq!(p.delay, Duration::from_millis(40));
    assert!((p.rate - SoundVariant::rate_for_cents(100.0)).abs() < 1e-6);
    // The playhead is still on 3: a step to 4 is a step (both markers sound), not a jump from somewhere else.
    t.frame_changed(4.0, false);
    assert_eq!(log.plays().len(), 2);
    // Dry: the file as recorded.
    assert!(t.audition_dry("customnote1"));
    let dry = log.plays();
    assert_eq!((dry[0].volume, dry[0].rate, dry[0].delay, dry[0].looping), (1.0, 1.0, Duration::ZERO, false));
    assert!(matches!(t.last_outcome("customnote1"), Some(SoundOutcome::Started(s)) if s.dry));
    assert!(!t.audition("customnote9"));
}

#[test]
fn audition_says_why_a_marker_is_silent() {
    let (mut t, _log) = timeline(1);
    let mut pending = sound("customnote0", 1, Vec::new());
    pending.sound_state = SoundState::Pending;
    let mut missing = sound("customnote1", 2, Vec::new());
    missing.sound_state = SoundState::NoRawFile;
    t.load(vec![pending, missing], 10, true, 0.0);
    assert!(!t.audition("customnote0"));
    assert_eq!(t.last_outcome("customnote0"), Some(&SoundOutcome::Silent(SoundState::Pending)));
    assert!(!t.audition("customnote1"));
    assert_eq!(t.last_outcome("customnote1"), Some(&SoundOutcome::Silent(SoundState::NoRawFile)));
}

#[test]
fn repeat_take_replays_the_same_take_until_a_fresh_one_is_asked_for() {
    let (mut t, log) = timeline(9);
    let variants: Vec<SoundVariant> = ["a", "b", "c", "d"]
        .iter()
        .map(|n| SoundVariant {
            pitch_min: -100.0,
            pitch_max: 100.0,
            ..SoundVariant::new(format!("{n}.wav"), 0.1, 0.9)
        })
        .collect();
    t.load(vec![sound("customnote0", 1, variants.clone())], 10, true, 0.0);
    t.set_repeat_take(true);
    trigger(&mut t, 20);
    assert!(t.audition("customnote0"));
    let plays = log.plays();
    assert!(plays.windows(2).all(|w| w[0] == w[1]), "every trigger and the audition replay one take");
    // The marker moves (an edit reloads it at another frame): the take is kept for the comparison.
    t.reload(vec![sound("customnote0", 2, variants.clone())], true);
    t.frame_changed(1.0, false);
    t.frame_changed(2.0, false);
    assert_eq!(log.plays(), [plays[0].clone()]);
    assert!(matches!(t.last_outcome("customnote0"), Some(SoundOutcome::Started(s)) if s.repeated));
    // A fresh take differs (over a few tries; four variants and continuous volume make a repeat unlikely).
    let fresh = (0..5).any(|_| {
        t.fresh_take();
        t.frame_changed(1.0, false);
        t.frame_changed(2.0, false);
        log.plays()[0] != plays[0]
    });
    assert!(fresh);
    t.set_repeat_take(false);
    for _ in 0..20 {
        t.frame_changed(1.0, false);
        t.frame_changed(2.0, false);
    }
    let free = log.plays();
    assert!(free.windows(2).any(|w| w[0] != w[1]), "off: every trigger draws again");
}

#[test]
fn solo_lets_only_one_marker_sound_and_none_restores_the_rest() {
    let (mut t, log) = timeline(1);
    let markers = vec![
        sound("customnote0", 1, vec![wav("a")]),
        sound("customnote1", 1, vec![wav("b")]),
        note("customnote2", 1, "Stop Sound", "customnote0", Vec::new()),
    ];
    t.load(markers, 10, true, 0.0);
    log.take();
    t.set_solo(Some("CustomNote1".into()));
    assert_eq!(t.solo(), Some("customnote1"));
    t.frame_changed(1.0, false);
    let events = log.take();
    assert_eq!(events.len(), 2, "{events:?}");
    assert!(
        matches!(&events[1], Event::Play(p) if p.path == Path::new("b.wav")),
        "only b; the other note's stop too is muted"
    );
    assert!(t.audition("customnote0"), "an audition ignores solo");
    log.take();
    t.set_solo(None);
    t.frame_changed(0.0, false);
    t.frame_changed(1.0, false);
    let events = log.take();
    assert_eq!(events.iter().filter(|e| matches!(e, Event::Play(_))).count(), 2);
    assert!(events.contains(&Event::StopTag(tag_of("customnote0"))));
}

#[test]
fn an_edit_keeps_resolved_sounds_and_does_not_silence_or_drop_in_flight_lookups() {
    let (mut t, log) = timeline(1);
    let pending = |id: &str, frame: i32, alias: &str| {
        let mut m = note(id, frame, "Sound", alias, Vec::new());
        m.sound_state = SoundState::Pending;
        m
    };
    let generation = t.load(vec![pending("customnote0", 1, "a"), pending("customnote1", 5, "loop")], 10, true, 0.0);
    let resolved = |path: &str, looping: bool| SoundResolution {
        state: SoundState::Playable,
        variants: vec![SoundVariant { looping, ..wav(path) }],
    };
    let found = HashMap::from([("a".to_owned(), resolved("a", false)), ("loop".to_owned(), resolved("l", true))]);
    assert!(t.apply_resolutions(generation, &found));
    log.take();
    // Move customnote0 from 1 to 3 and add a note with a new alias: one reload.
    let again = t.reload(
        vec![pending("customnote0", 3, "a"), pending("customnote1", 5, "loop"), pending("customnote2", 7, "new")],
        true,
    );
    assert_eq!(again, generation, "an edit keeps the clip's generation");
    assert!(log.take().is_empty(), "nothing silenced, nothing stopped");
    assert_eq!(t.pending_aliases(), ["new"], "only the new alias is looked up");
    assert_eq!(t.markers()[0].sound_state, SoundState::Playable);
    assert!(t.apply_resolutions(generation, &HashMap::from([("new".to_owned(), resolved("n", false))])));
    // Removing the loop's action stops that alias, and only it.
    t.reload(vec![pending("customnote0", 3, "a"), pending("customnote2", 7, "new")], true);
    assert_eq!(log.take(), [Event::StopTag(tag_of("loop"))]);
}

#[test]
fn diagnostics_say_which_variant_played_and_what_was_applied() {
    let (mut t, _log) = timeline(2);
    let v = SoundVariant {
        start_delay_ms: 25,
        approximations: vec!["fades not applied"],
        ..SoundVariant::new("dir/fire_02.wav", 0.5, 0.5)
    };
    t.load(vec![sound("customnote0", 1, vec![v])], 10, true, 0.0);
    let started = t.frame_changed(1.0, false);
    assert_eq!(
        started[0].describe(),
        "fire_02.wav  \u{b7}  vol 50%  \u{b7}  delay 25 ms  \u{b7}  approximate: fades not applied"
    );
}
