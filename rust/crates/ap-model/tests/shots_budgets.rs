//! AP-SHOTS-09, 12: the data-layer interaction budgets of Apex.Shots (PerfBudgets.cs and the gates inside the save
//! groups), plus a check that `rust/budgets.toml` keeps the C# numbers for Chase's perf tier.
//!
//! Timing bounds are asserted in release builds only (`cargo test --release -p ap-model --test shots_budgets`); a debug
//! build runs the same work and checks the answers. The numbers are printed so a run can be compared with the C#
//! budgets. The live variant reads the largest GDT of the install named by `APEX_TEST_BO3`, into memory only.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, reason = "tests")]
#![allow(clippy::disallowed_methods, reason = "a benchmark reads the clock")]
#![allow(clippy::print_stderr, reason = "a benchmark reports its timings")]

mod model_support;

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Instant;

use ap_gdt::splice::splice;
use ap_gdt::stamp::Stamp;
use ap_model::plan::{FileOutcome, FileStatus};
use ap_model::store::AssetStore;
use model_support::*;

/// The C# budget for one frame (`PerfBudgets.Frame`), milliseconds.
const FRAME_MS: f64 = 16.0;

fn median(v: &mut [f64]) -> f64 {
    v.sort_by(f64::total_cmp);
    v[v.len() / 2]
}

/// Plans a save of one edited asset seven times (the live gate's median of 7), splices outside the timing, commits,
/// and returns (median plan ms, commit ms).
fn plan_and_commit_one_edit(store: &mut AssetStore, disk: &Disk, edited: ap_model::record::RecordId) -> (f64, f64) {
    store.set_value(edited, "zz_budget", Some("1"), false, t(0));
    let mut plans = Vec::new();
    let mut plan = None;
    for _ in 0..7 {
        let started = Instant::now();
        let p = store.plan_save(Some(Path::new(ROOT)), &[]);
        plans.push(started.elapsed().as_secs_f64() * 1000.0);
        plan = Some(p);
    }
    let plan = plan.unwrap();
    assert!(plan.problems.is_empty(), "{:?}", plan.problems);
    assert_eq!(plan.files.len(), 1);
    let f = &plan.files[0];
    let original = disk.get(&f.path).unwrap();
    let r = splice(&original, &f.edits, f.is_sidecar(), enc()).expect("splice verifies");
    assert!(r.conflicts.is_empty() && r.problems.is_empty());
    let bytes = r.bytes.clone().unwrap();
    let outcomes =
        [FileOutcome { status: FileStatus::Saved, stamp: Some(Stamp::of(&bytes)), splice: Some(&r), removed: false }];
    let started = Instant::now();
    let commit = store.commit_save(&plan, &outcomes);
    let commit_ms = started.elapsed().as_secs_f64() * 1000.0;
    assert_eq!(commit.saved.len(), 1);
    (median(&mut plans), commit_ms)
}

fn big_gdt(assets: usize) -> String {
    let mut body = String::new();
    for i in 0..assets {
        let name = format!("wpn_synth_{i:06}");
        let props: Vec<(String, String)> =
            (0..40).map(|k| (format!("key{k:02}"), format!("value_{}_{k}", i % 97))).collect();
        let refs: Vec<(&str, &str)> = props.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
        body.push_str(&root(&name, "weapon", &refs));
    }
    gdt(&body)
}

fn report(what: &str, plan_ms: f64, commit_ms: f64, bytes: usize) {
    eprintln!(
        "perf  {what}: {:.1} MB, plan median of 7 {plan_ms:.2} ms + commit {commit_ms:.2} ms (C# budget: under one frame, {FRAME_MS} ms)",
        bytes as f64 / 1_048_576.0
    );
    if !cfg!(debug_assertions) {
        assert!(plan_ms + commit_ms < FRAME_MS, "{what}: plan {plan_ms:.2} + commit {commit_ms:.2} ms");
    }
}

