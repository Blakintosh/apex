//! The save plan: what each file gets, in what order, what stops a save, and what a commit does to the session.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, reason = "tests")]

mod model_support;

use std::path::Path;

use ap_gdt::stamp::Stamp;
use ap_model::plan::{EditTag, FileOutcome, FileStatus, FileTarget};
use ap_model::store::ExtensionWrite;
use ap_model::store::GdtLoad;
use model_support::*;

fn root_path() -> Option<&'static Path> {
    Some(Path::new(ROOT))
}

fn file() -> String {
    gdt(&[root("gun", "weapon", &[("damage", "30"), ("clip", "10")]), derived("kid", "gun", &[("clip", "12")])]
        .concat())
}

#[test]
fn ap_save_20_an_existing_asset_is_saved_as_its_delta() {
    let (mut store, disk, _) = session(&[("source_data/w.gdt", &file())]);
    let gun = id(&store, "gun");
    store.values(id(&store, "kid")); // viewed, not edited: not in the plan
    store.set_value(gun, "damage", Some("31"), false, t(0));
    store.set_value(gun, "clip", None, false, t(1));
    let plan = store.plan_save(root_path(), &[]);
    assert_eq!(plan.files.len(), 1);
    let f = &plan.files[0];
    assert_eq!(f.path, path_of("source_data/w.gdt"));
    assert_eq!(f.expected, Some(Stamp::of(file().as_bytes())));
    assert_eq!(f.edits.len(), 1);
    let set = f.edits[0].set.as_ref().unwrap();
    assert_eq!(set.get("damage"), Some(&Some("31".to_owned())));
    assert_eq!(set.get("clip"), Some(&None));
    assert_eq!(f.edits[0].baseline.as_ref().unwrap().get("damage").map(String::as_str), Some("30"));
    assert_eq!(f.tags, vec![EditTag::Record(gun)]);
    save_all(&mut store, &disk);
    let text = disk.text("source_data/w.gdt");
    assert!(text.contains("\"damage\" \"31\"") && !text.contains("\"clip\" \"10\""));
}

#[test]
fn ap_save_fix_the_change_mark_and_the_plan_agree() {
    let (mut store, disk, _) = session(&[("source_data/w.gdt", &file())]);
    store.set_schema(schema("weapon", &[("damage", "0"), ("range", "500"), ("clip", "0")]));
    let gun = id(&store, "gun");
    // 0.4.4: no change shown, but written.
    store.set_value(gun, "damage", Some("30.0"), false, t(0));
    assert_eq!(store.change_count(gun), 1);
    let plan = store.plan_save(root_path(), &[]);
    assert_eq!(plan.files[0].edits[0].set.as_ref().unwrap().get("damage"), Some(&Some("30.0".to_owned())));
    store.undo_record(gun, t(1));
    // A root key set to exactly its default where the file had none: neither shown nor written.
    store.set_value(gun, "range", Some("500"), false, t(2));
    assert_eq!(store.change_count(gun), 0);
    assert!(store.plan_save(root_path(), &[]).is_empty());
    // Spelled differently, it is a change, and written.
    store.set_value(gun, "range", Some("500.0"), false, t(3));
    assert_eq!(store.change_count(gun), 1);
    assert_eq!(store.changes(gun)[0].key, "range");
    save_all(&mut store, &disk);
    assert!(disk.text("source_data/w.gdt").contains("\"range\" \"500.0\""));
    assert_eq!(store.change_count(gun), 0);
}

