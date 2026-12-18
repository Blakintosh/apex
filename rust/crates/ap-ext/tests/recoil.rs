//! The recoil preview's pure parts (Apex.Shots' RecoilChecks driver checks, RecoilOverlayChecks trace and note
//! checks): the trigger and ADS driver, the spray trace and its readout, and the module's notes in the form's words.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, reason = "a test fails by panicking")]

mod common;

use std::cell::RefCell;
use std::rc::Rc;

use ap_ext::key_text;
use ap_ext::sim::api::{Frame, Parts};
use ap_ext::sim::driver::{MAX_QUIET_SECONDS, MAX_STEP, RecoilDriver, SETTLE_SECONDS};
use ap_ext::sim::readout::{self, Readout};
use ap_ext::sim::spray::{DOT_CAPACITY, SETTLE_DEGREES, SprayTrace, TRAIL_CAPACITY};
use common::*;

const FRAME: f32 = 1.0 / 64.0;

type Rig = (RecoilDriver, Rc<RefCell<Vec<(f32, f32, u32)>>>, Rc<std::cell::Cell<u32>>);

fn rig(kind: &str, fire: f32) -> Rig {
    let sim = Scripted::new(kind);
    let (steps, resets) = (sim.steps.clone(), sim.resets.clone());
    let mut d = RecoilDriver::new();
    d.fire_time = fire;
    d.set_simulation(Some(Box::new(sim)));
    (d, steps, resets)
}

fn shot_steps(steps: &[(f32, f32, u32)]) -> Vec<usize> {
    steps.iter().enumerate().filter(|(_, s)| s.2 > 0).map(|(i, _)| i).collect()
}

#[test]
fn ap_prev_62_held_fires_on_the_beat_and_rests() {
    let (mut d, steps, _) = rig("decay", 0.125);
    assert!(!d.needs_frames(), "at rest nothing asks for frames");
    d.press_trigger();
    for _ in 0..64 {
        d.step(FRAME);
    }
    assert_eq!(shot_steps(&steps.borrow()), [0, 8, 16, 24, 32, 40, 48, 56]);
    assert!(steps.borrow().iter().all(|s| s.2 <= 1) && d.rounds() == 8);
    d.release_trigger();
    let mut settle = 0;
    while d.needs_frames() && settle < 64 * 20 {
        d.step(FRAME);
        settle += 1;
    }
    assert!(!d.needs_frames() && settle > 16 && settle < 64 * 3, "{settle}");
    assert!(d.frame().view_angles[0].abs() < 0.01);
}

#[test]
fn ap_prev_62_taps_fire_one_and_never_faster_than_the_weapon() {
    let (mut d, steps, _) = rig("decay", 0.125);
    d.press_trigger();
    d.release_trigger();
    for _ in 0..32 {
        d.step(FRAME);
    }
    assert_eq!(shot_steps(&steps.borrow()), [0]);
    assert_eq!(d.rounds(), 1);
    d.press_trigger();
    d.release_trigger();
    d.step(FRAME);
    assert_eq!(shot_steps(&steps.borrow()), [0, 32]);
    d.press_trigger();
    d.release_trigger();
    for _ in 0..12 {
        d.step(FRAME);
    }
    assert_eq!(shot_steps(&steps.borrow()), [0, 32, 40]);
}

#[test]
fn ap_prev_62_long_and_tiny_frames() {
    let (mut d, steps, _) = rig("decay", 0.125);
    d.press_trigger();
    d.step(1.0);
    d.step(0.0002);
    d.step(0.0002);
    let sent = steps.borrow().len();
    d.step(0.0002);
    let s = steps.borrow();
    assert_eq!(s[0].0, MAX_STEP);
    assert_eq!(sent, 1);
    assert_eq!(s.len(), 2);
    assert!((s[1].0 - 0.0006).abs() < 1e-6);
}

