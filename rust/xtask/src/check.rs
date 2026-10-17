//! `cargo xtask check` (tier 1): `cargo test` and `cargo clippy --all-targets` on the crates a change touched. The
//! crates come from `git diff --name-only` against a base (`--since REF`, default the merge-base with
//! `feat/rust-phase0`) plus untracked files, so uncommitted work counts. Only the touched crates run, not their
//! dependents. A change to the workspace manifest, the lockfile or the toolchain touches every crate.

use std::collections::BTreeSet;
use std::process::Command;

use anyhow::{Context, Result, bail};

use crate::{flag_value, fmt_dur, log_dir, read_log, repo_root, run_to_log, rust_root, tail};

pub fn run(args: &[String]) -> Result<bool> {
    let base = match flag_value(args, "--since") {
        Some(r) => r,
        None => git(&["merge-base", "HEAD", "feat/rust-phase0"]).unwrap_or_else(|_| "HEAD".into()),
    };
    let mut files: Vec<String> = git(&["diff", "--name-only", "--no-renames", &base])?.lines().map(str::to_owned).collect();
    files.extend(git(&["ls-files", "--others", "--exclude-standard"])?.lines().map(str::to_owned));
    let crates = touched(&files, &members());
    let short = &base[..base.len().min(8)];
    if crates.is_empty() {
        println!("check since {short}: no Rust crates touched");
        return Ok(true);
    }
    let packages: Vec<String> = crates.iter().flat_map(|c| ["-p".to_owned(), c.clone()]).collect();
    let logs = log_dir(args);
    let rust = rust_root();

    let mut test = Command::new("cargo");
    test.arg("test").args(&packages).current_dir(&rust);
    let (test_ok, test_time) = run_to_log(test, &logs.join("check-test.log"))?;
    let test_text = read_log(&logs.join("check-test.log"));
    let (passed, failed) = count_tests(&test_text);

    let mut clippy = Command::new("cargo");
    clippy.arg("clippy").args(&packages).args(["--all-targets", "--", "-D", "warnings"]).current_dir(&rust);
    let (clippy_ok, clippy_time) = run_to_log(clippy, &logs.join("check-clippy.log"))?;

    if !test_ok {
        println!("{}\n(full log: {})", tail(&test_text, 40), logs.join("check-test.log").display());
    }
    if !clippy_ok {
        println!("{}\n(full log: {})", tail(&read_log(&logs.join("check-clippy.log")), 40), logs.join("check-clippy.log").display());
    }
    println!(
        "check since {short}: {} crate(s) [{}] · tests {} ({passed} passed, {failed} failed) · clippy {} · {}",
        crates.len(),
        crates.iter().cloned().collect::<Vec<_>>().join(" "),
        if test_ok { "ok" } else { "FAILED" },
        if clippy_ok { "clean" } else { "FAILED" },
        fmt_dur(test_time + clippy_time),
    );
    Ok(test_ok && clippy_ok)
}

fn git(args: &[&str]) -> Result<String> {
    let out = Command::new("git").args(args).current_dir(repo_root()).output().context("running git")?;
    if !out.status.success() {
        bail!("git {}: {}", args.join(" "), String::from_utf8_lossy(&out.stderr).trim());
    }
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_owned())
}

/// The workspace's packages: `crates/*` and `xtask` (the folder name is the package name).
fn members() -> Vec<String> {
    let mut found: Vec<String> = std::fs::read_dir(rust_root().join("crates"))
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.path().join("Cargo.toml").is_file())
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    found.push("xtask".into());
    found.sort();
    found
}

/// The packages the changed files (repo-relative paths) belong to.
fn touched(files: &[String], members: &[String]) -> BTreeSet<String> {
    let mut crates = BTreeSet::new();
    for file in files {
        let Some(path) = file.strip_prefix("rust/") else { continue };
        if let Some(rest) = path.strip_prefix("crates/") {
            let name = rest.split('/').next().unwrap_or_default();
            if members.iter().any(|m| m == name) {
                crates.insert(name.to_owned());
            }
        } else if path.starts_with("xtask/src/") || path == "xtask/Cargo.toml" {
            crates.insert("xtask".into());
        } else if path.starts_with("vendor/") {
            crates.insert("apex".into());
        } else if matches!(path, "Cargo.toml" | "Cargo.lock" | "rust-toolchain.toml") || path.starts_with(".cargo/") {
            crates.extend(members.iter().cloned());
        }
    }
    crates
}

/// Sums the passed and failed counts of every `test result:` line.
fn count_tests(text: &str) -> (u32, u32) {
    let (mut passed, mut failed) = (0, 0);
    for line in text.lines().filter(|l| l.starts_with("test result:")) {
        passed += number_before(line, " passed").unwrap_or(0);
        failed += number_before(line, " failed").unwrap_or(0);
    }
    (passed, failed)
}

fn number_before(line: &str, word: &str) -> Option<u32> {
    let end = line.find(word)?;
    line[..end].split_whitespace().last()?.parse().ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn crates_come_from_paths() {
        let members: Vec<String> = ["ap-gdt", "apex", "xtask"].map(String::from).to_vec();
        let files: Vec<String> =
            ["rust/crates/ap-gdt/src/lib.rs", "docs/rust/x.md", "rust/scenarios/a.chase", "rust/xtask/src/main.rs"].map(String::from).to_vec();
        assert_eq!(touched(&files, &members).into_iter().collect::<Vec<_>>(), ["ap-gdt", "xtask"]);
        assert_eq!(touched(&["rust/Cargo.lock".to_owned()], &members).len(), 3);
        assert!(touched(&["rust/crates/gone/src/lib.rs".to_owned()], &members).is_empty());
    }

    #[test]
    fn test_result_lines_are_summed() {
        let text = "test result: ok. 12 passed; 0 failed; 1 ignored\ntest result: FAILED. 3 passed; 2 failed; 0 ignored";
        assert_eq!(count_tests(text), (15, 2));
    }
}
