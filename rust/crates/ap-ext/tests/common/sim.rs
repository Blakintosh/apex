//! The recoil and module image dumps.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, reason = "test helpers")]

use std::path::{Path, PathBuf};

use ap_ext::sim::api::{Frame, Parts};
use ap_ext::sim::driver::RecoilDriver;
use ap_ext::sim::readout;
use ap_ext::sim::spray::SprayTrace;
use ap_ext::sim::{Simulation, WindowsDlls};

use super::{b, esc_opt, f, lines_of};

// ── Recoil ──────────────────────────────────────────────────────────────

/// The C# check's scripted simulation, by kind.
pub struct Scripted {
    pub kind: String,
    pub v: f32,
    pub counter: f32,
    pub steps: std::rc::Rc<std::cell::RefCell<Vec<(f32, f32, u32)>>>,
    pub resets: std::rc::Rc<std::cell::Cell<u32>>,
}

impl Scripted {
    pub fn new(kind: &str) -> Self {
        Scripted { kind: kind.to_owned(), v: 0.0, counter: 0.0, steps: Default::default(), resets: Default::default() }
    }
}

pub fn view(pitch: f32, yaw: f32, parts: Parts) -> Frame {
    Frame { ok: true, supported: parts, view_angles: [pitch, yaw, 0.0], ..Frame::default() }
}

impl Simulation for Scripted {
    fn extension_id(&self) -> &str {
        "scripted"
    }

    fn is_alive(&self) -> bool {
        true
    }

    fn reset(&mut self) {
        self.v = 0.0;
        self.counter = 0.0;
        self.resets.set(self.resets.get() + 1);
    }

    fn step(&mut self, dt: f32, ads: f32, shots: u32) -> Frame {
        self.steps.borrow_mut().push((dt, ads, shots));
        match self.kind.as_str() {
            "fail" => Frame::failed("no"),
            "counter" => {
                self.counter += 1.0;
                view(self.counter, 0.0, Parts::ALL)
            }
            "adsdrift" => {
                self.v = (self.v + shots as f32) * (-dt * 25.0).exp();
                view(-self.v, self.v * ads * 0.5, Parts::ALL)
            }
            _ => {
                self.v = (self.v + shots as f32) * (-dt * 25.0).exp();
                view(-self.v, 0.0, Parts::ALL)
            }
        }
    }
}

pub fn trace_line(t: &SprayTrace) -> String {
    let r = readout::Readout::of(t);
    let v = |p: [f32; 2]| format!("{}:{}", f(p[0]), f(p[1]));
    let dots = if t.dot_count() > 0 { format!("{},{}", v(t.dot(0)), v(t.dot(t.dot_count() - 1))) } else { "-".into() };
    let trail = if t.trail_count() > 0 {
        format!("{},{}", v(t.trail_point(0)), v(t.trail_point(t.trail_count() - 1)))
    } else {
        "-".into()
    };
    format!(
        "{} {} {} {} {} {} {} {} {} {} {} {dots} {trail} {}\u{1f}{}\u{1f}{}",
        b(t.has_burst()),
        t.shots(),
        b(t.view_supported()),
        f(t.climb()),
        f(t.drift()),
        t.settle_ms().map_or_else(|| "-".to_owned(), f),
        b(t.does_not_return()),
        v(t.current()),
        t.dot_count(),
        t.trail_count(),
        t.version(),
        r.climb,
        r.drift,
        r.settle
    )
}

fn fl(s: &str) -> f32 {
    s.parse().unwrap()
}