#[test]
fn ap_prev_62_ads_moves_over_the_transition_time() {
    let (mut d, steps, _) = rig("decay", 0.1);
    d.ads_in_time = 0.25;
    d.ads_out_time = 0.0;
    d.set_aim_down_sights(true);
    assert!(d.needs_frames());
    for _ in 0..8 {
        d.step(FRAME);
    }
    let half = d.ads();
    for _ in 0..8 {
        d.step(FRAME);
    }
    assert_eq!(half, 0.5);
    assert_eq!(d.ads(), 1.0);
    assert_eq!(steps.borrow()[7].1, 0.5);
    d.set_aim_down_sights(false);
    d.step(FRAME);
    assert_eq!(d.ads(), 0.0, "a transition time of 0 is at once");
}

#[test]
fn ap_prev_62_restless_motion_stops_after_the_quiet_limit_and_failures_dont_keep_it_going() {
    let (mut d, _, _) = rig("counter", 0.125);
    d.press_trigger();
    d.release_trigger();
    let mut n = 0;
    while d.needs_frames() && n < 64 * 60 {
        d.step(FRAME);
        n += 1;
    }
    assert!((n as f32 * FRAME - MAX_QUIET_SECONDS).abs() <= 2.0 * FRAME, "{n}");

    let (mut d, _, _) = rig("fail", 0.1);
    d.press_trigger();
    d.release_trigger();
    let mut n = 0;
    while d.needs_frames() && n < 640 {
        d.step(FRAME);
        n += 1;
    }
    assert!(n as f32 <= SETTLE_SECONDS / FRAME + 2.0, "{n}");
}

#[test]
fn ap_prev_62_reset_and_no_simulation() {
    let (mut d, _, resets) = rig("decay", 0.1);
    d.press_trigger();
    d.step(FRAME);
    d.reset();
    assert!(
        resets.get() == 1
            && !d.is_trigger_held()
            && d.rounds() == 0
            && *d.frame() == Frame::default()
            && !d.needs_frames()
    );
    let mut none = RecoilDriver::new();
    none.press_trigger();
    assert!(!none.is_trigger_held() && !none.needs_frames());
}

fn near(a: f32, b: f32, eps: f32) -> bool {
    (a - b).abs() <= eps
}

#[test]
fn ap_prev_64_one_tap_one_dot_climb_drift_and_settle() {
    let dt = 0.01;
    let mut t = SprayTrace::new();
    t.add(dt, 1, &view(-1.0, 0.1, Parts::ALL));
    t.add(dt, 0, &view(-2.0, 0.3, Parts::ALL));
    t.add(dt, 0, &view(-1.5, 0.2, Parts::ALL));
    t.add(dt, 0, &view(-0.5, 0.05, Parts::ALL));
    let mut settled_after = None;
    for i in 0..11 {
        t.add(dt, 0, &view(-0.04, 0.0, Parts::ALL));
        if settled_after.is_none() && t.settle_ms().is_some() {
            settled_after = Some(i);
        }
    }
    assert!(t.dot_count() == 1 && t.dot(0) == [-2.0, 0.3] && t.shots() == 1 && t.has_burst());
    assert!(near(t.climb(), 2.0, 1e-4) && near(t.drift(), 0.3, 1e-4));
    assert!(near(t.settle_ms().unwrap(), 50.0, 0.01) && settled_after == Some(10) && !t.does_not_return());
    assert!(t.trail_count() == 5 && t.trail_point(0) == [-1.0, 0.1] && t.trail_point(4) == [-0.04, 0.0]);
    let r = Readout::of(&t);
    assert_eq!((r.climb.as_str(), r.drift.as_str(), r.settle.as_str()), ("2.0°", "0.3° left", "50 ms"));
    assert_eq!(readout::drift_of(-0.84), "0.8° right");
    assert_eq!(readout::drift_of(0.04), "0.0°");
    assert_eq!(readout::degrees(-1.0), "0.0°");
    assert_eq!(readout::degrees(3.24), readout::degrees(3.2));
    // Settled, the next round is a new burst.
    t.add(dt, 1, &view(-0.8, 0.0, Parts::ALL));
    assert!(
        t.dot_count() == 1
            && t.shots() == 1
            && t.settle_ms().is_none()
            && near(t.climb(), 0.8, 1e-4)
            && t.trail_count() == 1
    );
    let _ = SETTLE_DEGREES;
}

