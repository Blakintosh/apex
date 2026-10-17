//! The notetrack audio's silencing, random pick and undecodable reporting end to end over a fake device (AP-SND-03,
//! AP-SND-04, AP-SND-10). No real device is opened.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::collections::HashSet;
use std::path::Path;
use std::sync::mpsc;

use ap_audio::device::fake::FakeDevice;
use ap_audio::{
    Chooser, NotetrackAudio, NotetrackMarker, NotetrackSource, NotetrackTimeline, SeededChooser, SoundOutput, SoundState,
    SoundVariant,
};

fn write_wav(path: &Path, samples: &[i16]) {
    let spec = hound::WavSpec { channels: 1, sample_rate: 44_100, bits_per_sample: 16, sample_format: hound::SampleFormat::Int };
    let mut w = hound::WavWriter::create(path, spec).unwrap();
    for s in samples {
        w.write_sample(*s).unwrap();
    }
    w.finalize().unwrap();
}

fn sound(frame: i32, variants: Vec<SoundVariant>) -> NotetrackMarker {
    let mut m = NotetrackMarker::new(frame, "Sound note 0", NotetrackSource::Gdt);
    m.sound_state = SoundState::Playable;
    m.variants = variants;
    m
}

fn variant(path: &Path, min: f32, max: f32) -> SoundVariant {
    SoundVariant { path: path.to_path_buf(), volume_min: min, volume_max: max }
}

fn loud(device: &FakeDevice) -> bool {
    device.render(256).is_some_and(|b| b.iter().any(|s| s.abs() > 1e-4))
}

#[test]
fn ap_snd_03_pause_a_new_clip_and_closing_silence_every_sound() {
    let dir = tempfile::tempdir().unwrap();
    let wav = dir.path().join("a.wav");
    write_wav(&wav, &[12_000; 40_000]);
    for how in ["pause", "new clip", "clear", "drop"] {
        let device = FakeDevice::new();
        let output = SoundOutput::with_device(device.clone());
        let mut t = NotetrackTimeline::new(Box::new(output.handle()), Box::new(SeededChooser::new(1)));
        t.load(vec![sound(0, vec![variant(&wav, 1.0, 1.0)])], 10, true, 5.0);
        t.frame_changed(0.0, false);
        output.flush();
        assert!(loud(&device), "{how}: the sound is playing first");
        match how {
            "pause" => t.silence(),
            "new clip" => {
                t.load(Vec::new(), 10, true, 0.0);
            }
            "clear" => t.clear(),
            _ => drop(t),
        }
        output.flush();
        assert!(!loud(&device), "{how} silences it");
    }
}

#[test]
fn ap_snd_04_each_play_picks_a_variant_at_random_and_a_volume_between_min_and_max() {
    let a = Path::new("a.wav");
    let b = Path::new("b.wav");
    let c = Path::new("c.wav");
    let mut seen = HashSet::new();
    let mut volumes = Vec::new();
    let mut t = NotetrackTimeline::new(Box::new(Quiet), Box::new(SeededChooser::new(42)));
    t.load(vec![sound(1, vec![variant(a, 0.25, 0.75), variant(b, 0.25, 0.75), variant(c, 0.25, 0.75)])], 10, true, 0.0);
    for _ in 0..200 {
        t.frame_changed(0.0, false);
        for s in t.frame_changed(1.0, false) {
            seen.insert(s.variant.path.clone());
            volumes.push(s.volume);
        }
    }
    assert_eq!(seen.len(), 3, "every variant gets picked");
    assert!(volumes.iter().all(|v| (0.25..0.75).contains(v)));
    let mean = volumes.iter().sum::<f32>() / volumes.len() as f32;
    assert!((mean - 0.5).abs() < 0.05, "uniform: mean {mean}");
    assert!(volumes.iter().any(|v| *v < 0.4) && volumes.iter().any(|v| *v > 0.6));
}

#[test]
fn ap_snd_04_two_panes_do_not_pick_the_same_sequence() {
    let mut x = SeededChooser::from_entropy();
    let mut y = SeededChooser::from_entropy();
    let xs: Vec<usize> = (0..16).map(|_| x.below(1000)).collect();
    let ys: Vec<usize> = (0..16).map(|_| y.below(1000)).collect();
    assert_ne!(xs, ys);
}

#[test]
fn ap_snd_10_the_outputs_report_turns_a_marker_undecodable() {
    let dir = tempfile::tempdir().unwrap();
    let bad = dir.path().join("bad.wav");
    std::fs::write(&bad, b"not a wav").unwrap();
    let good = dir.path().join("good.wav");
    write_wav(&good, &[8192; 100]);
    let output = SoundOutput::with_device(FakeDevice::new());
    let handle = output.handle();
    let (tx, rx) = mpsc::channel::<std::path::PathBuf>();
    let tx = std::sync::Mutex::new(tx);
    handle.on_undecodable(move |p| {
        tx.lock().unwrap().send(p.to_path_buf()).ok();
    });
    let mut t = NotetrackTimeline::new(Box::new(handle), Box::new(SeededChooser::new(3)));
    t.load(vec![sound(1, vec![variant(&bad, 1.0, 1.0)]), sound(2, vec![variant(&bad, 1.0, 1.0), variant(&good, 1.0, 1.0)])], 10, true, 0.0);
    t.frame_changed(0.0, false);
    t.frame_changed(1.0, false);
    output.flush();
    // What the preview pane does with each report.
    while let Ok(path) = rx.try_recv() {
        t.mark_undecodable(&path);
    }
    let m = t.markers();
    assert_eq!(m[0].sound_state, SoundState::Undecodable, "left with no variant: silent");
    assert!(m[0].variants.is_empty());
    assert_eq!(m[1].sound_state, SoundState::Playable, "one variant left: still plays");
    assert_eq!(m[1].variants.len(), 1);
    assert_eq!(m[1].variants[0].path, good);
    // A marker built later (a reload) that would use the file is flagged at once.
    t.reload(vec![sound(1, vec![variant(&bad, 1.0, 1.0)])], true);
    assert_eq!(t.markers()[0].sound_state, SoundState::Undecodable);
}

struct Quiet;

impl NotetrackAudio for Quiet {
    fn play(&self, _: &Path, _: f32) {}
    fn stop_all(&self) {}
}
