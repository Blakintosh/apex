//! `cargo xtask <task>`: repo tasks that are not part of the app.
//!
//! - `a11y`: the UI Automation harness over a Chase-launched app (AP-CMD-51, AP-WIN-05).
//! - `check`: tier 1, `cargo test` and `cargo clippy` on the crates a change touched (docs/rust/testing.md).
//! - `smoke-ui`: tier 2, the ~10 Chase smoke scenarios in `scenarios/smoke/` on a debug build.
//! - `smoke`: Chase over the release build on the scratch fixture (AP-SHOTS-75, `smoke.ps1`'s checks).
//! - `perf`: tier 3, six interaction gates over the release build, failing only on a regression against
//!   `perf/baseline.toml` (`--record` rewrites it); `budgets.toml` is reference documentation.
//! - `nightly`: tier 3, the workspace tests, the extended scenarios, perf and the release smoke, one report file.
//! - `release`: the Rust `release.ps1` (AP-SHOTS-76): a dry run unless `--publish`.

mod a11y;
mod check;
mod leak;
mod nightly;
mod perf;
mod release;
mod smoke;
mod smoke_ui;

use std::process::ExitCode;

const USAGE: &str = "usage:
  cargo xtask check [--since REF] [--target-dir DIR]
  cargo xtask smoke-ui [--target-dir DIR] [--skip-build]
  cargo xtask nightly [--out FILE] [--target-dir DIR]
  cargo xtask smoke [--target-dir DIR] [--skip-build]
  cargo xtask a11y [--dump [--out FILE] | --act ACTION --target NAME [--value V] [--type T]] [--target-dir DIR] [--skip-build] [--release] [--no-open]
  cargo xtask perf [--record] [--extended] [--allow-busy] [--target-dir DIR] [--skip-build] [--out FILE] [--only perf/x.chase]
  cargo xtask release [--allow-dirty] [--out DIR] [--target-dir DIR] [--exe FILE] [--installer DIR] [--no-setup]
                      [--check-remote] [--notes FILE] [--publish]

release is a dry run (everything but `gh release create`) unless --publish, which also needs --notes.";

fn main() -> ExitCode {
    let mut args = std::env::args().skip(1);
    let task = args.next().unwrap_or_default();
    let rest: Vec<String> = args.collect();
    let outcome = match task.as_str() {
        "check" => check::run(&rest),
        "smoke-ui" => smoke_ui::run(&rest),
        "nightly" => nightly::run(&rest),
        "smoke" => smoke::run(&rest),
        "a11y" => a11y::run(&rest),
        "perf" => perf::run(&rest),
        "release" => release::run(&rest),
        _ => {
            eprintln!("{USAGE}");
            return ExitCode::from(2);
        }
    };
    match outcome {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::FAILURE,
        Err(error) => {
            eprintln!("error: {error:#}");
            ExitCode::FAILURE
        }
    }
}

/// The value after `--flag`, if present.
pub fn flag_value(args: &[String], flag: &str) -> Option<String> {
    args.iter().position(|a| a == flag).and_then(|i| args.get(i + 1)).cloned()
}

pub fn has_flag(args: &[String], flag: &str) -> bool {
    args.iter().any(|a| a == flag)
}

/// The workspace folder (`rust/`), which holds the xtask crate's folder.
pub fn rust_root() -> std::path::PathBuf {
    std::path::Path::new(env!("CARGO_MANIFEST_DIR")).parent().map(std::path::Path::to_path_buf).unwrap_or_default()
}

/// The repository root, the parent of `rust/`.
pub fn repo_root() -> std::path::PathBuf {
    rust_root().parent().map(std::path::Path::to_path_buf).unwrap_or_default()
}

/// The cargo target folder: `--target-dir`, else `CARGO_TARGET_DIR`, else what cargo says (a shared
/// `build.target-dir` in a `.cargo/config.toml` above the repo), else `rust/target`.
pub fn target_dir(args: &[String]) -> std::path::PathBuf {
    flag_value(args, "--target-dir")
        .or_else(|| std::env::var("CARGO_TARGET_DIR").ok())
        .map(std::path::PathBuf::from)
        .or_else(cargo_target_dir)
        .unwrap_or_else(|| rust_root().join("target"))
}

/// `target_directory` from `cargo metadata` for the workspace in `rust/`.
fn cargo_target_dir() -> Option<std::path::PathBuf> {
    let out = std::process::Command::new(std::env::var("CARGO").unwrap_or_else(|_| "cargo".into()))
        .args(["metadata", "--format-version", "1", "--no-deps", "--offline"])
        .current_dir(rust_root())
        .output()
        .ok()
        .filter(|o| o.status.success())?;
    let meta: serde_json::Value = serde_json::from_slice(&out.stdout).ok()?;
    meta["target_directory"].as_str().map(std::path::PathBuf::from)
}

/// Runs `command` with stdout and stderr in the file `log` (a file, not a pipe: an app a scenario leaves running would
/// hold a pipe open and block the wait). Returns whether it succeeded and how long it took.
pub fn run_to_log(mut command: std::process::Command, log: &std::path::Path) -> anyhow::Result<(bool, std::time::Duration)> {
    use anyhow::Context;
    if let Some(dir) = log.parent() {
        std::fs::create_dir_all(dir).with_context(|| format!("creating {}", dir.display()))?;
    }
    let out = std::fs::File::create(log).with_context(|| format!("creating {}", log.display()))?;
    command.stdout(out.try_clone()?).stderr(out);
    let started = std::time::Instant::now();
    let status = command.status().with_context(|| format!("running {command:?}"))?;
    Ok((status.success(), started.elapsed()))
}

pub fn read_log(log: &std::path::Path) -> String {
    std::fs::read(log).map(|b| String::from_utf8_lossy(&b).replace("\r", "")).unwrap_or_default()
}

/// The last `n` lines of `text`.
pub fn tail(text: &str, n: usize) -> String {
    let lines: Vec<&str> = text.lines().collect();
    lines[lines.len().saturating_sub(n)..].join("
")
}

/// Where the tasks keep their logs: `<target>/xtask-logs`.
pub fn log_dir(args: &[String]) -> std::path::PathBuf {
    target_dir(args).join("xtask-logs")
}

pub fn fmt_dur(d: std::time::Duration) -> String {
    let s = d.as_secs();
    if s >= 60 { format!("{}m{:02}s", s / 60, s % 60) } else { format!("{s}s") }
}
