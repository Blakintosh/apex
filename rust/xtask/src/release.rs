//! `cargo xtask release`: builds the release exe, stages `bin/Apex.exe`, scans it for this machine's paths,
//! packs `apex.components.json` (`components.json` with the version and each file's size and SHA-256) outside the
//! stage, zips the stage as `apex-<version>-win-x64.zip` (containing only `bin/Apex.exe` so the auto-updater never
//! hits an unknown `apex.json`), builds `apex-setup.exe` through bo3mt-installer's Rust `bo3mt-setup`
//! (`cargo xtask bundle`, with `apex.components.json` beside the zip), and then, only with `--publish`, runs
//! `gh release create`.
//!
//! Without `--publish` it is a dry run: the same build, stage, scan, zip and setup, and the `gh` command printed, not
//! run. Nothing here tags, pushes or uploads; `--publish` is the one flag that does, through `gh release create`.

use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{Context, Result, bail};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use crate::{flag_value, has_flag, leak, repo_root, rust_root, target_dir};

/// Runs the task. `Ok(false)` is a failed check (already printed).
pub fn run(args: &[String]) -> Result<bool> {
    let publish = has_flag(args, "--publish");
    let allow_dirty = has_flag(args, "--allow-dirty");
    let repo = repo_root();
    let rust = rust_root();

    println!("{}", if publish { "RELEASE (will run gh release create)" } else { "DRY RUN: nothing is tagged, pushed or uploaded" });

    // The version and the tag.
    let version = crate_version(&rust.join("crates/apex/Cargo.toml"))?;
    let tag = format!("v{version}");
    println!("version {version}, tag {tag}");

    let dirty = git(&repo, &["status", "--porcelain"])?;
    if dirty.trim().is_empty() {
        println!("tree clean");
    } else {
        let count = dirty.lines().count();
        if !allow_dirty {
            bail!("{count} uncommitted change(s). Commit them, or pass --allow-dirty for a test build.");
        }
        println!("warning: {count} uncommitted change(s) (allowed)");
    }
    if !git(&repo, &["tag", "--list", &tag])?.trim().is_empty() {
        if publish {
            bail!("{tag} already exists in this clone");
        }
        println!("warning: {tag} already exists in this clone (a publish would refuse)");
    }
    let notes = flag_value(args, "--notes");
    if publish {
        match &notes {
            Some(n) if Path::new(n).is_file() => {}
            _ => bail!("--publish needs --notes <release notes .md>"),
        }
    }
    if publish || has_flag(args, "--check-remote") {
        // A read of the remote's tags: nothing is sent.
        if !git(&repo, &["ls-remote", "--tags", "origin", &format!("refs/tags/{tag}")])?.trim().is_empty() {
            bail!("{tag} already exists on GitHub");
        }
        println!("{tag} is free on origin");
    }

    // Build.
    let target = target_dir(args);
    let exe = match flag_value(args, "--exe") {
        Some(exe) => PathBuf::from(exe),
        None => {
            build(&rust, &repo, &target)?;
            target.join("release").join("Apex.exe")
        }
    };
    if !exe.is_file() {
        bail!("no exe at {}", exe.display());
    }

    // Stage.
    let name = format!("apex-{version}-win-x64");
    let out = flag_value(args, "--out").map_or_else(|| repo.join("artifacts"), PathBuf::from);
    let stage = out.join(&name);
    let zip_path = out.join(format!("{name}.zip"));
    std::fs::create_dir_all(&out)?;
    for old in [&stage, &zip_path] {
        if old.is_dir() {
            std::fs::remove_dir_all(old)?;
        } else if old.is_file() {
            std::fs::remove_file(old)?;
        }
    }
    std::fs::create_dir_all(stage.join("bin"))?;
    std::fs::copy(&exe, stage.join("bin/Apex.exe")).with_context(|| format!("staging {}", exe.display()))?;

    // Leak scan.
    let user_profile = std::env::var("USERPROFILE").ok();
    let needles = leak::forbidden(&repo, user_profile.as_deref(), cargo_home().as_deref());
    let leaks = leak::scan_file(&stage.join("bin/Apex.exe"), &needles)?;
    if leaks.is_empty() {
        println!("leak scan: bin/Apex.exe holds none of {} forbidden strings", needles.len());
    } else {
        for l in &leaks {
            println!("LEAK {} ({}): ...{}...", l.needle, if l.wide { "UTF-16" } else { "ASCII" }, l.context);
        }
        bail!("Apex.exe still contains: {}", leaks.iter().map(|l| l.needle.as_str()).collect::<Vec<_>>().join(", "));
    }

    // Pack the component manifest outside `stage` so the release zip holds only `bin/Apex.exe` (what the in-app
    // auto-updater's `bundle_files` owns); `bo3mt-installer` reads `<release>.components.json` from beside the zip.
    let manifest = pack_manifest(&repo.join("components.json"), &stage, &out, &version)?;
    println!("wrote {}", manifest.display());
    zip_stage(&stage, &zip_path)?;
    let entries = zip_entries(&zip_path)?;
    println!("{}  {:.1} MB", zip_path.display(), mb(&zip_path));
    for entry in &entries {
        println!("  {entry}");
    }
    if entries != ["bin/Apex.exe"] {
        bail!("release zip must hold only bin/Apex.exe (got: {})", entries.join(", "));
    }

    // The setup.
    let setup = if has_flag(args, "--no-setup") { None } else { build_setup(args, &repo, &out, &zip_path, &manifest, &version, publish)? };

    // gh.
    let mut gh = vec!["release".to_owned(), "create".into(), tag.clone(), zip_path.display().to_string()];
    if let Some(s) = &setup {
        gh.push(s.display().to_string());
    }
    let head = git(&repo, &["rev-parse", "HEAD"])?.trim().to_owned();
    gh.extend(["--target".into(), head, "--title".into(), format!("Apex {version}"), "--notes-file".into(), notes.clone().unwrap_or_else(|| "<notes.md>".into())]);
    if publish {
        let status = Command::new("gh").args(&gh).status().context("running gh")?;
        if !status.success() {
            bail!("gh release create failed ({status})");
        }
        println!("published {tag}");
    } else {
        println!("dry run, not run: gh {}", gh.join(" "));
        println!("RELEASE DRY RUN OK");
    }
    Ok(true)
}

