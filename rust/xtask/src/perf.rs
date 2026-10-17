//! `cargo xtask perf` (tier 3): six interaction gates as a regression guard (AP-SHOTS-09, -10, -12). It builds Apex in
//! release with the Chase probe, then runs `chase perf run` over `perf/*.chase` on the scratch fixture copy of
//! `APEX_TEST_BO3`. A gate fails only on a regression against `perf/baseline.toml`: its median over the baseline times
//! 1.25 AND over the baseline plus 5 ms. `--record` runs the same gates and rewrites the baseline from their medians.
//! `budgets.toml` is reference documentation of 0.4.4's numbers; `--extended` runs `perf/extended/*.chase` against it
//! and reports, without failing.
//!
//! The machine must be idle: the run refuses when the CPU is over 30% or another cargo/rustc is running, unless
//! `--allow-busy` (which warns loudly). The gates need nothing from the real install except a few GDT names to copy.
//!
//! How the verdict is done without changing Chase: `chase perf run` judges each gate against the file `chase.toml`
//! names (`perf/.limits.toml`, ignored by git). This task writes it before the run: for a regression run each gate's
//! `ms` is `max(baseline * 1.25, baseline + 5)` and `p95_slack` is huge, so only the median decides.
//!
//! Options: `--record`, `--extended`, `--allow-busy`, `--target-dir DIR`, `--skip-build`, `--out FILE` (the transcript),
//! `--only perf/x.chase` (repeatable).

use std::path::Path;
use std::process::Command;

use anyhow::{Context, Result, bail};

use crate::{flag_value, fmt_dur, has_flag, log_dir, read_log, rust_root, run_to_log, target_dir};

/// The regression rule: fail when the median is over the baseline times this AND over the baseline plus `SLACK_MS`.
const RATIO: f64 = 1.25;
const SLACK_MS: f64 = 5.0;
/// Refuse to measure above this much CPU use.
const BUSY_CPU: u32 = 30;

/// The gates: the name in `perf/*.chase` and what it times.
const GATES: &[(&str, &str)] = &[
    ("g_explorer_key", "Explorer: an arrow step"),
    ("g_open_asset", "open a weapon (arrow onto it, warm)"),
    ("g_palette_open", "Ctrl+P opens Quick Open"),
    ("g_edit_keystroke", "a keystroke in a property field, weapon open"),
    ("g_table_open", "Open results as table (305 rows) to its first cells"),
    ("g_preview_open", "arrive at a model that was just previewed"),
];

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
    let record = has_flag(args, "--record");
    let extended = has_flag(args, "--extended");
    let rust = rust_root();
    let target = target_dir(args);
    let baseline_path = rust.join("perf/baseline.toml");

    // Everything that can refuse comes before the build.
    let baseline = if record || extended {
        Vec::new()
    } else {
        let text = std::fs::read_to_string(&baseline_path).with_context(|| format!("reading {} (record one with `cargo xtask perf --record`)", baseline_path.display()))?;
        let baseline = parse_baseline(&text);
        if let Some((missing, _)) = GATES.iter().find(|(g, _)| !baseline.iter().any(|(n, _)| n == g)) {
            bail!("{} has no `{missing}`: run `cargo xtask perf --record`", baseline_path.display());
        }
        baseline
    };
    ensure_idle(args)?;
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
        // The build's own load must be gone before measuring.
        ensure_idle(args)?;
    }
    let chase = target.join("release").join("chase.exe");
    if !chase.is_file() {
        bail!("no {} (build without --skip-build)", chase.display());
    }

    let limits = rust.join("perf/.limits.toml");
    if extended {
        std::fs::copy(rust.join("budgets.toml"), &limits).context("writing perf/.limits.toml")?;
    } else {
        std::fs::write(&limits, limits_file(&baseline, record)).context("writing perf/.limits.toml")?;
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
    let mut named = false;
    while let Some(i) = args[at..].iter().position(|a| a == "--only") {
        if let Some(file) = args.get(at + i + 1) {
            command.arg(file);
            named = true;
        }
        at += i + 2;
    }
    if extended && !named {
        let mut files: Vec<String> = std::fs::read_dir(rust.join("perf/extended"))
            .context("reading perf/extended")?
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .filter(|n| n.ends_with(".chase"))
            .map(|n| format!("perf/extended/{n}"))
            .collect();
        files.sort();
        command.args(files);
    }
    let log = log_dir(args).join(if extended { "perf-extended.log" } else { "perf.log" });
    let (ok, took) = run_to_log(command, &log)?;
    let text = read_log(&log);
    for line in text.lines().filter(|l| !l.trim().is_empty()) {
        println!("{line}");
    }

    if extended {
        println!("PERF EXTENDED done in {} (reference numbers from budgets.toml, 0.4.4's; over-budget gates are not a failure)", fmt_dur(took));
        return Ok(true);
    }
    let medians: Vec<(&str, Option<f64>)> = GATES.iter().map(|(g, _)| (*g, median_of(&text, g))).collect();
    if record {
        if !ok || medians.iter().any(|(_, m)| m.is_none()) {
            bail!("the run did not measure every gate (see {}); the baseline was not rewritten", log.display());
        }
        std::fs::write(&baseline_path, baseline_file(&medians)).context("writing perf/baseline.toml")?;
        println!("PERF RECORDED in {}: {}", fmt_dur(took), baseline_path.display());
        for (g, m) in &medians {
            println!("  {g}  {:.2} ms", m.unwrap_or(0.0));
        }
        return Ok(true);
    }
    let mut regressions = 0;
    println!("{:<18} {:>10} {:>10} {:>10}  verdict", "gate", "baseline", "median", "limit");
    for (g, m) in &medians {
        let base = baseline.iter().find(|(n, _)| n == g).map_or(0.0, |(_, b)| *b);
        let limit = limit_for(base);
        let (cell, verdict) = match m {
            Some(m) if *m <= limit => (format!("{m:.2}"), "ok"),
            Some(m) => (format!("{m:.2}"), "REGRESSED"),
            None => ("-".to_owned(), "NOT MEASURED"),
        };
        regressions += usize::from(verdict != "ok");
        println!("{g:<18} {base:>10.2} {cell:>10} {limit:>10.2}  {verdict}");
    }
    let pass = ok && regressions == 0;
    println!(
        "{} in {} (a gate fails when its median is over baseline x{RATIO} and over baseline + {SLACK_MS} ms)",
        if pass { "PERF PASSED" } else { "PERF REGRESSION (or the run failed)" },
        fmt_dur(took)
    );
    Ok(pass)
}