#[test]
fn ap_prev_64_held_rest_still_and_shared_dots() {
    let dt = 0.01;
    let mut t = SprayTrace::new();
    let pitches = [-1.0, -1.5, -1.2, -2.0, -2.6, -2.4, -3.0, -3.5, -3.0];
    for (i, p) in pitches.iter().enumerate() {
        t.add(dt, u32::from(i % 3 == 0), &view(*p, 0.0, Parts::ALL));
    }
    assert!(t.dot_count() == 3 && t.dot(0)[0] == -1.5 && t.dot(1)[0] == -2.6 && t.dot(2)[0] == -3.5 && t.shots() == 3);
    t.rest();
    assert!(t.does_not_return() && t.settle_ms().is_none());
    t.add(dt, 1, &view(-0.2, 0.0, Parts::ALL));
    assert!(t.dot_count() == 1 && t.shots() == 1 && !t.does_not_return());

    let mut t = SprayTrace::new();
    t.add(dt, 1, &view(0.0, 0.0, Parts::ALL));
    t.add(dt, 1, &view(0.0, 0.0, Parts::ALL));
    t.add(dt, 0, &view(0.0, 0.0, Parts::ALL));
    t.rest();
    assert!(!t.does_not_return() && near(t.settle_ms().unwrap(), 10.0, 0.01) && t.climb() == 0.0);

    let mut t = SprayTrace::new();
    t.add(dt, 1, &view(-1.0, 0.0, Parts::ALL));
    t.add(dt, 0, &view(-0.5, 0.0, Parts::ALL));
    t.add(dt, 2, &view(-1.2, -0.4, Parts::ALL));
    assert!(
        t.shots() == 3
            && t.dot_count() == 3
            && t.dot(1) == t.dot(2)
            && t.dot(1) == [-1.2, -0.4]
            && near(t.drift(), -0.4, 1e-4)
    );

    let mut t = SprayTrace::new();
    t.add(dt, 1, &view(-3.0, 1.0, Parts::GUN_ANGLES));
    t.add(dt, 0, &view(-3.0, 1.0, Parts::GUN_ANGLES));
    t.rest();
    assert!(!t.view_supported() && t.dot_count() == 0 && t.trail_count() == 0 && t.shots() == 1 && t.climb() == 0.0);
    assert_eq!(Readout::of(&t).measure_note, Some(readout::NO_VIEW_KICK));
    let v = t.version();
    t.add(dt, 1, &Frame::failed("no"));
    assert!(t.version() == v && t.shots() == 1);
    t.clear();
    assert!(
        t.view_supported()
            && t.dot_count() == 0
            && t.trail_count() == 0
            && t.shots() == 0
            && !t.has_burst()
            && t.settle_ms().is_none()
    );
}

#[test]
fn ap_prev_64_twenty_thousand_steps_keep_the_newest_marks() {
    let mut t = SprayTrace::new();
    t.add(0.01, 1, &view(-1.0, 0.0, Parts::ALL));
    for i in 0..20_000 {
        t.add(0.01, u32::from(i % 7 == 0), &view(-1.0 - i as f32 * 0.001, (i as f32 * 0.01).sin(), Parts::ALL));
    }
    assert_eq!(t.dot_count(), DOT_CAPACITY);
    assert_eq!(t.trail_count(), TRAIL_CAPACITY);
    assert!(near(t.dot(t.dot_count() - 1)[0], t.trail_point(t.trail_count() - 1)[0], 0.01));
}