/// `version = "x.y.z"` in a crate's `[package]`, which must be written out (not `version.workspace`).
pub fn crate_version(manifest: &Path) -> Result<String> {
    let text = std::fs::read_to_string(manifest).with_context(|| format!("reading {}", manifest.display()))?;
    version_in(&text).with_context(|| format!("{} has no version = \"X.Y.Z\" in [package]", manifest.display()))
}

fn version_in(text: &str) -> Option<String> {
    let mut in_package = false;
    for line in text.lines() {
        let line = line.trim();
        if line.starts_with('[') {
            in_package = line == "[package]";
        } else if in_package && let Some(rest) = line.strip_prefix("version") {
            let value = rest.trim_start().strip_prefix('=')?.trim().trim_matches('"');
            let parts: Vec<&str> = value.split('.').collect();
            return (parts.len() == 3 && parts.iter().all(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()))).then(|| value.to_owned());
        }
    }
    None
}

fn git(repo: &Path, args: &[&str]) -> Result<String> {
    let output = Command::new("git").arg("-C").arg(repo).args(args).output().context("running git")?;
    if !output.status.success() {
        bail!("git {} failed: {}", args.join(" "), String::from_utf8_lossy(&output.stderr).trim());
    }
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

fn cargo_home() -> Option<String> {
    std::env::var("CARGO_HOME").ok().or_else(|| std::env::var("USERPROFILE").ok().map(|p| format!("{p}\\.cargo")))
}

fn rustup_home() -> Option<String> {
    std::env::var("RUSTUP_HOME").ok().or_else(|| std::env::var("USERPROFILE").ok().map(|p| format!("{p}\\.rustup")))
}

/// The flags that keep this machine out of the exe: the repo folder, cargo's registry and git checkouts and the
/// toolchain map to short fixed names in every embedded path (panic locations), and the exe names its PDB without a
/// folder. Whatever RUSTFLAGS the caller has stay.
pub fn release_rustflags(repo: &Path, existing: &str) -> String {
    let mut flags = Vec::new();
    if !existing.trim().is_empty() {
        flags.push(existing.trim().to_owned());
    }
    // The more specific maps last: rustc takes the last prefix that matches.
    if let Ok(profile) = std::env::var("USERPROFILE") {
        flags.push(format!("--remap-path-prefix={profile}=/user"));
    }
    if let Some(h) = rustup_home() {
        flags.push(format!("--remap-path-prefix={h}=/rustup"));
    }
    if let Some(h) = cargo_home() {
        flags.push(format!("--remap-path-prefix={h}=/cargo"));
    }
    if let Some(parent) = repo.parent().filter(|p| p.components().any(|c| matches!(c, std::path::Component::Normal(_)))) {
        flags.push(format!("--remap-path-prefix={}=/src", parent.display()));
    }
    flags.push(format!("--remap-path-prefix={}=/_", repo.display()));
    flags.push("-Ctarget-feature=+crt-static".to_owned());
    flags.push("-Clink-arg=/PDBALTPATH:Apex.pdb".to_owned());
    flags.join(" ")
}

fn build(rust: &Path, repo: &Path, target: &Path) -> Result<()> {
    let flags = release_rustflags(repo, &std::env::var("RUSTFLAGS").unwrap_or_default());
    println!("cargo build --release --locked -p apex (target {})", target.display());
    let status = Command::new("cargo")
        .args(["build", "--release", "--locked", "-p", "apex"])
        .current_dir(rust)
        .env("RUSTFLAGS", &flags)
        .env("CARGO_TARGET_DIR", target)
        .status()
        .context("running cargo")?;
    if !status.success() {
        bail!("cargo build failed ({status})");
    }
    Ok(())
}

/// `components.json` with the version and each file's size and SHA-256, written to `out_dir` as
/// `<release>.components.json` (never inside `stage`, so the release zip holds only the app's own bundle files).
/// Every file it names must be staged, and nothing else may be.
fn pack_manifest(components: &Path, stage: &Path, out_dir: &Path, version: &str) -> Result<PathBuf> {
    let text = std::fs::read_to_string(components).with_context(|| format!("reading {}", components.display()))?;
    let mut manifest: Value = serde_json::from_str(&text)?;
    let mut named = std::collections::BTreeSet::new();
    for component in manifest["components"].as_array_mut().context("components.json has no components")? {
        let id = component["id"].as_str().unwrap_or("?").to_owned();
        for file in component["files"].as_array_mut().into_iter().flatten() {
            let Some(path) = file["path"].as_str() else {
                bail!("{id}: a file entry is a glob; only paths are packed here");
            };
            let from = file["source"].as_str().unwrap_or(path).to_owned();
            let disk = stage.join(&from);
            if !disk.is_file() {
                bail!("{id}: {from} isn't in the release");
            }
            let bytes = std::fs::read(&disk)?;
            file["size"] = json!(bytes.len());
            file["sha256"] = json!(hex(&Sha256::digest(&bytes)));
            named.insert(from);
        }
    }
    manifest["version"] = json!(version);
    let release = manifest["release"].as_str().context("components.json has no release")?.to_owned();
    let extra: Vec<String> = files_under(stage)?.into_iter().filter(|f| !named.contains(f)).collect();
    if !extra.is_empty() {
        bail!("the release holds files no component names: {}", extra.join(", "));
    }
    std::fs::create_dir_all(out_dir)?;
    let path = out_dir.join(format!("{release}.components.json"));
    std::fs::write(&path, serde_json::to_string_pretty(&manifest)?)?;
    Ok(path)
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// Every file under `dir`, as `/`-separated paths relative to it.
fn files_under(dir: &Path) -> Result<Vec<String>> {
    fn walk(root: &Path, dir: &Path, out: &mut Vec<String>) -> Result<()> {
        for entry in std::fs::read_dir(dir)? {
            let path = entry?.path();
            if path.is_dir() {
                walk(root, &path, out)?;
            } else if let Ok(rel) = path.strip_prefix(root) {
                out.push(rel.to_string_lossy().replace('\\', "/"));
            }
        }
        Ok(())
    }
    let mut out = Vec::new();
    walk(dir, dir, &mut out)?;
    out.sort();
    Ok(out)
}

fn zip_files(zip_path: &Path, files: &[(String, PathBuf)]) -> Result<()> {
    use std::io::Write as _;
    let mut writer = zip::ZipWriter::new(std::fs::File::create(zip_path)?);
    let options = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
    for (name, disk) in files {
        writer.start_file(name, options)?;
        writer.write_all(&std::fs::read(disk)?)?;
    }
    writer.finish()?;
    Ok(())
}

fn zip_stage(stage: &Path, zip_path: &Path) -> Result<()> {
    let files: Vec<(String, PathBuf)> = files_under(stage)?.into_iter().map(|rel| (rel.clone(), stage.join(&rel))).collect();
    zip_files(zip_path, &files)
}

fn zip_entries(zip_path: &Path) -> Result<Vec<String>> {
    let archive = zip::ZipArchive::new(std::fs::File::open(zip_path)?)?;
    Ok(archive.file_names().map(str::to_owned).collect())
}

fn mb(path: &Path) -> f64 {
    std::fs::metadata(path).map_or(0., |m| m.len() as f64 / 1_048_576.)
}

/// `apex-setup.exe` from bo3mt-installer's Rust `bo3mt-setup` (`cargo xtask bundle`), carrying `zip_path`
/// (`apex-<version>-win-x64.zip`, holding only `bin/Apex.exe`) and `manifest` (`apex.components.json` beside it)
/// appended behind the `bo3mt.bundle/0` footer. Skipped, with a line, when bo3mt-installer isn't beside this repo.
fn build_setup(args: &[String], repo: &Path, out: &Path, zip_path: &Path, manifest: &Path, version: &str, publish: bool) -> Result<Option<PathBuf>> {
    let has_installer = |p: &Path| p.join("rust/Cargo.toml").is_file() && p.join("bundles/apex.json").is_file();
    let installer = flag_value(args, "--installer")
        .map(PathBuf::from)
        .filter(|p| has_installer(p))
        .or_else(|| {
            let parent = repo.parent()?;
            ["bo3mt-installer", "gscode-installer"].into_iter().map(|n| parent.join(n)).find(|p| has_installer(p))
        });
    let Some(installer) = installer else {
        if publish {
            bail!("--publish needs bo3mt-installer to build apex-setup.exe (pass --installer DIR, or --no-setup to skip)");
        }
        println!("setup: skipped, no bo3mt-installer (pass --installer DIR)");
        return Ok(None);
    };
    let installer_rust = installer.join("rust");
    let setup_target = installer_rust.join("target");
    let flags = release_rustflags(&installer, &std::env::var("RUSTFLAGS").unwrap_or_default())
        .replace("-Clink-arg=/PDBALTPATH:Apex.pdb", "-Clink-arg=/DEBUG:NONE");
    println!("setup: building bo3mt-setup.exe with {}", installer.display());
    let status = Command::new("cargo")
        .args(["build", "--release", "--locked", "-p", "gscode-setup", "--bin", "bo3mt-setup"])
        .current_dir(&installer_rust)
        .env("CARGO_TARGET_DIR", &setup_target)
        .env("RUSTFLAGS", &flags)
        .env("BO3MT_SETUP_ICON", "apex")
        .env("BO3MT_SETUP_PRODUCT", "Apex Setup")
        .env("BO3MT_SETUP_VERSION", version)
        .status()
        .context("running cargo build for bo3mt-setup")?;
    if !status.success() {
        bail!("building bo3mt-setup.exe failed ({status})");
    }
    let app_exe = setup_target.join("release/bo3mt-setup.exe");
    if !app_exe.is_file() {
        bail!("no bo3mt-setup.exe at {}", app_exe.display());
    }
    let work = std::env::temp_dir().join(format!("apex-release-{}", std::process::id()));
    std::fs::create_dir_all(&work)?;
    let release_zip = work.join(zip_path.file_name().context("zip has no file name")?);
    std::fs::copy(zip_path, &release_zip).with_context(|| format!("copying {}", zip_path.display()))?;
    let release_manifest = work.join(manifest.file_name().context("manifest has no file name")?);
    std::fs::copy(manifest, &release_manifest).with_context(|| format!("copying {}", manifest.display()))?;
    let output = Command::new("cargo")
        .args(["xtask", "bundle"])
        .arg(installer.join("bundles/apex.json"))
        .arg("--releases")
        .arg(&work)
        .arg("--app")
        .arg(&app_exe)
        .arg("--out")
        .arg(out)
        .current_dir(&installer_rust)
        .output()
        .context("running bo3mt-installer xtask bundle")?;
    std::fs::remove_dir_all(&work).ok();
    if !output.status.success() {
        bail!(
            "bo3mt-installer xtask bundle failed:\n{}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
    }
    let setup = out.join("apex-setup.exe");
    println!("{}  {:.1} MB (bo3mt-setup {:.1} MB + zip {:.1} MB)", setup.display(), mb(&setup), mb(&app_exe), mb(zip_path));
    Ok(Some(setup))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ap_shots_76_the_version_is_read_from_the_package_table() {
        let toml = "[package]\nname = \"apex\"\nversion = \"0.5.0\"\n\n[dependencies]\nversion = \"9.9.9\"\n";
        assert_eq!(version_in(toml).as_deref(), Some("0.5.0"));
        assert_eq!(version_in("[package]\nversion.workspace = true\n"), None);
        assert_eq!(version_in("[package]\nversion = \"0.5\"\n"), None);
    }

    #[test]
    fn ap_shots_76_the_apex_crate_version_sorts_after_the_csharp_apps_last() {
        let v = crate_version(&rust_root().join("crates/apex/Cargo.toml")).unwrap_or_default();
        let parts: Vec<u32> = v.split('.').filter_map(|p| p.parse().ok()).collect();
        assert!(parts > vec![0, 4, 4], "{v} does not sort after 0.4.4");
    }

    #[test]
    fn ap_shots_76_the_release_flags_remap_the_repo_and_hide_the_pdb_folder() {
        let flags = release_rustflags(Path::new("J:\\Github\\apex-public"), "-Ctarget-cpu=native");
        assert!(flags.starts_with("-Ctarget-cpu=native "));
        assert!(flags.contains("--remap-path-prefix=J:\\Github\\apex-public=/_"));
        assert!(flags.ends_with("-Clink-arg=/PDBALTPATH:Apex.pdb"));
    }

    #[test]
    fn ap_shots_76_the_packed_manifest_hashes_the_staged_exe_and_refuses_strays() {
        let dir = std::env::temp_dir().join(format!("apex-xtask-{}", std::process::id()));
        let stage = dir.join("stage");
        std::fs::create_dir_all(stage.join("bin")).unwrap_or_default();
        std::fs::write(stage.join("bin/Apex.exe"), b"exe").unwrap_or_default();
        let components = dir.join("components.json");
        std::fs::write(
            &components,
            r#"{"release":"apex","components":[{"id":"apex","files":[{"path":"bin/asseteditor_modtools.exe","source":"bin/Apex.exe"}]}]}"#,
        )
        .unwrap_or_default();
        let written = pack_manifest(&components, &stage, &dir, "1.0.0").unwrap_or_default();
        assert_eq!(written, dir.join("apex.components.json"));
        assert_eq!(files_under(&stage).unwrap_or_default(), ["bin/Apex.exe"], "manifest stays outside the zip stage");
        let text = std::fs::read_to_string(&written).unwrap_or_default();
        assert!(text.contains("\"version\": \"1.0.0\""), "{text}");
        assert!(text.contains("\"size\": 3"), "{text}");
        assert!(text.contains(&hex(&Sha256::digest(b"exe"))), "{text}");
        // A stray file inside stage is refused.
        std::fs::write(stage.join("stray.txt"), b"x").unwrap_or_default();
        assert!(pack_manifest(&components, &stage, &dir, "1.0.0").is_err());
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn ap_shots_76_the_real_components_json_packs_as_bo3mt_components_1_with_its_capability() {
        let dir = std::env::temp_dir().join(format!("apex-xtask-real-{}", std::process::id()));
        let stage = dir.join("stage");
        std::fs::create_dir_all(stage.join("bin")).unwrap_or_default();
        std::fs::write(stage.join("bin/Apex.exe"), b"exe").unwrap_or_default();
        let written = pack_manifest(&repo_root().join("components.json"), &stage, &dir, "1.0.0");
        let stage_files = files_under(&stage).unwrap_or_default();
        let packed: Value = written
            .ok()
            .and_then(|p| std::fs::read_to_string(p).ok())
            .and_then(|t| serde_json::from_str(&t).ok())
            .unwrap_or_default();
        std::fs::remove_dir_all(&dir).ok();
        assert_eq!(stage_files, ["bin/Apex.exe"]);
        assert_eq!(packed["schema"], "bo3mt.components/1");
        assert_eq!(packed["release"], "apex");
        assert_eq!(packed["version"], "1.0.0");
        let apex = &packed["components"][0];
        assert_eq!(apex["provides"], json!(["editor.apex-ext@1"]));
        // Both modes' entries hash the one staged exe.
        for file in apex["files"].as_array().into_iter().flatten() {
            assert_eq!(file["size"], 3, "{file}");
            assert_eq!(file["sha256"], hex(&Sha256::digest(b"exe")), "{file}");
        }
    }
}
