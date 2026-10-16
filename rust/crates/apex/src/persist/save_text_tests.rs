use std::path::PathBuf;

use ap_files::{FileResult, SaveResult, SaveStatus};
use ap_gdt::edits::{AssetConflict, AssetConflictKind, KeyConflict};
use ap_model::plan::{FilePlan, FileTarget, SavePlan};

use super::*;
use crate::persist::test_store::store;

fn result(path: &str, status: SaveStatus, message: &str) -> FileResult {
    FileResult {
        path: PathBuf::from(path),
        status,
        message: message.into(),
        detail: None,
        stamp: None,
        backup_path: None,
        replaced: false,
        removed: false,
        changed_on_disk: false,
        conflicts: Vec::new(),
        problems: Vec::new(),
        splice: None,
    }
}

fn plan(targets: Vec<(FileTarget, &str)>) -> SavePlan {
    SavePlan {
        files: targets
            .into_iter()
            .map(|(target, path)| FilePlan {
                target,
                path: path.into(),
                expected: None,
                edits: Vec::new(),
                tags: Vec::new(),
                snapshots: Vec::new(),
            })
            .collect(),
        problems: Vec::new(),
    }
}

#[test]
fn ap_save_02_saved_lines() {
    assert_eq!(saved_text(1, 1, &[("a.gdt".into(), false)]), "Saved 1 asset in 1 GDT");
    assert_eq!(saved_text(3, 2, &[("a.gdt".into(), false), ("b.gdt".into(), false)]), "Saved 3 assets in 2 GDTs");
    // A .gdtx written is named: the .gdt first.
    assert_eq!(saved_text(1, 1, &[("a.gdtx".into(), true), ("a.gdt".into(), false)]), "Saved a.gdt and a.gdtx");
    assert_eq!(saved_text(1, 1, &[("a.gdtx".into(), true)]), "Saved a.gdtx");
    let three = [("a.gdtx".into(), true), ("a.gdt".into(), false), ("b.gdtx".into(), true)];
    assert_eq!(saved_text(4, 2, &three), "Saved 4 assets: 1 GDT and 2 .gdtx files");
}

#[test]
fn ap_save_02_resolution_prefix() {
    assert_eq!(with_resolution(None, None), NOTHING_TO_SAVE);
    assert_eq!(with_resolution(Some("Took the file's version of a".into()), None), "Took the file's version of a. Nothing else to save.");
    assert_eq!(
        with_resolution(Some("Took the file's version of a".into()), Some("Saved 1 asset in 1 GDT".into())),
        "Took the file's version of a. Saved 1 asset in 1 GDT"
    );
    assert_eq!(resolution(&["a".into(), "b".into(), "c".into()], &[]).as_deref(), Some("Took the file's version of a, b and 1 more"));
    assert_eq!(resolution(&[], &["x".into()]).as_deref(), Some("Kept x as the file has it (not deleted)"));
}

#[test]
fn ap_save_15_a_locked_file_after_another_saved_is_a_partial_banner_with_retry() {
    let s = store();
    let (a, b) = (s.find_gdt("source_data/a.gdt").unwrap(), s.find_gdt("source_data/b.gdt").unwrap());
    let p = plan(vec![(FileTarget::Gdt(a), r"C:\bo3\source_data\a.gdt"), (FileTarget::Gdt(b), r"C:\bo3\source_data\b.gdt")]);
    let r = SaveResult {
        files: vec![
            result(r"C:\bo3\source_data\a.gdt", SaveStatus::Saved, "Saved a.gdt."),
            result(r"C:\bo3\source_data\b.gdt", SaveStatus::Locked, "b.gdt is in use by another program."),
        ],
    };
    let report = report(&p, &r, 1);
    assert_eq!(report.line.as_deref(), Some("Saved 1 asset in 1 GDT. Not saved: b.gdt"));
    let alert = report.alert.unwrap();
    assert_eq!(alert.text, "Saved a.gdt, but not all: b.gdt is in use by another program.");
    assert!(alert.retry);
}

#[test]
fn ap_save_21_a_changed_file_opens_the_dialog_and_says_so() {
    let s = store();
    let a = s.find_gdt("source_data/a.gdt").unwrap();
    let p = plan(vec![(FileTarget::Gdt(a), r"C:\bo3\source_data\a.gdt")]);
    let mut f = result(r"C:\bo3\source_data\a.gdt", SaveStatus::Conflict, "a.gdt changed on disk since Apex read it.");
    f.changed_on_disk = true;
    f.conflicts.push(AssetConflict {
        edit: 0,
        asset: "gun".into(),
        kind: AssetConflictKind::ValuesChanged,
        keys: vec![KeyConflict { key: "damage".into(), was: Some("40".into()), on_disk: Some("50".into()), mine: Some("45".into()) }],
    });
    let r = SaveResult { files: vec![f] };
    let report = report(&p, &r, 0);
    assert_eq!(report.line.as_deref(), Some("Not saved: a.gdt changed on disk"));
    assert_eq!(report.conflicts, vec![0]);
    let item = conflict_item("a.gdt", &r.files[0].conflicts[0], "gun", None, true);
    assert_eq!(item.lines, vec!["damage · yours 45 · file 50 (was 40)".to_owned()]);
    assert!(item.can_choose && item.keep_mine);
    assert_eq!(
        conflict_summary(&[&r.files[0]], 1),
        "a.gdt changed on disk since Apex read it. For each asset below, keep your version or take the file's."
    );
    // A name clash can't be chosen, so Save waits.
    let clash = AssetConflict { edit: 0, asset: "gun".into(), kind: AssetConflictKind::NameTaken, keys: Vec::new() };
    let clash = conflict_item("a.gdt", &clash, "gun2", None, true);
    assert_eq!(clash.what, "The file already has an asset named gun2. Rename yours, then save.");
    assert!(!can_resolve(&[&r.files[0]], &[item, clash]));
}

#[test]
fn ap_save_21_a_new_gdt_whose_file_exists_is_a_banner_not_a_dialog() {
    let s = store();
    let a = s.find_gdt("source_data/a.gdt").unwrap();
    let p = plan(vec![(FileTarget::Gdt(a), r"C:\bo3\source_data\a.gdt")]);
    let msg = "a.gdt already exists on disk, so Apex didn't overwrite it with the new GDT.";
    let r = SaveResult { files: vec![result(r"C:\bo3\source_data\a.gdt", SaveStatus::Conflict, msg)] };
    let report = report(&p, &r, 0);
    assert!(report.conflicts.is_empty());
    assert_eq!(report.line.as_deref(), Some(NOT_SAVED));
    assert_eq!(report.alert.unwrap().text, msg);
}
