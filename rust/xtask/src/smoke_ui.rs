//! `cargo xtask smoke-ui` (tier 2): the Chase smoke scenarios in `scenarios/smoke/` (every `.chase` there except
//! `smoke.chase`, which is the release smoke), one per area, on a debug build with the probe. One build, one
//! `chase check` over all of them (each gets a fresh app on a fresh copy of the one fixture template), one PASS or
//! FAIL line each. The release smoke is `cargo xtask smoke`.

use std::path::Path;
use std::process::Command;

use anyhow::{Context, Result, bail};

use crate::{fmt_dur, has_flag, log_dir, read_log, run_to_log, rust_root, target_dir};

pub fn run(args: &[String]) -> Result<bool> {
    let bo3 = std::env::var("APEX_TEST_BO3").context("set APEX_TEST_BO3 to the Black Ops III folder the fixture copies from")?;
    if !Path::new(&bo3).join("deffiles").is_dir() {
        bail!("APEX_TEST_BO3 ({bo3}) has no deffiles folder");
    }
    let rust = rust_root();
    let target = target_dir(args);
    let started = std::time::Instant::now();
    if !has_flag(args, "--skip-build") {
        let status = Command::new("cargo")
            .args(["build", "-q", "-p", "apex", "-p", "chase", "--features", "apex/chase"])
            .current_dir(&rust)
            .env("CARGO_TARGET_DIR", &target)
            .status()
            .context("running cargo")?;
        if !status.success() {
            bail!("the build failed ({status})");
        }
    }
    let chase = target.join("debug").join("chase.exe");
    if !chase.is_file() {
        bail!("no {} (build without --skip-build)", chase.display());
    }
    let mut files: Vec<String> = std::fs::read_dir(rust.join("scenarios/smoke"))
        .context("reading scenarios/smoke")?
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|n| n.ends_with(".chase") && n != "smoke.chase")
        .map(|n| format!("scenarios/smoke/{n}"))
        .collect();
    files.sort();

    let log = log_dir(args).join("smoke-ui.log");
    let mut command = Command::new(&chase);
    command.arg("check").args(&files).current_dir(&rust).env("CARGO_TARGET_DIR", &target);
    let (ok, _) = run_to_log(command, &log)?;
    let text = read_log(&log);
    for line in text.lines().filter(|l| !l.trim().is_empty()) {
        println!("{line}");
    }
    let passed = text.lines().filter(|l| l.starts_with("PASS ")).count();
    let failed = text.lines().filter(|l| l.starts_with("FAIL ")).count();
    let all_ran = passed + failed == files.len();
    println!(
        "SMOKE-UI {}: {passed} passed, {failed} failed of {} scenarios · {} · log {}",
        if ok && failed == 0 && all_ran { "PASSED" } else { "FAILED" },
        files.len(),
        fmt_dur(started.elapsed()),
        log.display()
    );
    Ok(ok && failed == 0 && all_ran)
}
