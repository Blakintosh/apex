//! A stand-in for `stocklib.exe serve` for the tests: it speaks the JSON-lines protocol (docs/protocol.md of the helper)
//! from a script, `fake.json` in its working folder (the library starts the helper in the exe's folder).
//!
//! The script (all keys optional):
//!
//! ```text
//! { "ready": false,                 // never say ready
//!   "ready_delay_ms": 0, "version": "fake-1",
//!   "stray": ["not json"],          // lines written before ready that are not protocol
//!   "stderr": "text\n",             // written to the error pipe at start
//!   "exit_at_start": true,          // write the stderr text and exit(1) before saying ready
//!   "ignore_shutdown": true,        // a helper that does not exit when asked to
//!   "log": "requests.log",          // every request line received is appended here
//!   "methods": { "<name>": { "result": {...} | "error": {...}, "delay_ms": 0,
//!                            "events": [ {...} ], "event_delay_ms": 0,
//!                            "result_by": { "param": "project", "values": { "<v>": {...} } },  // result per param value
//!                            "pad": 0,            // bytes of padding added to the result
//!                            "write_out": true,   // write the file the request's `out` names: a short wav for
//!                                                  // "format": "wav", else a few bytes standing in for the bank's flac
//!                            "die": "message" } } }  // write the message to stderr and exit(3) on receipt
//! ```
//!
//! `cancel` and `shutdown` behave as in the real protocol: a request that has not answered when its cancel arrives
//! answers `cancelled`, except the writing methods; `shutdown` answers, waits for the requests in flight and exits, as
//! does closing the input. The command line it was started with is written to `args.txt`.

use std::collections::HashSet;
use std::fs::OpenOptions;
use std::io::{BufRead, Write};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::{Value, json};

const WRITING: [&str; 3] = ["extract", "undo", "sound_export"];

struct Shared {
    script: Value,
    out: Mutex<std::io::Stdout>,
    cancelled: Mutex<HashSet<u64>>,
}

impl Shared {
    fn send(&self, message: &Value) {
        let Ok(mut out) = self.out.lock() else { return };
        let _ = writeln!(out, "{message}");
        let _ = out.flush();
    }
}

/// Waits `ms` milliseconds. The fake is a test fixture that stands in for a slow helper: sleeping is its job.
#[allow(clippy::disallowed_methods)]
fn pause(ms: u64) {
    if ms > 0 {
        std::thread::sleep(Duration::from_millis(ms));
    }
}

/// Half a second of 16-bit mono silence at 44.1 kHz.
fn silent_wav() -> Vec<u8> {
    let data = 44_100_u32;
    let mut out = Vec::new();
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&(36 + data).to_le_bytes());
    out.extend_from_slice(b"WAVEfmt ");
    out.extend_from_slice(&16_u32.to_le_bytes());
    out.extend_from_slice(&1_u16.to_le_bytes());
    out.extend_from_slice(&1_u16.to_le_bytes());
    out.extend_from_slice(&44_100_u32.to_le_bytes());
    out.extend_from_slice(&88_200_u32.to_le_bytes());
    out.extend_from_slice(&2_u16.to_le_bytes());
    out.extend_from_slice(&16_u16.to_le_bytes());
    out.extend_from_slice(b"data");
    out.extend_from_slice(&data.to_le_bytes());
    out.resize(44 + data as usize, 0);
    out
}

fn number(v: &Value, key: &str) -> u64 {
    v.get(key).and_then(Value::as_u64).unwrap_or(0)
}