/// What a gate may measure before it counts as a regression.
fn limit_for(baseline: f64) -> f64 {
    (baseline * RATIO).max(baseline + SLACK_MS)
}

/// The budgets file `chase perf run` reads: one entry per gate, and a p95 slack so large only the median decides.
/// Recording sets limits no run can pass, so nothing fails while it measures.
fn limits_file(baseline: &[(String, f64)], record: bool) -> String {
    let mut text = String::from("# Written by `cargo xtask perf` before each run; not edited by hand, not committed.\n[defaults]\np95_slack = 1000.0\n\n[apex]\n");
    for (gate, what) in GATES {
        let ms = if record { 1_000_000.0 } else { limit_for(baseline.iter().find(|(n, _)| n == gate).map_or(0.0, |(_, b)| *b)) };
        text.push_str(&format!("{gate} = {{ ms = {ms:.3}, what = \"{what}\" }}\n"));
    }
    text
}

fn baseline_file(medians: &[(&str, Option<f64>)]) -> String {
    let machine = std::env::var("COMPUTERNAME").unwrap_or_else(|_| "unknown".into());
    let commit = Command::new("git").args(["rev-parse", "--short", "HEAD"]).current_dir(rust_root()).output().ok().map(|o| String::from_utf8_lossy(&o.stdout).trim().to_owned()).unwrap_or_default();
    let mut text = format!(
        "# rust/perf/baseline.toml: each gate's median (ms, the gated measure) from `cargo xtask perf --record`.\n# Recorded on {machine} at {commit}, release build, idle machine. Rewrite it with --record after a change that is\n# meant to move a gate (or on a new machine); `cargo xtask perf` fails a gate whose median is over baseline x{RATIO}\n# AND over baseline + {SLACK_MS} ms. budgets.toml (0.4.4's numbers) is reference only.\n\n[gates]\n"
    );
    for ((gate, what), (_, median)) in GATES.iter().zip(medians) {
        text.push_str(&format!("{gate} = {{ median_ms = {:.2}, what = \"{what}\" }}\n", median.unwrap_or(0.0)));
    }
    text
}