#[test]
fn ap_shots_12_saving_one_edit_in_a_large_gdt_holds_the_thread_under_a_frame() {
    let text = big_gdt(11_000);
    let (mut store, disk, _) = session(&[("source_data/big.gdt", &text)]);
    let edited = id(&store, "wpn_synth_005500");
    let (plan_ms, commit_ms) = plan_and_commit_one_edit(&mut store, &disk, edited);
    report("synthetic GDT", plan_ms, commit_ms, text.len());
    assert!(disk.get(&path_of("source_data/big.gdt")).is_some());
}

fn largest_gdt(install: &Path) -> Option<PathBuf> {
    let mut best: Option<(u64, PathBuf)> = None;
    let mut stack = vec![install.join("source_data")];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else { continue };
        for e in entries.flatten() {
            let path = e.path();
            let Ok(meta) = e.metadata() else { continue };
            if meta.is_dir() {
                stack.push(path);
            } else if path.extension().is_some_and(|x| x.eq_ignore_ascii_case("gdt"))
                && best.as_ref().is_none_or(|b| meta.len() > b.0)
            {
                best = Some((meta.len(), path));
            }
        }
    }
    best.map(|b| b.1)
}

#[test]
fn ap_shots_11_live_saving_one_edit_in_the_installs_largest_gdt_holds_the_thread_under_a_frame() {
    let Ok(install) = std::env::var("APEX_TEST_BO3") else {
        return;
    };
    let Some(path) = largest_gdt(Path::new(&install)) else {
        return;
    };
    let bytes = std::fs::read(&path).unwrap();
    let disk = Disk::default();
    disk.put(&path_of("source_data/largest.gdt"), bytes.clone());
    let mut store = AssetStore::new(Arc::new(disk.clone()), enc());
    store.add_gdts(vec![load_of(&disk, "source_data/largest.gdt")]);
    let edited = store.records().map(|(i, _)| i).next().expect("a record");
    let (plan_ms, commit_ms) = plan_and_commit_one_edit(&mut store, &disk, edited);
    report(&format!("live {}", path.file_name().unwrap().to_string_lossy()), plan_ms, commit_ms, bytes.len());
}

/// The numbers of `Apex.Shots/PerfBudgets.cs`, which `rust/budgets.toml` carries for `chase perf`.
#[test]
fn ap_shots_09_budgets_toml_keeps_the_csharp_budgets() {
    let file = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../budgets.toml");
    let text = std::fs::read_to_string(&file).unwrap();
    let mut section = String::new();
    let mut got = std::collections::HashMap::new();
    for line in text.lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with('#')) {
        if let Some(name) = line.strip_prefix('[').and_then(|l| l.strip_suffix(']')) {
            section = name.to_owned();
        } else if let Some((key, value)) = line.split_once('=') {
            got.insert(format!("{section}.{}", key.trim()), value.trim().to_owned());
        }
    }
    let ms = |key: &str| -> f64 {
        let v = got.get(key).unwrap_or_else(|| panic!("budgets.toml lacks {key}"));
        let rest = v.split("ms =").nth(1).unwrap_or_else(|| panic!("{key} has no ms: {v}"));
        rest.trim().split([',', ' ', '}']).next().unwrap().parse().unwrap()
    };
    assert_eq!(got["defaults.p95_slack"].parse::<f64>().unwrap(), 2.0);
    for (key, want) in [
        ("apex.frame", 16.0),
        ("apex.arrow_step", 16.0),
        ("apex.open_asset", 200.0),
        ("apex.reopen", 50.0),
        ("apex.ui_chunk", 50.0),
        ("apex.startup_first_groups", 1500.0),
        ("apex.startup_first_openable", 2000.0),
    ] {
        assert_eq!(ms(key), want, "{key}");
    }
    assert!(got["apex.open_asset"].contains("target = 100"), "the reported-only open-asset target");
}
