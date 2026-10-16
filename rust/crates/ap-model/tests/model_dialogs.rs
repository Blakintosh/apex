//! What the app's dialogs lean on: the corpus reference scan as a job, and Change weapon class as one undo step.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, reason = "tests")]

mod model_support;

use std::sync::atomic::AtomicBool;

use ap_model::placement::Stepped;
use ap_model::store::AssetStore;
use model_support::*;

fn weapons() -> (AssetStore, Disk) {
    let text = gdt(&[
        root("gun", "bulletweapon", &[("damage", "30"), ("bulletOnly", "7"), ("fireType", "Full Auto")]),
        derived("gun_up", "gun", &[("damage", "40")]),
        root("rig", "xmodel", &[("weapon", "gun")]),
    ]
    .concat());
    let (mut store, disk, _) = session(&[("source_data/a.gdt", text.as_str())]);
    store.set_schema(schema("bulletweapon", &[("damage", "25"), ("bulletOnly", "0"), ("fireType", "Full Auto")]));
    store.set_schema(schema("projectileweapon", &[("damage", "25"), ("fireType", "Full Auto"), ("radius", "100")]));
    store.resolve_types();
    (store, disk)
}

#[test]
fn ap_brw_41_the_reference_job_finds_what_the_scan_finds() {
    let (store, _) = weapons();
    let gun = id(&store, "gun");
    let job = store.reference_job("gun", Some(gun));
    let hits = job.run(&AtomicBool::new(false)).unwrap();
    assert_eq!(hits, store.scan_references("gun", Some(gun)));
    let names: Vec<&str> = hits.iter().map(|&r| store.record(r).name()).collect();
    assert_eq!(names, vec!["gun_up", "rig"]);
    assert!(job.reads() > 0, "nothing was read yet, so the bodies are read by the job");
}

#[test]
fn ap_brw_41_a_cancelled_job_answers_nothing() {
    let (store, _) = weapons();
    let job = store.reference_job("gun", None);
    assert!(job.run(&AtomicBool::new(true)).is_none());
}

#[test]
fn ap_brw_42_changing_class_moves_the_family_as_one_undo_step() {
    let (mut store, _) = weapons();
    let gun = id(&store, "gun");
    let up = id(&store, "gun_up");
    assert_eq!(store.family_of(gun), vec![gun, up]);
    assert_eq!(store.root_of(up), Some(gun));
    let plan = store.plan_class_change(gun, "projectileweapon").unwrap();
    assert_eq!(plan.family_len, 2);
    assert_eq!(plan.orphans.len(), 1, "bulletOnly has no field in the new class");

    let done = store.change_class(gun, "projectileweapon", &[], false, t(0)).unwrap();
    assert_eq!(done, "Changed gun and 1 derived asset to projectileweapon. Ctrl+Z takes it back.");
    assert_eq!(store.record(gun).type_name(), "projectileweapon");
    assert_eq!(store.record(up).type_name(), "projectileweapon");
    assert!(store.record(gun).type_changed());
    assert_eq!(store.value(gun, "bulletOnly"), None, "the key the new class lacks is dropped");
    assert!(store.session_change_count() > 0);

    match store.undo(None, false, t(1)) {
        Stepped::Placement { text, .. } => assert_eq!(text, "gun is a bulletweapon again"),
        other => panic!("{other:?}"),
    }
    assert_eq!(store.record(gun).type_name(), "bulletweapon");
    assert_eq!(store.record(up).type_name(), "bulletweapon");
    assert_eq!(store.value(gun, "bulletOnly"), Some("7"));
    assert!(!store.record(gun).type_changed());

    match store.redo(None, false, t(2)) {
        Stepped::Placement { text, .. } => assert!(text.starts_with("Changed gun and 1 derived asset")),
        other => panic!("{other:?}"),
    }
    assert_eq!(store.record(gun).type_name(), "projectileweapon");
}

#[test]
fn ap_brw_42_keeping_the_orphans_leaves_their_values() {
    let (mut store, _) = weapons();
    let gun = id(&store, "gun");
    store.change_class(gun, "projectileweapon", &[], true, t(0)).unwrap();
    assert_eq!(store.value(gun, "bulletOnly"), Some("7"));
}

#[test]
fn ap_brw_42_discard_all_puts_the_class_back() {
    let (mut store, _) = weapons();
    let gun = id(&store, "gun");
    store.change_class(gun, "projectileweapon", &[], false, t(0)).unwrap();
    store.discard_all();
    assert_eq!(store.record(gun).type_name(), "bulletweapon");
    assert_eq!(store.value(gun, "bulletOnly"), Some("7"));
}

#[test]
fn ap_brw_42_a_derived_asset_or_the_same_class_is_refused() {
    let (mut store, _) = weapons();
    let (gun, up) = (id(&store, "gun"), id(&store, "gun_up"));
    assert!(store.change_class(up, "projectileweapon", &[], false, t(0)).is_err());
    assert!(store.change_class(gun, "bulletweapon", &[], false, t(0)).is_err());
    assert!(store.ops().is_empty());
}