#[allow(clippy::too_many_lines, reason = "one script interpreter, as the oracle has it")]
pub fn recoil_dump() -> String {
    let mut out = String::new();
    let mut d = RecoilDriver::new();
    let mut t = SprayTrace::new();
    let step = |d: &mut RecoilDriver, t: &mut SprayTrace, out: &mut String, seconds: f32| {
        let (needs, sent) = d.step(seconds);
        if let Some(s) = &sent {
            t.add(s.dt, s.shots, &s.frame);
        }
        if !needs {
            t.rest();
        }
        let sent = sent.map_or_else(
            || "-".to_owned(),
            |s| {
                format!(
                    "{} {} {} {} {} {}",
                    f(s.dt),
                    f(s.ads),
                    s.shots,
                    b(s.frame.ok),
                    f(s.frame.view_angles[0]),
                    f(s.frame.view_angles[1])
                )
            },
        );
        out.push_str(&format!(
            "D {} {sent} {} {} {} | {}\n",
            b(needs),
            d.rounds(),
            f(d.ads()),
            b(d.is_trigger_held()),
            trace_line(t)
        ));
    };
    for raw in lines_of("recoil.txt") {
        let w: Vec<&str> = raw.split(' ').collect();
        let times: usize = match w.last() {
            Some(x) if w.len() > 1 && x.starts_with('x') => x[1..].parse().unwrap(),
            _ => 1,
        };
        match w[0] {
            "scenario" => {
                out.push_str(&format!("#{raw}\n"));
                d = RecoilDriver::new();
                t = SprayTrace::new();
                if w[2] != "none" {
                    d.set_simulation(Some(Box::new(Scripted::new(w[2]))));
                }
            }
            "spray" => {
                out.push_str(&format!("#{raw}\n"));
                t = SprayTrace::new();
            }
            "fire" => d.fire_time = fl(w[1]),
            "adsin" => d.ads_in_time = fl(w[1]),
            "adsout" => d.ads_out_time = fl(w[1]),
            "press" => d.press_trigger(),
            "release" => d.release_trigger(),
            "aim" => d.set_aim_down_sights(w[1] == "1"),
            "reset" => {
                d.reset();
                out.push_str(&format!("reset {}\n", b(d.needs_frames())));
            }
            "step" => {
                for _ in 0..times {
                    step(&mut d, &mut t, &mut out, fl(w[1]));
                }
            }
            "run" => {
                let mut i = 0;
                while i < 64 * 60 && d.needs_frames() {
                    step(&mut d, &mut t, &mut out, fl(w[1]));
                    i += 1;
                }
            }
            "add" => {
                for _ in 0..times {
                    let parts = if w.len() > 5 && w[5] == "gun" { Parts::GUN_ANGLES } else { Parts::ALL };
                    t.add(fl(w[1]), w[2].parse().unwrap(), &view(fl(w[3]), fl(w[4]), parts));
                    out.push_str(&format!("A | {}\n", trace_line(&t)));
                }
            }
            "rest" => {
                t.rest();
                out.push_str(&format!("rest | {}\n", trace_line(&t)));
            }
            "clear" => {
                t.clear();
                out.push_str(&format!("clear | {}\n", trace_line(&t)));
            }
            "fail" => {
                t.add(0.01, 1, &Frame::failed("no"));
                out.push_str(&format!("fail | {}\n", trace_line(&t)));
            }
            "random" => {
                let mut x: u32 = w[1].parse().unwrap();
                let count: usize = w[2].parse().unwrap();
                let mut next = || {
                    x = x.wrapping_mul(1_103_515_245).wrapping_add(12_345);
                    x >> 16
                };
                let dts = [1.0f32 / 60.0, 1.0 / 64.0, 0.004, 0.1];
                for i in 0..count {
                    let dt = dts[(next() % 4) as usize];
                    let r = next();
                    let shots = if r % 9 == 0 { 1 + (r >> 4) % 2 } else { 0 };
                    let pitch = -(((next() % 4000) as f32) / 1000.0);
                    let yaw = ((next() % 2001) as i32 - 1000) as f32 / 1000.0;
                    t.add(dt, shots, &view(pitch, yaw, Parts::ALL));
                    if i % 500 == 499 {
                        t.rest();
                    }
                    if i % 97 == 0 || i == count - 1 {
                        out.push_str(&format!("R {i} | {}\n", trace_line(&t)));
                    }
                }
            }
            _ => {}
        }
    }
    for v in [0.0f32, 3.24, 3.25, 3.35, -1.0, 0.05, 0.15, 2.5, 1e6] {
        out.push_str(&format!(
            "deg {} {} {} {} {}\n",
            f(v),
            readout::degrees(v),
            readout::drift_of(v),
            readout::drift_of(-v),
            readout::milliseconds(v * 100.0)
        ));
    }
    out
}

// ── Module images ───────────────────────────────────────────────────────

pub fn built() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../Apex.Shots/Fixtures/simulator/built")
}

pub fn image_dump() -> String {
    let w = WindowsDlls::of_this_computer();
    let mut out = String::new();
    let mut files: Vec<PathBuf> = std::fs::read_dir(built())
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| p.extension().is_some_and(|e| e == "dll"))
        .collect();
    files.sort_by_key(|p| p.file_name().unwrap().to_string_lossy().into_owned());
    for p in files {
        let bytes = std::fs::read(&p).unwrap();
        let name = p.file_name().unwrap().to_string_lossy().into_owned();
        let imports = ap_ext::sim::image::imports(&bytes).map(|i| i.join("\u{1f}"));
        out.push_str(&format!(
            "I\t{name}\t{}\t{}\n",
            esc_opt(w.problem(&bytes).as_deref()),
            esc_opt(imports.as_deref())
        ));
        for cut in [0x40, 0x80, 0x100, 0x180, 0x200, 0x300, 0x400, bytes.len() / 2, bytes.len() - 1] {
            if cut < bytes.len() {
                out.push_str(&format!("cut\t{name}\t{cut}\t{}\n", esc_opt(w.problem(&bytes[..cut]).as_deref())));
            }
        }
        for k in 0..64u64 {
            let mut copy = bytes.clone();
            let at = ((k * 7919 + 13) % copy.len() as u64) as usize;
            copy[at] ^= 0xFF;
            out.push_str(&format!("flip\t{name}\t{at}\t{}\n", esc_opt(w.problem(&copy).as_deref())));
        }
    }
    out
}