/// `(gate, median_ms)` for every `name = { median_ms = X` line.
fn parse_baseline(text: &str) -> Vec<(String, f64)> {
    text.lines()
        .filter(|l| !l.trim_start().starts_with('#'))
        .filter_map(|line| {
            let (name, rest) = line.split_once('=')?;
            let value = rest.split("median_ms").nth(1)?.trim_start().strip_prefix('=')?.trim_start();
            let number: String = value.chars().take_while(|c| c.is_ascii_digit() || *c == '.').collect();
            Some((name.trim().to_owned(), number.parse().ok()?))
        })
        .collect()
}

/// The median of the gate `name` in a `chase perf run` transcript: `PASS name "label"  median 4.40 ms · p95 ...`.
fn median_of(transcript: &str, name: &str) -> Option<f64> {
    transcript.lines().map(str::trim_start).find_map(|line| {
        let rest = line.strip_prefix("PASS ").or_else(|| line.strip_prefix("FAIL "))?;
        if rest.split_whitespace().next()? != name {
            return None;
        }
        let after = rest.split("median ").nth(1)?;
        after.split_whitespace().next()?.parse().ok()
    })
}

/// Refuses to continue on a busy machine (CPU over 30%, or another cargo/rustc/clippy/linker running), or with
/// `--allow-busy` prints a loud warning and goes on. Our own parent chain (the `cargo xtask` that started us) is not "other".
fn ensure_idle(args: &[String]) -> Result<()> {
    let script = format!(
        r#"$t = 0; 1..3 | ForEach-Object {{ $t += (Get-CimInstance Win32_PerfFormattedData_PerfOS_Processor -Filter "Name='_Total'").PercentProcessorTime; Start-Sleep -Milliseconds 700 }}
"CPU " + [int]($t / 3)
$skip = @(); $p = {pid}
while ($p -and -not ($skip -contains $p)) {{ $skip += $p; $p = (Get-CimInstance Win32_Process -Filter "ProcessId=$p" -ErrorAction SilentlyContinue).ParentProcessId }}
Get-Process -Name cargo,rustc,clippy-driver,cargo-clippy,link,lld-link,cl -ErrorAction SilentlyContinue | Where-Object {{ $skip -notcontains $_.Id }} | ForEach-Object {{ "BUSY " + $_.ProcessName + " " + $_.Id }}"#,
        pid = std::process::id()
    );
    let out = Command::new("powershell").args(["-NoProfile", "-Command", &script]).output().context("checking the machine's load with PowerShell")?;
    let text = String::from_utf8_lossy(&out.stdout);
    let cpu: u32 = text.lines().find_map(|l| l.strip_prefix("CPU ")).and_then(|n| n.trim().parse().ok()).unwrap_or(0);
    let others: Vec<&str> = text.lines().filter_map(|l| l.strip_prefix("BUSY ")).map(str::trim).collect();
    if cpu <= BUSY_CPU && others.is_empty() {
        return Ok(());
    }
    let why = format!(
        "the machine is busy: CPU {cpu}% (limit {BUSY_CPU}%){}",
        if others.is_empty() { String::new() } else { format!(", also running: {}", others.join(", ")) }
    );
    if has_flag(args, "--allow-busy") {
        eprintln!("\n!!!!!!!! WARNING: {why}. --allow-busy: the numbers below are NOT reliable and must not be recorded. !!!!!!!!\n");
        return Ok(());
    }
    bail!("{why}. Perf measures the UI thread and flaps under load: wait for builds to finish, or pass --allow-busy to run anyway (do not --record that)")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_limit_is_ratio_and_slack_whichever_is_larger() {
        assert_eq!(limit_for(2.0), 7.0, "a small gate gets the 5 ms of slack");
        assert_eq!(limit_for(40.0), 50.0, "a large gate gets 25%");
    }

    #[test]
    fn baseline_round_trips_and_transcript_medians_are_read() {
        let medians: Vec<(&str, Option<f64>)> = GATES.iter().map(|(g, _)| (*g, Some(4.5))).collect();
        let parsed = parse_baseline(&baseline_file(&medians));
        assert_eq!(parsed.len(), GATES.len());
        assert!(parsed.iter().all(|(_, m)| *m == 4.5));
        let line = "PASS g_open_asset \"Open asset\"  median 12.34 ms · p95 20.00 ms · max 21.0";
        assert_eq!(median_of(line, "g_open_asset"), Some(12.34));
        assert_eq!(median_of(line, "g_table_open"), None);
    }
}
