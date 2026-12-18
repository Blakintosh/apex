//! `cargo xtask a11y`: the UI Automation harness (AP-CMD-51, AP-PROP-10, AP-WIN-05). It launches Apex ONLY through
//! `chase launch app` (the scratch fixture of `chase.toml`, never the user's settings), opens an asset, attaches the
//! PowerShell UIA client `xtask/a11y/uia.ps1` to that pid, and quits through `chase quit`.
//!
//! - `cargo xtask a11y` (check): windows named, menu items invokable, buttons have a pattern, check boxes named by
//!   their label, number fields take SetValue. Exit 1 lists what failed.
//! - `cargo xtask a11y --dump [--out FILE]`: the whole UIA tree, for reading and for diffing.
//! - `cargo xtask a11y --act invoke|toggle|setvalue|select|expand --target NAME [--value V] [--type Button]`.
//!
//! Options: `--target-dir DIR`, `--skip-build`, `--release`, `--no-open` (don't open the asset first).

use std::path::Path;
use std::process::Command;

use anyhow::{Context, Result, bail};

use crate::{flag_value, has_flag, rust_root, target_dir};

pub fn run(args: &[String]) -> Result<bool> {
    let bo3 = std::env::var("APEX_TEST_BO3").context("set APEX_TEST_BO3 to the Black Ops III folder the fixture copies from")?;
    if !Path::new(&bo3).join("deffiles").is_dir() {
        bail!("APEX_TEST_BO3 ({bo3}) has no deffiles folder");
    }
    let rust = rust_root();
    let target = target_dir(args);
    let profile = if has_flag(args, "--release") { "release" } else { "debug" };
    if !has_flag(args, "--skip-build") {
        let mut build = Command::new("cargo");
        build.args(["build", "-p", "apex", "-p", "chase", "--features", "apex/chase"]);
        if profile == "release" {
            build.arg("--release");
        }
        let status = build.current_dir(&rust).env("CARGO_TARGET_DIR", &target).status().context("running cargo")?;
        if !status.success() {
            bail!("the build failed ({status})");
        }
    }
    let chase = target.join(profile).join("chase.exe");
    if !chase.is_file() {
        bail!("no {} (build without --skip-build)", chase.display());
    }
    let chase_run = |verb: &[&str]| -> Result<String> {
        let out = Command::new(&chase).args(verb).current_dir(&rust).env("CARGO_TARGET_DIR", &target).output().context("running chase")?;
        let text = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
        if !out.status.success() {
            bail!("chase {} failed: {}", verb.join(" "), text.trim());
        }
        Ok(text)
    };

    // The session line is "session <pid> · app · …": that pid is the Chase-launched app, the only one the client touches.
    let launched = chase_run(&["launch", "app", "--fresh"])?;
    let result = (|| -> Result<bool> {
        let pid: u32 = launched
            .split_whitespace()
            .nth(1)
            .and_then(|p| p.parse().ok())
            .with_context(|| format!("no session pid in chase's answer: {launched}"))?;
        if !has_flag(args, "--no-open") {
            chase_run(&["run", "scenarios/a11y-open.chase"])?;
        }
        // Chase's tree knows which controls are disabled; UI Automation can't say so (GPUI has no aria-disabled).
        let tree = chase_run(&["tree"]).unwrap_or_default();
        let disabled: Vec<String> = tree.lines().filter_map(disabled_name).collect();
        let disabled_file = target.join("a11y-disabled.txt");
        std::fs::write(&disabled_file, disabled.join("
"))?;
        let script = rust.join("xtask/a11y/uia.ps1");
        let mut ps = Command::new("powershell");
        ps.args(["-NoProfile", "-ExecutionPolicy", "Bypass", "-File"]).arg(&script).args(["-ProcessId", &pid.to_string()]);
        if has_flag(args, "--dump") {
            ps.args(["-Mode", "dump"]);
            if let Some(out) = flag_value(args, "--out") {
                ps.args(["-Out", &out]);
            }
        } else if let Some(action) = flag_value(args, "--act") {
            ps.args(["-Mode", "act", "-Action", &action, "-Target", &flag_value(args, "--target").context("--act needs --target")?]);
            for (flag, param) in [("--value", "-Value"), ("--type", "-Type")] {
                if let Some(v) = flag_value(args, flag) {
                    ps.args([param, &v]);
                }
            }
        } else {
            ps.args(["-Mode", "check", "-DisabledFile"]).arg(&disabled_file);
        }
        let status = ps.status().context("running powershell")?;
        Ok(status.success())
    })();
    // Always close the app we started, by its Chase session (never by image name: the user's C# Apex has the same one).
    let quit = chase_run(&["quit"]);
    let ok = result?;
    quit?;
    Ok(ok)
}

/// The label of a `chase tree` line whose states include `disabled`: `button … "Redo" [disabled("Nothing to redo")] (…)`.
fn disabled_name(line: &str) -> Option<String> {
    let open = line.find(" \"")? + 2;
    let states_at = line.rfind(" [")?;
    let close = line[..states_at].rfind('"')?;
    (close >= open && line[states_at..].contains("disabled")).then(|| line[open..close].to_owned())
}

#[cfg(test)]
mod tests {
    use super::disabled_name;

    #[test]
    fn ap_win_05_the_disabled_names_come_from_chases_tree() {
        let line = "button #title-redo \"↷\" [disabled(\"Nothing to redo\")] (10,4 24×24)";
        assert_eq!(disabled_name(line).as_deref(), Some("↷"));
        assert_eq!(disabled_name("button #ok \"OK\" [focused] (1,1 2×2)"), None);
        assert_eq!(disabled_name("group #g (1,1 2×2)"), None);
    }
}
