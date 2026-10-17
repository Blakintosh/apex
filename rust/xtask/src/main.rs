//! `cargo xtask <task>`: repo tasks that are not part of the app.
//!
//! - `a11y`: the UI Automation harness over a Chase-launched app (AP-CMD-51, AP-WIN-05).
//! - `smoke`: Chase over the release build on the scratch fixture (AP-SHOTS-75, `smoke.ps1`'s checks).
//! - `perf`: the interaction gates over the release build, checked against `budgets.toml` (AP-SHOTS-09, -10, -12).
//! - `release`: the Rust `release.ps1` (AP-SHOTS-76): a dry run unless `--publish`.

mod a11y;
mod leak;
mod perf;
mod release;
mod smoke;

use std::process::ExitCode;

const USAGE: &str = "usage:
  cargo xtask smoke [--target-dir DIR] [--skip-build]
  cargo xtask a11y [--dump [--out FILE] | --act ACTION --target NAME [--value V] [--type T]] [--target-dir DIR] [--skip-build] [--release] [--no-open]
  cargo xtask perf [--target-dir DIR] [--skip-build] [--out FILE] [--only perf/x.chase]
  cargo xtask release [--allow-dirty] [--out DIR] [--target-dir DIR] [--exe FILE] [--installer DIR] [--no-setup]
                      [--check-remote] [--notes FILE] [--publish]

release is a dry run (everything but `gh release create`) unless --publish, which also needs --notes.";

fn main() -> ExitCode {
    let mut args = std::env::args().skip(1);
    let task = args.next().unwrap_or_default();
    let rest: Vec<String> = args.collect();
    let outcome = match task.as_str() {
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

/// The cargo target folder: `--target-dir`, else `CARGO_TARGET_DIR`, else `rust/target`.
pub fn target_dir(args: &[String]) -> std::path::PathBuf {
    flag_value(args, "--target-dir")
        .or_else(|| std::env::var("CARGO_TARGET_DIR").ok())
        .map_or_else(|| rust_root().join("target"), std::path::PathBuf::from)
}
