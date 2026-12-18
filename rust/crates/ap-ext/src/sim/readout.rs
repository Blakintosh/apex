//! The recoil preview's words (C# `WeaponPreviewViewModel`'s pure half, AP-PREV-65, 68, 69): the readout under Fire,
//! the note for parts a module left out, and Fire's tooltip.

use super::api::{Frame, Parts};
use super::spray::SprayTrace;

/// What a measurement shows before there is one.
pub const NO_VALUE: &str = "—";

/// Said in the readout's place when the module doesn't compute view angles.
pub const NO_VIEW_KICK: &str = "The module doesn't simulate view kick for this weapon, so there's nothing to measure.";

/// `x` rounded to a whole number, halves to even (`MathF.Round`).
fn round_even(x: f32) -> i64 {
    // The readout's values are degrees and milliseconds: far inside i64.
    x.round_ties_even() as i64
}

fn tenths(t: i64) -> String {
    format!("{:.1}", t as f64 / 10.0)
}

/// "3.2°", to a tenth; never below 0.
pub fn degrees(degrees: f32) -> String {
    format!("{}°", tenths(round_even(degrees.max(0.0) * 10.0)))
}

/// "0.8° left" (positive yaw), "0.8° right", or "0.0°".
pub fn drift_of(yaw: f32) -> String {
    let t = round_even(yaw.abs() * 10.0);
    if t == 0 {
        return degrees(0.0);
    }
    format!("{}° {}", tenths(t), if yaw > 0.0 { "left" } else { "right" })
}

/// "50 ms".
pub fn milliseconds(ms: f32) -> String {
    format!("{} ms", round_even(ms))
}

/// The readout under Fire, for the last burst.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Readout {
    pub climb: String,
    pub drift: String,
    pub settle: String,
    pub shots: String,
    /// In the measurements' place when the module doesn't compute view angles.
    pub measure_note: Option<&'static str>,
}

impl Readout {
    pub fn of(trace: &SprayTrace) -> Readout {
        let measure_note = (!trace.view_supported()).then_some(NO_VIEW_KICK);
        let shots = trace.shots().to_string();
        if !trace.has_burst() || !trace.view_supported() {
            return Readout {
                climb: NO_VALUE.into(),
                drift: NO_VALUE.into(),
                settle: NO_VALUE.into(),
                shots,
                measure_note,
            };
        }
        let settle = match trace.settle_ms() {
            Some(ms) => milliseconds(ms),
            None if trace.does_not_return() => "doesn't return".to_owned(),
            None => NO_VALUE.to_owned(),
        };
        Readout { climb: degrees(trace.climb()), drift: drift_of(trace.drift()), settle, shots, measure_note }
    }
}

/// What to say beside the preview about a step: the module's note as it wrote it, else the parts it left out; `None`
/// for a step that computed everything (or none yet).
pub fn note_of(frame: &Frame) -> Option<String> {
    if !frame.note.is_empty() {
        return Some(frame.note.clone());
    }
    if !frame.ok || frame.supported == Parts::ALL {
        return None;
    }
    let missing = frame.supported.missing();
    let names: Vec<&str> = [
        (Parts::VIEW_ANGLES, "view angles"),
        (Parts::VIEW_ORIGIN, "view origin"),
        (Parts::GUN_ANGLES, "gun angles"),
        (Parts::GUN_ORIGIN, "gun origin"),
    ]
    .into_iter()
    .filter(|(p, _)| missing.contains(*p))
    .map(|(_, n)| n)
    .collect();
    Some(format!("Not simulated: {}.", names.join(", ")))
}

/// The frame as the viewport draws it: a part the module didn't compute is not drawn, whatever it holds.
pub fn kick_of(frame: &Frame) -> Frame {
    let part = |p: Parts, v: [f32; 3]| if frame.supported.contains(p) { v } else { [0.0; 3] };
    Frame {
        ok: frame.ok,
        supported: frame.supported,
        view_angles: part(Parts::VIEW_ANGLES, frame.view_angles),
        view_origin: part(Parts::VIEW_ORIGIN, frame.view_origin),
        gun_angles: part(Parts::GUN_ANGLES, frame.gun_angles),
        gun_origin: part(Parts::GUN_ORIGIN, frame.gun_origin),
        note: String::new(),
    }
}

/// Fire's tooltip (AP-PREV-69); `command_tip` is the Fire command's own tip from the catalogue.
pub fn fire_tip(command_tip: &str, can_fire: bool, fire_time: f32) -> String {
    if !can_fire {
        return "Nothing to fire: the preview module isn't simulating this weapon".to_owned();
    }
    let ms = (f64::from(fire_time * 1000.0)).round();
    format!("{command_tip}: hold to fire at the weapon's fire time ({ms} ms a round), tap for one")
}

/// The module line's state while the question is open (AP-PREV-68).
pub fn waiting_for_answer(extension_id: &str) -> String {
    format!("Waiting for your answer about {extension_id}'s preview module.")
}

/// The module line when the module is loaded but isn't simulating this weapon and gave no message.
pub fn not_simulating(extension_id: &str) -> String {
    format!("The {extension_id} preview module isn't simulating this weapon.")
}
