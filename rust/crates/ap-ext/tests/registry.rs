//! The merge with each type's deffile schema and the startup notices (Apex.Shots' ExtensionChecks and RecordChecks
//! merge parts), and the consumer probe (ConsumerChecks).

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, reason = "a test fails by panicking")]

mod common;

use std::path::Path;
use std::sync::Arc;

use ap_ext::consumer::{ConsumerProbe, ConsumerState, MAX_FILE_BYTES};
use ap_ext::manifest::{Consumer, Problem};
use ap_ext::registry::{self, Registry, startup_notices};
use common::*;

#[test]
fn ap_ext_04_deffile_keys_stay_the_deffiles_and_the_first_extension_keeps_a_shared_key() {
    let registry = Registry::load(&group("clash"));
    let weapon = schema("weapon", &["damage", "clipSize", "displayName"]);
    let merged = registry.for_type(&weapon);
    let keys: Vec<&str> = merged.iter().flat_map(|m| m.fields()).map(|f| f.def.key.as_str()).collect();
    let d = registry.diagnostics();
    assert!(!keys.contains(&"damage") && keys.contains(&"clOwn"));
    assert!(d.iter().any(|x| x.extension == "clash"
        && x.problem == Problem::Skipped
        && x.message.starts_with("damage is a weapon key")));
    let wt = merged.iter().find(|m| m.id() == "weapon-tech").unwrap();
    assert!(wt.fields().all(|f| f.def.key != "wtFireTimeMs"));
    assert!(merged.iter().find(|m| m.id() == "clash").unwrap().fields().any(|f| f.def.key == "wtFireTimeMs"));
    assert!(
        d.iter()
            .any(|x| x.extension == "weapon-tech" && x.message.starts_with("wtFireTimeMs is also a field of clash"))
    );
    assert!(merged.iter().all(|m| m.id() != "flagclash"));
    assert!(d.iter().any(|x| x.extension == "flagclash" && x.problem == Problem::Disabled));
    assert!(Arc::ptr_eq(&merged, &registry.for_type(&weapon)), "a merge is remembered");
    assert!(registry.for_type(&schema("weaponcamo", &[])).is_empty());
    // A list whose keys a deffile holds is left out of that type; the first extension (by id) keeps a stem.
    let other = merged.iter().find(|m| m.id() == "zz-other").unwrap();
    assert_eq!(other.records().map(|r| r.def.key.as_str()).collect::<Vec<_>>(), ["tsSlot#"]);
    assert_eq!(wt.records().count(), 2);
    let test = registry.for_type(&schema("testweapon", &["tsSlot1"]));
    assert!(test.iter().all(|x| x.records().all(|r| r.def.key != "tsSlot#")));
    let all = registry.diagnostics().iter().map(|x| x.to_string()).collect::<Vec<_>>().join(" | ");
    assert!(
        all.contains("tsSlot# would hold tsSlot1, a testweapon key")
            && all.contains("wtKick#'s keys are also weapon-tech's wtKick#")
    );
    // Merged again for a new schema of the type (the live deffiles replace the mock), the same line is said once.
    let again = schema("weapon", &["damage", "clipSize", "displayName"]);
    let before = registry.diagnostics().len();
    registry.for_type(&again);
    assert_eq!(registry.diagnostics().len(), before);
}

