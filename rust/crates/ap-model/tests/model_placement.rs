//! Paste, move, derive, underive and delete, their undo, and what a save does to them.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, reason = "tests")]

mod model_support;

use ap_model::placement::Stepped;
use ap_model::store::OpKind;
use model_support::*;

fn two() -> Vec<(&'static str, String)> {
    vec![
        (
            "source_data/a.gdt",
            gdt(&[root("gun", "weapon", &[("damage", "30")]), derived("gun_up", "gun", &[("damage", "40")])].concat()),
        ),
        ("source_data/b.gdt", gdt(&root("other", "weapon", &[("damage", "1")]))),
        ("source_data/c.gdt", gdt(&root("third", "weapon", &[("damage", "2")]))),
    ]
}

fn open(files: &[(&'static str, String)]) -> (ap_model::store::AssetStore, Disk, Vec<ap_model::record::GdtId>) {
    let refs: Vec<(&str, &str)> = files.iter().map(|(n, s)| (*n, s.as_str())).collect();
    session(&refs)
}

#[test]
fn ap_brw_39_a_move_keeps_the_record_and_leaves_a_ghost_the_save_deletes() {
    let (mut store, disk, g) = open(&two());
    let gun_up = id(&store, "gun_up");
    assert_eq!(store.move_into(&[gun_up], g[1], t(0)).unwrap(), "Moved gun_up to b");
    assert_eq!(store.record(gun_up).gdt(), g[1]);
    assert!(store.record(gun_up).is_new(), "new to its GDT: written whole");
    let ghost = store.ops().iter().find_map(|o| match &o.kind {
        OpKind::Move { ghost: Some(gh), .. } => Some(gh.clone()),
        _ => None,
    });
    assert_eq!(ghost.unwrap().gdt, g[0]);
    let plan = store.plan_save(Some(std::path::Path::new(ROOT)), &[]);
    assert_eq!(plan.files.len(), 2);
    save_all(&mut store, &disk);
    assert!(!disk.text("source_data/a.gdt").contains("gun_up"));
    assert!(disk.text("source_data/b.gdt").contains("\"gun_up\" [ \"gun\" ]"));
    assert!(store.ops().is_empty());
    assert!(!store.record(gun_up).is_new());
}

#[test]
fn ap_brw_39_moving_back_to_the_file_that_holds_it_cancels_the_move() {
    let (mut store, disk, g) = open(&two());
    let gun = id(&store, "gun");
    let disk_ref = store.record(gun).disk().cloned();
    store.move_into(&[gun], g[1], t(0)).unwrap();
    store.move_into(&[gun], g[0], t(1)).unwrap();
    assert!(store.ops().is_empty(), "the moves cancel out");
    assert_eq!(store.record(gun).disk().cloned(), disk_ref);
    assert!(store.plan_save(Some(std::path::Path::new(ROOT)), &[]).is_empty());
    // Undoing the cancel puts the first move back.
    assert!(matches!(store.undo(None, false, t(2)), Stepped::Placement { .. }));
    assert_eq!(store.record(gun).gdt(), g[1]);
    assert_eq!(store.ops().len(), 1);
    store.undo(None, false, t(3));
    assert_eq!(store.record(gun).gdt(), g[0]);
    assert!(store.ops().is_empty());
    let _ = disk;
}

#[test]
fn ap_brw_39_a_move_into_a_gdt_holding_that_name_is_refused() {
    let mut files = two();
    files[1].1 = gdt(&[root("other", "weapon", &[]), root("GUN", "weapon", &[])].concat());
    let (mut store, _, g) = open(&files);
    let gun = store.find_in_gdt(g[0], "gun").unwrap();
    assert_eq!(
        store.move_into(&[gun], g[1], t(0)),
        Err("Can't move gun: b already has an asset by that name. Rename one of them first.".into())
    );
    let other = id(&store, "other");
    assert_eq!(store.move_into(&[other], g[1], t(0)), Err("other is already in b".into()));
}

#[test]
fn ap_brw_37_copy_into_another_gdt_brings_values_and_extension_data() {
    let mut files = two();
    files.push(("source_data/a.gdtx", gdt(&block("gun", "weapon-tech", &[("k", "1")]))));
    let (mut store, _, g) = open(&files);
    let gun = id(&store, "gun");
    let (copies, status) = store.copy_into(&[gun], g[2], t(0));
    assert_eq!(status, "Copied gun into c as gun_copy");
    let c = copies[0];
    assert_eq!(store.value(c, "damage"), Some("30"));
    assert_eq!(store.extension_value(c, "weapon-tech", "k").as_deref(), Some("1"));
    assert_eq!(store.change_count(c), 0, "a copy starts unchanged");
    match store.undo(None, false, t(1)) {
        Stepped::Placement { text, .. } => assert_eq!(text, "Removed the copy gun_copy"),
        other => panic!("{other:?}"),
    }
    assert!(store.find("gun_copy").is_none());
    assert!(store.gdt(g[2]).sidecar().is_none());
}

#[test]
fn ap_brw_40_derive_then_underive_writes_effective_values_and_undoes_in_one_step() {
    let (mut store, disk, g) = open(&two());
    store.set_schema(schema("weapon", &[("damage", "0"), ("range", "500")]));
    let gun_up = id(&store, "gun_up");
    let (d, status) = store.derive(gun_up, t(0)).unwrap();
    assert_eq!(status, "Derived gun_up_derived from gun_up. F2 renames it.");
    assert_eq!(store.record(d).parent(), Some("gun_up"));
    assert!(store.values(d).is_empty());
    store.underive(d, t(1)).unwrap();
    assert_eq!(store.record(d).parent(), None);
    assert_eq!(store.value(d, "damage"), Some("40"));
    assert_eq!(store.value(d, "range"), Some("500"));
    store.undo(None, false, t(2));
    assert_eq!(store.record(d).parent(), Some("gun_up"));
    assert!(store.values(d).is_empty());
    // Underive a saved asset: the save swaps its header.
    store.underive(gun_up, t(3)).unwrap();
    save_all(&mut store, &disk);
    let a = disk.text("source_data/a.gdt");
    assert!(a.contains("\"gun_up\" ( \"weapon.gdf\" )"), "{a}");
    let _ = g;
}

#[test]
fn ap_brw_40_derive_from_an_unknown_type_is_refused() {
    let files = vec![("source_data/a.gdt", gdt(&derived("lost", "nowhere", &[])))];
    let (mut store, _, _) = open(&files);
    let lost = id(&store, "lost");
    assert_eq!(
        store.derive(lost, t(0)).unwrap_err(),
        "Can't derive from lost: Apex doesn't know its type, because its parent isn't in any loaded GDT."
    );
    assert_eq!(
        store.underive(lost, t(0)).unwrap_err(),
        "Can't underive lost: its parent nowhere isn't in any loaded GDT, so Apex can't read what it inherits."
    );
}

#[test]
fn ap_brw_41_delete_is_one_step_and_restores_values_and_extension_data() {
    let mut files = two();
    files.push(("source_data/b.gdtx", gdt(&block("other", "weapon-tech", &[("k", "1")]))));
    let (mut store, disk, g) = open(&files);
    let other = id(&store, "other");
    store.set_value(other, "damage", Some("9"), false, t(0));
    assert_eq!(store.delete(other, t(1)).unwrap(), "Deleted other · Ctrl+Z restores it");
    assert!(store.find("other").is_none());
    assert_eq!(store.gdt(g[1]).sidecar().unwrap().removed().len(), 1);
    match store.undo(None, false, t(2)) {
        Stepped::Placement { text, records } => {
            assert_eq!(text, "Restored other");
            assert_eq!(records, vec![other]);
        }
        s => panic!("{s:?}"),
    }
    assert_eq!(store.value(other, "damage"), Some("9"));
    assert_eq!(store.extension_value(other, "weapon-tech", "k").as_deref(), Some("1"));
    // Deleted and saved: gone from the file and its .gdtx (removed: no block left).
    store.delete(other, t(3)).unwrap();
    save_all(&mut store, &disk);
    assert!(!disk.text("source_data/b.gdt").contains("other"));
    assert!(!disk.has("source_data/b.gdtx"));
    assert!(store.ops().is_empty());
}

#[test]
fn ap_undo_16_a_step_whose_assets_are_gone_is_dropped_with_its_reason() {
    let (mut store, _, g) = open(&two());
    let (copies, _) = store.copy_into(&[id(&store, "other")], g[0], t(0));
    store.delete(copies[0], t(1)).unwrap();
    // Undo the delete and the copy, redo the copy, and delete the copy again as a step of its own.
    store.undo(None, false, t(2));
    store.undo(None, false, t(3));
    assert!(store.find("other_copy").is_none());
    store.redo(None, false, t(4));
    store.delete(copies[0], t(5)).unwrap();
    // Another asset takes the name: the delete can't be undone any more, and then the copy is already gone.
    let gun = id(&store, "gun");
    store.rename(gun, "other_copy", &[]).unwrap();
    match store.undo(None, false, t(8)) {
        Stepped::Dropped(why) => assert_eq!(why, "Can't restore other_copy: another asset has that name now."),
        s => panic!("{s:?}"),
    }
    match store.undo(None, false, t(9)) {
        Stepped::Dropped(why) => assert_eq!(why, "Nothing to take back: the copy other_copy was already deleted."),
        s => panic!("{s:?}"),
    }
}

#[test]
fn ap_undo_fix_an_unrelated_save_keeps_placement_undo() {
    let (mut store, disk, g) = open(&two());
    let (copies, _) = store.copy_into(&[id(&store, "gun")], g[0], t(0));
    // An unrelated value edit in c.gdt is saved; the paste into a.gdt stays undoable.
    let plan = {
        store.set_value(id(&store, "third"), "damage", Some("3"), false, t(1));
        let full = store.plan_save(Some(std::path::Path::new(ROOT)), &[]);
        let mut only_c = full.clone();
        only_c.files.retain(|f| f.target == ap_model::plan::FileTarget::Gdt(g[2]));
        only_c
    };
    save(&mut store, &disk, &plan);
    assert!(store.placement().can_undo(), "0.4.4 cleared it here");
    assert!(matches!(store.undo(None, false, t(2)), Stepped::Placement { .. }));
    assert!(!store.record(copies[0]).is_live());
    // The save that writes a placement clears it.
    store.redo(None, false, t(3));
    save_all(&mut store, &disk);
    assert!(!store.placement().can_undo());
}

#[test]
fn ap_undo_09_save_keeps_value_history_and_rebases() {
    let (mut store, disk, _) = open(&two());
    let gun = id(&store, "gun");
    store.set_value(gun, "damage", Some("31"), false, t(0));
    save_all(&mut store, &disk);
    assert_eq!(store.change_count(gun), 0);
    store.undo_record(gun, t(1));
    assert_eq!(store.value(gun, "damage"), Some("30"));
    assert_eq!(store.change_count(gun), 1, "undoing past a save makes the value unsaved again");
}

fn with_block() -> Vec<(&'static str, String)> {
    let mut files = two();
    files.push(("source_data/a.gdtx", gdt(&block("gun", "weapon-tech", &[("k", "1")]))));
    files
}

#[test]
fn ap_ext_17_a_move_takes_the_block_along_and_its_undo_brings_it_back() {
    let (mut store, _, g) = open(&with_block());
    let gun = id(&store, "gun");
    store.move_into(&[gun], g[1], t(0)).unwrap();
    assert_eq!(store.extension_value(gun, "weapon-tech", "k").as_deref(), Some("1"), "the block follows the asset");
    assert!(store.gdt(g[1]).sidecar().is_some(), "the new GDT holds it");
    store.undo(None, false, t(1));
    assert_eq!(store.record(gun).gdt(), g[0]);
    assert_eq!(store.extension_value(gun, "weapon-tech", "k").as_deref(), Some("1"));
}

#[test]
fn ap_ext_17_a_duplicate_carries_the_block_and_discard_all_removes_both() {
    let (mut store, _, g) = open(&with_block());
    let gun = id(&store, "gun");
    let copy = store.duplicate(gun).unwrap();
    assert_eq!(store.extension_value(copy, "weapon-tech", "k").as_deref(), Some("1"), "the copy has the block");
    assert_eq!(store.extension_value(gun, "weapon-tech", "k").as_deref(), Some("1"));
    store.move_into(&[gun], g[2], t(0)).unwrap();
    store.discard_all();
    assert!(store.find_in_gdt(g[0], "gun").is_some());
    assert_eq!(store.record(gun).gdt(), g[0], "Discard all puts the asset back");
    assert_eq!(store.extension_value(gun, "weapon-tech", "k").as_deref(), Some("1"));
    assert!(store.gdt(g[2]).sidecar().is_none(), "nothing left in the GDT it moved to");
}