fn main() {
    let script: Value = std::fs::read("fake.json").ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or(Value::Null);
    let shared = Arc::new(Shared { script, out: Mutex::new(std::io::stdout()), cancelled: Mutex::new(HashSet::new()) });
    let args: Vec<String> = std::env::args().skip(1).collect();
    let _ = std::fs::write("args.txt", args.join("
"));
    if let Some(text) = shared.script.get("stderr").and_then(Value::as_str) {
        let _ = std::io::stderr().write_all(text.as_bytes());
    }
    if shared.script.get("exit_at_start") == Some(&Value::Bool(true)) {
        std::process::exit(1);
    }
    for line in shared.script.get("stray").and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_str) {
        if let Ok(mut out) = shared.out.lock() {
            let _ = writeln!(out, "{line}");
        }
    }
    pause(number(&shared.script, "ready_delay_ms"));
    if shared.script.get("ready") != Some(&Value::Bool(false)) {
        let version = shared.script.get("version").and_then(Value::as_str).unwrap_or("fake-1");
        shared.send(&json!({ "event": "ready", "version": version, "protocol": 1 }));
    }
    let stdin = std::io::stdin();
    let mut workers = Vec::new();
    for line in stdin.lock().lines() {
        let Ok(line) = line else { break };
        if line.trim().is_empty() {
            continue;
        }
        if let Some(path) = shared.script.get("log").and_then(Value::as_str)
            && let Ok(mut file) = OpenOptions::new().create(true).append(true).open(path)
        {
            let _ = writeln!(file, "{line}");
        }
        let Ok(request) = serde_json::from_str::<Value>(&line) else { continue };
        if request.get("method").and_then(Value::as_str) == Some("shutdown") {
            shared.send(&json!({ "id": request.get("id"), "result": null }));
            if shared.script.get("ignore_shutdown") == Some(&Value::Bool(true)) {
                continue;
            }
            break;
        }
        let worker = Arc::clone(&shared);
        workers.push(std::thread::spawn(move || answer(&worker, &request)));
    }
    // Input closed or shutdown asked: a request in flight (a clone mid-write) finishes first.
    if shared.script.get("ignore_shutdown") != Some(&Value::Bool(true)) {
        for worker in workers {
            let _ = worker.join();
        }
        return;
    }
    // A helper that ignores shutdown also ignores a closed input and keeps running until it is killed.
    loop {
        std::thread::park();
    }
}

fn answer(shared: &Shared, request: &Value) {
    let id = request.get("id").cloned().unwrap_or(Value::Null);
    let method = request.get("method").and_then(Value::as_str).unwrap_or("");
    if method == "cancel" {
        let target = request.get("params").and_then(|p| p.get("id")).and_then(Value::as_u64).unwrap_or(0);
        if let Ok(mut set) = shared.cancelled.lock() {
            set.insert(target);
        }
        shared.send(&json!({ "id": id, "result": { "cancelled": true } }));
        return;
    }
    let Some(spec) = shared.script.get("methods").and_then(|m| m.get(method)) else {
        shared.send(&json!({ "id": id, "error": { "message": format!("unknown method: {method}") } }));
        return;
    };
    if let Some(message) = spec.get("die").and_then(Value::as_str) {
        let _ = writeln!(std::io::stderr(), "{message}");
        std::process::exit(3);
    }
    let own = id.as_u64().unwrap_or(0);
    for event in spec.get("events").and_then(Value::as_array).into_iter().flatten() {
        let mut event = event.clone();
        if let Some(object) = event.as_object_mut() {
            object.insert("id".to_owned(), id.clone());
        }
        shared.send(&event);
        pause(number(spec, "event_delay_ms"));
    }
    pause(number(spec, "delay_ms"));
    let was_cancelled = shared.cancelled.lock().is_ok_and(|set| set.contains(&own));
    if was_cancelled && !WRITING.contains(&method) {
        shared.send(&json!({ "id": id, "error": { "message": "cancelled", "code": "cancelled" } }));
        return;
    }
    if let Some(error) = spec.get("error") {
        shared.send(&json!({ "id": id, "error": error }));
        return;
    }
    let mut result = spec.get("result").cloned().unwrap_or(Value::Null);
    if let Some(by) = spec.get("result_by")
        && let Some(param) = by.get("param").and_then(Value::as_str)
        && let Some(value) = request.get("params").and_then(|p| p.get(param)).and_then(Value::as_str)
        && let Some(chosen) = by.get("values").and_then(|v| v.get(value))
    {
        result = chosen.clone();
    }
    if spec.get("write_out") == Some(&Value::Bool(true))
        && let Some(out) = request.get("params").and_then(|p| p.get("out")).and_then(Value::as_str)
    {
        let wav = request.get("params").and_then(|p| p.get("format")).and_then(Value::as_str) == Some("wav");
        let _ = std::fs::write(out, if wav { silent_wav() } else { b"fLaC-fake-bank-stream".to_vec() });
    }
    let pad = usize::try_from(number(spec, "pad")).unwrap_or(0);
    if pad > 0
        && let Some(object) = result.as_object_mut()
    {
        object.insert("pad".to_owned(), Value::String("x".repeat(pad)));
    }
    shared.send(&json!({ "id": id, "result": result }));
}
