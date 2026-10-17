//! `cargo xtask perf`: the interaction gates (AP-SHOTS-09, -10, -12). It builds Apex in release with the Chase probe,
//! then runs `chase perf run` over `perf/*.chase` on the scratch fixture copy of `APEX_TEST_BO3`, checking every gate
//! against `budgets.toml` (the median within the C# budget, p95 within twice it, UI-thread CPU time). The gates that
//! need the whole real install (startup on the real corpus, the 125k-asset palette) are human rows: nothing here
//! touches the install except to copy a few GDTs from it into the scratch fixture.
//!
//! Options: `--target-dir DIR`, `--skip-build`, `--out FILE` (the transcript), `--only perf/x.chase` (repeatable).

use std::path::Path;
use std::process::Command;

use anyhow::{Context, Result, bail};

use crate::{flag_value, has_flag, rust_root, target_dir};

/// GDTs the perf fixture takes from the install when it has them, beside the 8 smallest the fixture always copies:
/// weapons to open (bulletweapon is the heaviest type), and the biggest GDTs for the Explorer's expand and for
/// searches over tens of thousands of assets. Names only; the content stays in the install.
const CANDIDATES: &[&str] = &[
    "ar_an94.gdt",
    "ww2_paris_assets.gdt",
    "black_ops_3_fx.gdt",
    "ww2_tra_assets.gdt",
    "ww2_carentan_assets.gdt",
    "ww2_house_assets.gdt",
    "h1_nikolai_level_models.gdt",
    "h1_karelia_mtls.gdt",
    "s2_berlin_models.gdt",
    "ar_fastburst.gdt",
    "lmg_infinite.gdt",
];

pub fn run(args: &[String]) -> Result<bool> {
    let bo3 = std::env::var("APEX_TEST_BO3").context("set APEX_TEST_BO3 to the Black Ops III folder the fixture copies from")?;
    let source = Path::new(&bo3).join("source_data");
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
    let mut command = Command::new(&chase);
    command.args(["perf", "run"]).current_dir(&rust).env("CARGO_TARGET_DIR", &target);
    if std::env::var_os("APEX_TEST_GDTS").is_none() {
        let have: Vec<&str> = CANDIDATES.iter().copied().filter(|n| source.join(n).is_file()).collect();
        if !have.is_empty() {
            command.env("APEX_TEST_GDTS", have.join(";"));
        }
    }
    if let Some(out) = flag_value(args, "--out") {
        command.args(["--out", &out]);
    }
    let mut at = 0;
    while let Some(i) = args[at..].iter().position(|a| a == "--only") {
        if let Some(file) = args.get(at + i + 1) {
            command.arg(file);
        }
        at += i + 2;
    }
    let status = command.status().context("running chase perf run")?;
    println!("{}", if status.success() { "PERF PASSED" } else { "PERF GATES OVER BUDGET (or the run failed)" });
    Ok(status.success())
}