#[test]
fn ap_prev_64_through_the_driver_a_tap_and_an_ads_burst() {
    let run = |d: &mut RecoilDriver, t: &mut SprayTrace| {
        let mut i = 0;
        while i < 64 * 20 && d.needs_frames() {
            let (needs, sent) = d.step(FRAME);
            if let Some(s) = sent {
                t.add(s.dt, s.shots, &s.frame);
            }
            if !needs {
                t.rest();
            }
            i += 1;
        }
    };
    let (mut d, _, _) = rig("decay", 0.125);
    d.ads_in_time = 0.25;
    let mut t = SprayTrace::new();
    d.press_trigger();
    d.release_trigger();
    run(&mut d, &mut t);
    assert!(t.dot_count() == 1 && t.shots() == 1, "{} {}", t.dot_count(), t.shots());
    let ms = t.settle_ms().unwrap();
    assert!(ms > 80.0 && ms < 160.0 && (t.dot(0)[0] + 1.0).abs() < 0.5, "{ms}");

    let (mut d, _, _) = rig("adsdrift", 0.125);
    d.ads_in_time = 0.25;
    let mut t = SprayTrace::new();
    d.set_aim_down_sights(true);
    run(&mut d, &mut t);
    d.press_trigger();
    for _ in 0..16 {
        let (_, sent) = d.step(FRAME);
        if let Some(s) = sent {
            t.add(s.dt, s.shots, &s.frame);
        }
    }
    d.release_trigger();
    run(&mut d, &mut t);
    assert!(d.ads() == 1.0 && t.shots() == 2 && t.dot_count() == 2 && t.drift() > 0.3 && t.settle_ms().is_some());
}

#[test]
fn ap_prev_68_notes_say_parts_left_out_and_keys_as_labels() {
    assert_eq!(readout::note_of(&Frame { ok: true, supported: Parts::ALL, ..Frame::default() }), None);
    assert_eq!(readout::note_of(&Frame::failed("")), None);
    assert_eq!(
        readout::note_of(&Frame { ok: true, supported: Parts::VIEW_ANGLES, ..Frame::default() }).as_deref(),
        Some("Not simulated: view origin, gun angles, gun origin.")
    );
    assert_eq!(readout::note_of(&Frame { ok: true, note: "mine".into(), ..Frame::default() }).as_deref(), Some("mine"));
    let notes = ap_ext::loader::load_all(&group("notes")).manifests.remove(0);
    for (note, said) in [
        ("no wtSpringGun*: BO3's own gun kick isn't simulated", "no “Spring: gun”: BO3's own gun kick isn't simulated"),
        (
            "no wtSpring* keys: BO3's own view and gun kick aren't simulated",
            "no “Spring” keys: BO3's own view and gun kick aren't simulated",
        ),
        (
            "this weapon has no kick or offset-pattern keys (wtKick*, wtWop*) to preview",
            "this weapon has no kick or offset-pattern keys (“Kick sets”, “Offset patterns”) to preview",
        ),
        (
            "wtRecoil is off, so this weapon has no weapon-tech kick to preview",
            "“Kick and offsets” is off, so this weapon has no weapon-tech kick to preview",
        ),
        ("wtKick3 can't be read, skipped as in game", "“Kick sets row 3” can't be read, skipped as in game"),
        ("wtKickReturn/Maintain can't be read", "“Kick return”/Maintain can't be read"),
        ("wtWopCurve* look odd; wtSway* too", "“Curve” look odd; “Idle 1” too"),
        (
            "noise patterns use a fixed seed (in game they vary per burst)",
            "noise patterns use a fixed seed (in game they vary per burst)",
        ),
        ("wtNoSuchKey and wtZz* stay as written", "wtNoSuchKey and wtZz* stay as written"),
    ] {
        assert_eq!(key_text::to_labels(note, &notes), said);
    }
    assert!(matches!(key_text::to_labels("no keys here", &notes), std::borrow::Cow::Borrowed(_)));
}

#[test]
fn ap_prev_69_fire_tip() {
    assert_eq!(
        readout::fire_tip("Fire (Space)", true, 0.125),
        "Fire (Space): hold to fire at the weapon's fire time (125 ms a round), tap for one"
    );
    assert_eq!(
        readout::fire_tip("Fire", false, 0.1),
        "Nothing to fire: the preview module isn't simulating this weapon"
    );
}