#[test]
fn ap_ext_03_startup_notices_one_per_extension() {
    let loaded = ap_ext::loader::load_all(&group("tolerance"));
    let notices = startup_notices(&loaded.diagnostics);
    let broken = notices.iter().find(|n| n.text.contains("broken")).unwrap();
    assert_eq!(broken.text, "The broken extension: its extension.json isn't valid JSON, so it was left out.");
    assert!(broken.detail.as_deref().unwrap().starts_with("line "));
    let parts = notices.iter().find(|n| n.text.contains("parts")).unwrap();
    assert_eq!(parts.text, "Apex left out 7 parts of the parts extension. Hover for what and why.");
    assert!(notices.iter().all(|n| !n.text.contains("newer")), "notes aren't announced");
    let orphan =
        registry::orphan_notice(&[("ar_ak47_h1.gdt".into(), "ghost_gun".into(), "weapon-tech".into())]).unwrap();
    assert_eq!(
        orphan.text,
        "ar_ak47_h1.gdtx has weapon-tech data for ghost_gun, which isn't in ar_ak47_h1.gdt (renamed or deleted outside Apex?). Apex keeps it as it is."
    );
    assert_eq!(orphan.detail.as_deref(), Some("ar_ak47_h1.gdtx: ghost_gun (weapon-tech)"));
    assert_eq!(registry::directory(Some(r"D:\ext"), Path::new(r"C:\AppData")), Path::new(r"D:\ext"));
    let data = Path::new(r"C:\AppData");
    assert_eq!(registry::directory_named(None, data, "Apex"), Path::new(r"C:\AppData\Apex\extensions"));
    assert_eq!(registry::directory_named(None, data, "Apex-dev"), Path::new(r"C:\AppData\Apex-dev\extensions"));
    assert_eq!(registry::directory(None, data), Path::new(r"C:\AppData\Apex-dev\extensions"), "a test build is a dev build");
    assert_eq!(registry::directory_named(Some(r"D:\x"), data, "Apex"), Path::new(r"D:\x"));
}

#[test]
fn ap_ext_08_the_consumer_probe() {
    const MARKER: &str = "generated:apex-gdtx";
    let probe = ConsumerProbe::new();
    let good = Consumer { alternate_file: None, file: "bin/hook.dll".into(), contains: MARKER.into() };
    let root = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(root.path().join("bin")).unwrap();
    let hook = root.path().join("bin").join("hook.dll");
    let alternate = Consumer { alternate_file: Some("bin/dragon.exe".into()), ..good.clone() };
    std::fs::write(root.path().join("bin/dragon.exe"), []).unwrap();
    assert_eq!(probe.evaluate(&alternate, Some(root.path())), ConsumerState::Present);
    assert_eq!(probe.evaluate(&good, None), ConsumerState::Unknown);
    assert_eq!(probe.evaluate(&good, Some(&root.path().join("nope"))), ConsumerState::Unknown);
    assert_eq!(probe.evaluate(&good, Some(root.path())), ConsumerState::Missing);
    std::fs::write(&hook, [1, 2, 3, 4]).unwrap();
    assert_eq!(probe.evaluate(&good, Some(root.path())), ConsumerState::Missing);
    let mut marked = vec![0u8; 4096];
    marked[1000..1000 + MARKER.len()].copy_from_slice(MARKER.as_bytes());
    std::fs::write(&hook, &marked).unwrap();
    assert_eq!(probe.evaluate(&good, Some(root.path())), ConsumerState::Present);
    let loaded = ap_ext::loader::load_all(&group("members"));
    let m = loaded.manifests.iter().find(|m| m.id == "c-good").unwrap();
    let plain = loaded.manifests.iter().find(|m| m.id == "c-none").unwrap();
    assert_eq!(probe.notice_for(plain, Some(root.path())), Some("Not installed."));
    std::fs::create_dir_all(root.path().join("bin")).unwrap();
    assert_eq!(probe.notice_for(m, Some(root.path())), None, "the tool is there: the notice goes");
    std::fs::write(&hook, vec![0u8; 4097]).unwrap();
    assert_eq!(probe.evaluate(&good, Some(root.path())), ConsumerState::Missing, "a changed file is read again");
    assert_eq!(probe.notice_for(m, Some(root.path())), Some("Not installed."));
    let mut big = vec![0u8; usize::try_from(MAX_FILE_BYTES).unwrap() + 1];
    big[10..10 + MARKER.len()].copy_from_slice(MARKER.as_bytes());
    std::fs::write(&hook, &big).unwrap();
    assert_eq!(probe.evaluate(&good, Some(root.path())), ConsumerState::Unknown, "a file over the cap isn't read");
    assert_eq!(
        probe.evaluate(&Consumer { alternate_file: None, file: "../outside.dll".into(), contains: "a".into() }, Some(root.path())),
        ConsumerState::Unknown
    );
    probe.reset();
}
