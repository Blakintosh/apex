//! The host against the real fixture modules (`Apex.Shots/Fixtures/simulator/built`, built from `sim_fixture.c` and
//! `apex_sim.h`): Apex.Shots' SimulatorChecks and SimulatorHardeningChecks, the parts below the app. Every module is a
//! copy in a temp folder, so tests running side by side never share one.

#![allow(
    clippy::panic,
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "test helpers: a failed unwrap is a failed test"
)]

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::process::Command;

use sha2::{Digest, Sha256};

use super::*;
use crate::ffi;
use crate::loader::{self, FILE_NAME};
use crate::manifest::{Diagnostic, Manifest, Problem};

const SIM_ID: &str = "sim-fixture";

fn built() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../Apex.Shots/Fixtures/simulator/built")
}

fn sim_manifest(module: &str, simulator: Option<&str>) -> String {
    let simulator =
        simulator.map_or_else(|| format!("{{ \"module\": \"{}\" }}", module.replace('\\', "\\\\")), str::to_owned);
    format!(
        r#"{{ "apexSchema": 1, "id": "{SIM_ID}", "version": "1.0", "targets": ["weapon"], "enabledBy": "fxEnabled",
          "simulator": {simulator},
          "sections": [ {{ "title": "Fixture",
            "fields": [ {{ "key": "fxEnabled", "kind": "toggle", "default": 0 }}, {{ "key": "fxGain", "kind": "number", "default": 1 }},
                        {{ "key": "fxMode", "kind": "text" }}, {{ "key": "fxNote", "kind": "text" }} ],
            "records": [ {{ "key": "fxRow#", "columns": [ {{ "name": "a", "kind": "number" }} ] }} ] }} ] }}"#
    )
}

/// An extensions folder holding the fixture extension with `dll` as its module (at `module`).
struct Ext {
    _dir: tempfile::TempDir,
    folder: PathBuf,
}

fn ext_with(dll: &str, module: &str, manifest: Option<String>) -> Ext {
    let dir = tempfile::tempdir().unwrap();
    let folder = dir.path().join(SIM_ID);
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(folder.join(FILE_NAME), manifest.unwrap_or_else(|| sim_manifest(module, None))).unwrap();
    let target = folder.join(module.replace('/', "\\"));
    std::fs::create_dir_all(target.parent().unwrap()).unwrap();
    std::fs::copy(built().join(dll), &target).unwrap();
    Ext { _dir: dir, folder }
}

fn ext(dll: &str) -> Ext {
    ext_with(dll, "sim-fixture.dll", None)
}

fn read(folder: &Path) -> (Option<Manifest>, Vec<Diagnostic>) {
    let mut d = Vec::new();
    (loader::read(&folder.join(FILE_NAME), &mut d), d)
}

fn manifest(e: &Ext) -> Manifest {
    read(&e.folder).0.unwrap()
}

fn host(store: Option<PathBuf>) -> SimulatorHost {
    SimulatorHost::new(ConsentStore::new(store), None)
}

/// Answers from a script, recording what it was asked.
struct Scripted {
    answers: VecDeque<Option<bool>>,
    asked: Vec<ConsentRequest>,
}

impl Scripted {
    fn new(answers: &[Option<bool>]) -> Self {
        Scripted { answers: answers.iter().copied().collect(), asked: Vec::new() }
    }

    fn ask(&mut self) -> impl FnMut(&ConsentRequest) -> Option<bool> + '_ {
        |r| {
            self.asked.push(r.clone());
            self.answers.pop_front().unwrap_or(Some(false))
        }
    }
}

fn yes() -> impl FnMut(&ConsentRequest) -> Option<bool> {
    |_| Some(true)
}

fn values(pairs: &[(&str, &str)]) -> Vec<(String, String)> {
    pairs.iter().map(|(k, v)| ((*k).to_owned(), (*v).to_owned())).collect()
}

fn request(m: &Manifest, pairs: &[(&str, &str)]) -> SimulatorRequest {
    SimulatorRequest { extension: std::sync::Arc::new(m.clone()), values: values(pairs) }
}

fn sha_of(path: &Path) -> String {
    Sha256::digest(std::fs::read(path).unwrap()).iter().map(|b| format!("{b:02x}")).collect()
}

fn junction(link: &Path, target: &Path, replace: bool) {
    let mut cmd = String::new();
    if replace {
        cmd.push_str(&format!("rmdir \"{}\" && ", link.display()));
    }
    cmd.push_str(&format!("mklink /J \"{}\" \"{}\"", link.display(), target.display()));
    use std::os::windows::process::CommandExt;
    // cmd parses its own command line: hand it over as written, not with Rust's argument quoting.
    let status = Command::new("cmd.exe").raw_arg(format!("/c {cmd}")).output().unwrap();
    assert!(status.status.success(), "mklink: {}", String::from_utf8_lossy(&status.stderr));
}

fn said(h: &mut SimulatorHost) -> Vec<String> {
    h.take_reports().into_iter().map(|(d, _)| d.to_string()).collect()
}

mod answers;
mod contract;
