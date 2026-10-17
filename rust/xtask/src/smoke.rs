//! `cargo xtask smoke`: Chase over the release build (AP-SHOTS-75, `smoke.ps1`'s checks). It builds Apex in release
//! with the probe, runs `scenarios/smoke/smoke.chase` on the scratch fixture copy of `APEX_TEST_BO3` (window up, "Loaded
//! N GDTs", an AN-94 xanim opens, the transport plays it), checks the run's crash-log folder is empty, and prints
//! `SMOKE PASSED` or `N SMOKE CHECK(S) FAILED`. Nothing is written outside the target folder.

use std::path::Path;
use std::process::Command;

use anyhow::{Context, Result, bail};

use crate::{has_flag, rust_root, target_dir};

pub fn run(args: &[String]) -> Result<bool> {
    let bo3 = std::env::var("APEX_TEST_BO3").context("set APEX_TEST_BO3 to the Black Ops III folder the fixture copies from")?;
    if !Path::new(&bo3).join("deffiles").is_dir() {
        bail!("APEX_TEST_BO3 ({bo3}) has no deffiles folder");
    }
    let rust = rust_root();
    let target = target_dir(args);
    if !has_flag(args, "--skip-build") {
        let status = Command::new("cargo")
            .args(["build", "--release", "-p", "apex", "-p", "chase", "--features", "apex/chase"])
            .current_dir(&rust)
            .env("CARGO_TARGET_DIR", &target)
            .status()
            .context("running cargo")?;
        if !status.success() {
            bail!("the release build failed ({status})");
        }
    }
    let chase = target.join("release").join("chase.exe");
    if !chase.is_file() {
        bail!("no {} (build without --skip-build)", chase.display());
    }

    let mut failed = 0;
    let output = Command::new(&chase)
        .args(["check", "smoke.chase"])
        .current_dir(rust.join("scenarios/smoke"))
        .env("CARGO_TARGET_DIR", &target)
        .output()
        .context("running chase")?;
    let text = format!("{}{}", String::from_utf8_lossy(&output.stdout), String::from_utf8_lossy(&output.stderr));
    for line in text.lines().filter(|l| !l.trim().is_empty()) {
        println!("{line}");
    }
    step("window shown, install loaded, asset tab open, anim transport up (smoke.chase)", output.status.success(), &mut failed);

    // The scenario's app wrote its logs here (APEX_LOG_DIR in the smoke chase.toml).
    let logs = target.join("chase-data").join("logs");
    let crashes: Vec<String> = std::fs::read_dir(&logs)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|n| n.starts_with("crash-"))
        .collect();
    for c in &crashes {
        println!("crash log: {}", logs.join(c).display());
    }
    step("no crash logs", crashes.is_empty(), &mut failed);

    if failed == 0 {
        println!("SMOKE PASSED");
    } else {
        println!("{failed} SMOKE CHECK(S) FAILED");
    }
    Ok(failed == 0)
}

fn step(label: &str, ok: bool, failed: &mut u32) {
    println!("{}  {label}", if ok { "PASS" } else { "FAIL" });
    if !ok {
        *failed += 1;
    }
}
