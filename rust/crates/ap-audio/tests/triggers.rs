//! The notetrack trigger rules against goldens recorded from the C# `NotetrackTimeline` (AP-SND-01, AP-SND-02).
//! `tests/golden/triggers.txt` is the output of `oracle/` (see its header): each case lists its markers and a sequence
//! of moves, and for every move the markers that sounded. Re-record with
//! `dotnet run --project rust/crates/ap-audio/oracle -- rust/crates/ap-audio/tests/golden/triggers.txt`.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::sync::{Arc, Mutex};

use ap_audio::{
    NotetrackAudio, NotetrackMarker, NotetrackSource, NotetrackTimeline, SeededChooser, SoundState, SoundVariant,
};

const GOLDEN: &str = include_str!("golden/triggers.txt");

#[derive(Clone, Default)]
struct Heard(Arc<Mutex<Vec<String>>>);

impl NotetrackAudio for Heard {
    fn play(&self, path: &std::path::Path, _volume: f32) {
        self.0.lock().unwrap().push(path.file_stem().unwrap().to_string_lossy().into_owned());
    }

    fn stop_all(&self) {}
}

type Step = (Vec<String>, Vec<String>);

struct Case {
    id: String,
    last: i32,
    start: f64,
    markers: Vec<NotetrackMarker>,
    steps: Vec<Step>,
}

fn parse() -> Vec<Case> {
    let mut cases: Vec<Case> = Vec::new();
    for line in GOLDEN.lines() {
        let f: Vec<&str> = line.split('\t').collect();
        match f[0] {
            "case" => cases.push(Case {
                id: f[1].into(),
                last: f[2].parse().unwrap(),
                start: f[3].parse().unwrap(),
                markers: Vec::new(),
                steps: Vec::new(),
            }),
            "marker" => {
                let case = cases.last_mut().unwrap();
                let source = if f[3] == "E" { NotetrackSource::Export } else { NotetrackSource::Gdt };
                let mut m = NotetrackMarker::new(f[2].parse().unwrap(), f[1], source);
                m.sound_state = match f[4] {
                    "P" => SoundState::Playable,
                    "N" => SoundState::None,
                    _ => SoundState::UnknownAlias,
                };
                if m.sound_state == SoundState::Playable {
                    m.variants =
                        vec![SoundVariant { path: format!("p/{}.wav", f[1]).into(), volume_min: 1.0, volume_max: 1.0 }];
                }
                case.markers.push(m);
            }
            "step" => {
                let arrow = f.iter().position(|x| *x == "=>").unwrap();
                let played = f
                    .get(arrow + 1)
                    .map_or_else(Vec::new, |s| s.split(',').filter(|x| !x.is_empty()).map(String::from).collect());
                let op = f[1..arrow].iter().map(|s| (*s).to_owned()).collect();
                cases.last_mut().unwrap().steps.push((op, played));
            }
            other => panic!("unknown golden line {other}"),
        }
    }
    cases
}

#[test]
fn ap_snd_01_ap_snd_02_every_step_of_every_golden_case_sounds_what_the_csharp_did() {
    let cases = parse();
    assert!(cases.len() >= 400);
    let mut steps = 0;
    let mut sounded = 0;
    for case in &cases {
        let heard = Heard::default();
        let mut t = NotetrackTimeline::new(Box::new(heard.clone()), Box::new(SeededChooser::new(1)));
        t.load(case.markers.clone(), case.last, false, case.start);
        for (n, (op, want)) in case.steps.iter().enumerate() {
            heard.0.lock().unwrap().clear();
            match op[0].as_str() {
                "start" => {
                    t.playback_started(op[1].parse().unwrap());
                }
                "frame" => {
                    t.frame_changed(op[1].parse().unwrap(), op[2] == "1");
                }
                "scrub" => t.set_scrubbing(op[1] == "1"),
                "press" => t.scrub_pressed(),
                "reload" => {
                    t.reload(case.markers.clone(), false);
                }
                other => panic!("unknown op {other}"),
            }
            let got: Vec<String> = heard.0.lock().unwrap().clone();
            assert_eq!(&got, want, "case {} step {n}: {op:?}", case.id);
            steps += 1;
            sounded += want.len();
        }
    }
    assert!(steps > 5000 && sounded > 500, "golden is too thin: {steps} steps, {sounded} sounds");
}
