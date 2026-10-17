//! `cargo xtask nightly` (tier 3): the workspace's `cargo test`, the extended Chase scenarios (one `run-all.sh`
//! runner), `xtask perf` against the baseline, and the release smoke. Strictly one after another (perf measures the
//! UI thread and must have the machine to itself); a failed step does not stop the rest. It writes one report file
//! (`--out FILE`, default `<target>/nightly-report.md`): a table of the steps, then each step's output tail.
//! The report is rewritten after every step, so a run that dies half way leaves what it had.

use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{Context, Result};

use crate::{flag_value, fmt_dur, log_dir, read_log, run_to_log, rust_root, tail, target_dir};

struct Step {
    name: &'static str,
    ok: bool,
    took: std::time::Duration,
    log: PathBuf,
}

pub fn run(args: &[String]) -> Result<bool> {
    let rust = rust_root();
    let logs = log_dir(args);
    let target = target_dir(args);
    let report = flag_value(args, "--out").map_or_else(|| target.join("nightly-report.md"), PathBuf::from);
    let me = std::env::current_exe().context("finding the xtask binary")?;
    let target_arg = ["--target-dir".to_owned(), target.to_string_lossy().into_owned()];
    let started = std::time::Instant::now();
    let when = Command::new("powershell")
        .args(["-NoProfile", "-Command", "Get-Date -Format 'yyyy-MM-dd HH:mm'"])
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_owned())
        .unwrap_or_default();

    let mut steps: Vec<Step> = Vec::new();
    let plan: [(&'static str, Command); 4] = [
        ("cargo test --workspace", {
            let mut c = Command::new("cargo");
            c.args(["test", "--workspace"]).current_dir(&rust).env("CARGO_TARGET_DIR", &target);
            c
        }),
        ("extended scenarios (run-all.sh)", {
            let mut c = Command::new(bash());
            c.args(["scenarios/run-all.sh", "--only", "extended", "--only", "to"]).current_dir(&rust).env("CARGO_TARGET_DIR", &target);
            c
        }),
        ("perf against the baseline", {
            let mut c = Command::new(&me);
            c.arg("perf").args(&target_arg).current_dir(&rust);
            c
        }),
        ("release smoke", {
            let mut c = Command::new(&me);
            c.arg("smoke").args(&target_arg).current_dir(&rust);
            c
        }),
    ];
    for (i, (name, command)) in plan.into_iter().enumerate() {
        println!("nightly: [{}/4] {name} ...", i + 1);
        let log = logs.join(format!("nightly-{}.log", i + 1));
        let (ok, took) = run_to_log(command, &log).unwrap_or_else(|e| {
            let _ = std::fs::write(&log, format!("could not run: {e:#}\n"));
            (false, std::time::Duration::ZERO)
        });
        println!("nightly: [{}/4] {name}: {} in {}", i + 1, if ok { "ok" } else { "FAILED" }, fmt_dur(took));
        steps.push(Step { name, ok, took, log });
        write_report(&report, &when, &steps, started.elapsed())?;
    }
    let pass = steps.iter().all(|s| s.ok);
    println!("NIGHTLY {} in {}: report {}", if pass { "PASSED" } else { "FAILED" }, fmt_dur(started.elapsed()), report.display());
    Ok(pass)
}

fn write_report(report: &Path, when: &str, steps: &[Step], total: std::time::Duration) -> Result<()> {
    let mut text = format!("# Nightly report, {when}\n\n| Step | Result | Time |\n|---|---|---|\n");
    for s in steps {
        text.push_str(&format!("| {} | {} | {} |\n", s.name, if s.ok { "ok" } else { "FAILED" }, fmt_dur(s.took)));
    }
    text.push_str(&format!("\nTotal so far: {}\n", fmt_dur(total)));
    for s in steps {
        text.push_str(&format!("\n## {} ({})\n\nFull log: `{}`\n\n```\n{}\n```\n", s.name, if s.ok { "ok" } else { "FAILED" }, s.log.display(), tail(&read_log(&s.log), if s.ok { 25 } else { 80 })));
    }
    if let Some(dir) = report.parent() {
        std::fs::create_dir_all(dir)?;
    }
    std::fs::write(report, text).with_context(|| format!("writing {}", report.display()))
}

/// Git's bash: on Windows plain `bash` can be the WSL launcher in System32.
fn bash() -> PathBuf {
    if let Some(b) = std::env::var_os("XTASK_BASH") {
        return b.into();
    }
    let git = Path::new(r"C:\Program Files\Git\bin\bash.exe");
    if git.is_file() { git.to_path_buf() } else { "bash".into() }
}