#[test]
fn ap_save_07_a_new_asset_is_written_whole_and_a_new_gdt_is_created() {
    let (mut store, disk, _) = session(&[("source_data/w.gdt", &file())]);
    store.set_schema(schema("weapon", &[("damage", "0"), ("range", "500")]));
    let g = store.create_gdt("fresh", true).unwrap();
    let new = store.create_asset("pistol", "weapon", g).unwrap();
    let plan = store.plan_save(root_path(), &[]);
    let f = plan.files.iter().find(|f| f.target == FileTarget::Gdt(g)).unwrap();
    assert!(f.is_new_file());
    assert_eq!(f.path, path_of("source_data/fresh.gdt"));
    assert_eq!(f.edits[0].full.as_ref().unwrap().len(), 2);
    let commit = save_all(&mut store, &disk);
    assert_eq!(commit.saved, vec![new]);
    let text = disk.text("source_data/fresh.gdt");
    assert!(text.contains("\"pistol\" ( \"weapon.gdf\" )") && text.contains("\"range\" \"500\""), "{text}");
    assert!(!store.gdt(g).is_created());
    assert!(store.ops().is_empty());
    assert_eq!(store.session_change_count(), 0);
    assert!(store.record(new).disk().is_some());
}

#[test]
fn ap_brw_36_an_empty_new_gdt_is_still_written() {
    let (mut store, disk, _) = session(&[("source_data/w.gdt", &file())]);
    let g = store.create_gdt("empty", true).unwrap();
    let plan = store.plan_save(root_path(), &[]);
    assert_eq!(plan.files.len(), 1);
    assert!(plan.files[0].edits.is_empty());
    save_all(&mut store, &disk);
    assert_eq!(disk.text("source_data/empty.gdt"), "{\r\n}\r\n");
    assert!(store.gdt(g).path().is_some());
}

#[test]
fn ap_save_13_extension_data_is_planned_before_any_gdt() {
    let (mut store, disk, g) = session(&[("source_data/w.gdt", &file())]);
    let gun = id(&store, "gun");
    store.set_value(gun, "damage", Some("1"), false, t(0));
    store.set_extension_value(gun, ExtensionWrite::new("weapon-tech", "wtKick1", Some("1,2")), false, t(1)).unwrap();
    let plan = store.plan_save(root_path(), &[]);
    assert_eq!(
        plan.files.iter().map(|f| f.target).collect::<Vec<_>>(),
        vec![FileTarget::Sidecar(g[0]), FileTarget::Gdt(g[0])]
    );
    assert_eq!(plan.files[0].path, path_of("source_data/w.gdtx"));
    assert!(plan.files[0].is_new_file());
    save_all(&mut store, &disk);
    assert!(disk.text("source_data/w.gdtx").contains("\"gun\" ( \"weapon-tech\" )"));
    assert_eq!(store.change_count(gun), 0);
    // Emptied again: the file goes with its last block.
    store.set_extension_value(gun, ExtensionWrite::new("weapon-tech", "wtKick1", None), false, t(2)).unwrap();
    assert_eq!(store.change_count(gun), 1);
    save_all(&mut store, &disk);
    assert!(!disk.has("source_data/w.gdtx"));
    assert!(store.gdt(g[0]).sidecar().is_none());
}

#[test]
fn ap_ext_11_a_core_key_in_extension_data_is_a_planning_problem() {
    let side = gdt(&block("gun", "weapon-tech", &[("damage", "5")]));
    let (mut store, _, _) = session(&[("source_data/w.gdt", &file()), ("source_data/w.gdtx", &side)]);
    let gun = id(&store, "gun");
    store.set_extension_value(gun, ExtensionWrite::new("weapon-tech", "damage", Some("6")), false, t(0)).unwrap();
    store.set_schema(schema("weapon", &[("damage", "0")]));
    let plan = store.plan_save(root_path(), &[]);
    assert_eq!(plan.problems, vec!["gun: damage is a weapon key, so it belongs in w.gdt, not in its extension data."]);
}

#[test]
fn ap_save_01_planning_problems_name_the_file() {
    let disk = Disk::default();
    let mut store = ap_model::store::AssetStore::new(std::sync::Arc::new(disk.clone()), enc());
    let ids = store.add_gdts(vec![
        GdtLoad {
            name: "source_data/bad.gdt".into(),
            path: Some(path_of("source_data/bad.gdt")),
            ..GdtLoad::default()
        },
        GdtLoad { name: "sample.gdt".into(), ..GdtLoad::default() },
    ]);
    store.create_asset("a", "weapon", ids[0]).unwrap();
    store.create_asset("b", "weapon", ids[1]).unwrap();
    let plan = store.plan_save(None, &[]);
    assert_eq!(
        plan.problems,
        vec![
            "Apex couldn't read bad.gdt when it loaded, so it won't write to it.",
            "sample.gdt is sample data: there is no GDT file to save it to."
        ]
    );
}

#[test]
fn ap_save_22_a_delete_carries_what_apex_read() {
    let (mut store, _, _) = session(&[("source_data/w.gdt", &file())]);
    let kid = id(&store, "kid");
    store.delete(kid, t(0)).unwrap();
    let plan = store.plan_save(root_path(), &[]);
    let e = &plan.files[0].edits[0];
    assert!(e.delete);
    assert_eq!(e.baseline.as_ref().unwrap().get("clip").map(String::as_str), Some("12"));
    // Keep mine skips the check.
    let plan = store.plan_save(root_path(), &[EditTag::Record(kid)]);
    assert!(plan.files[0].edits[0].baseline.is_none());
}

#[test]
fn ap_save_23_a_key_edited_while_the_save_runs_keeps_its_newer_value() {
    let (mut store, disk, _) = session(&[("source_data/w.gdt", &file())]);
    let gun = id(&store, "gun");
    store.set_value(gun, "damage", Some("31"), false, t(0));
    store.set_value(gun, "clip", Some("11"), false, t(1));
    let plan = store.plan_save(root_path(), &[]);
    // Typed while the save ran.
    store.set_value(gun, "clip", Some("99"), false, t(2));
    save(&mut store, &disk, &plan);
    assert_eq!(store.value(gun, "clip"), Some("99"));
    assert_eq!(store.value(gun, "damage"), Some("31"));
    assert_eq!(store.change_count(gun), 1, "clip is still changed against what was saved");
    assert_eq!(store.changes(gun)[0].was.as_deref(), Some("11"));
}

#[test]
fn ap_save_24_after_a_save_records_point_at_their_new_offsets() {
    let text = gdt(&[root("a", "weapon", &[("k", "1")]), root("b", "weapon", &[("k", "2")])].concat());
    let (mut store, disk, g) = session(&[("source_data/w.gdt", &text)]);
    let (a, b) = (id(&store, "a"), id(&store, "b"));
    store.set_value(a, "k", Some("a much longer value than before"), false, t(0));
    let before = store.record(b).disk().unwrap().body_offset;
    save_all(&mut store, &disk);
    let after = store.record(b).disk().unwrap().body_offset;
    assert!(after > before);
    assert_eq!(store.gdt(g[0]).stamp(), Some(Stamp::of(disk.text("source_data/w.gdt").as_bytes())));
    // b was never read; it reads correctly from its new place.
    assert_eq!(store.value(b, "k"), Some("2"));
    assert!(!store.record(a).has_session_edits());
}

#[test]
fn ap_save_13_a_file_that_wasnt_saved_keeps_its_edits() {
    let (mut store, _, _) = session(&[("source_data/w.gdt", &file())]);
    let gun = id(&store, "gun");
    store.set_value(gun, "damage", Some("31"), false, t(0));
    let plan = store.plan_save(root_path(), &[]);
    let commit = store
        .commit_save(&plan, &[FileOutcome { status: FileStatus::NotSaved, stamp: None, splice: None, removed: false }]);
    assert!(commit.written.is_empty());
    assert_eq!(store.change_count(gun), 1);
}

#[test]
fn ap_brw_38_a_rename_is_saved_and_leaves_the_session() {
    let (mut store, disk, _) = session(&[("source_data/w.gdt", &file())]);
    let gun = id(&store, "gun");
    store.rename(gun, "rifle", &[]).unwrap();
    assert_eq!(store.session_change_count(), 1);
    save_all(&mut store, &disk);
    let text = disk.text("source_data/w.gdt");
    assert!(text.contains("\"rifle\" ( \"weapon.gdf\" )") && text.contains("\"kid\" [ \"rifle\" ]"), "{text}");
    assert!(store.ops().is_empty());
    assert_eq!(store.session_change_count(), 0);
}
