//! The store: loading, lookups, lazy values, inheritance, and the shell's refactoring ops (new, rename, duplicate,
//! references).

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, reason = "tests")]

mod model_support;

use ap_model::store::{RenameError, StoreEvent, UNKNOWN_TYPE, sanitize_identifier};
use model_support::*;

fn weapons() -> String {
    gdt(&[
        root("ar_base", "weapon", &[("damage", "30"), ("clipSize", "30")]),
        derived("ar_up", "ar_base", &[("damage", "40")]),
        derived("ar_up2", "ar_up", &[]),
        derived("lost", "nowhere", &[]),
    ]
    .concat())
}

#[test]
fn ap_brw_05_loading_keeps_offsets_and_reads_values_on_first_use() {
    let (store, _, gdts) = session(&[("source_data/w.gdt", &weapons())]);
    assert_eq!(store.len(), 4);
    assert_eq!(store.gdt(gdts[0]).assets().len(), 4);
    let ar = id(&store, "AR_BASE");
    assert!(!store.record(ar).is_materialized());
    // A scan keeps nothing.
    assert_eq!(store.scan_values(ar).get("damage").map(String::as_str), Some("30"));
    assert!(!store.record(ar).is_materialized());
    assert_eq!(store.value(ar, "DAMAGE"), Some("30"));
    assert!(store.record(ar).is_materialized());
    assert_eq!(store.record(ar).disk().unwrap().name, "ar_base");
}

#[test]
fn ap_brw_07_derived_assets_take_their_roots_type_and_a_missing_parent_is_unknown() {
    let (store, _, _) = session(&[("source_data/w.gdt", &weapons())]);
    assert_eq!(store.record(id(&store, "ar_up2")).type_name(), "weapon");
    assert_eq!(store.record(id(&store, "lost")).type_name(), UNKNOWN_TYPE);
}

#[test]
fn ap_edt_29_inherited_values_come_from_the_nearest_ancestor_else_the_default() {
    let (mut store, _, _) = session(&[("source_data/w.gdt", &weapons())]);
    store.set_schema(schema("weapon", &[("damage", "1"), ("clipSize", "1"), ("range", "500")]));
    let up2 = id(&store, "ar_up2");
    assert_eq!(store.inherited_value(up2, "damage"), Some("40"));
    assert_eq!(store.inherited_value(up2, "clipSize"), Some("30"));
    assert_eq!(store.unowned_value(up2, "range"), "500");
    let eff = store.effective_values(up2);
    assert_eq!(eff.get("damage").map(String::as_str), Some("40"));
    assert!(eff.get("range").is_none(), "effective values carry no defaults");
    let flat = store.flattened_values(up2).unwrap();
    assert_eq!(flat.get("range").map(String::as_str), Some("500"));
    assert!(store.flattened_values(id(&store, "lost")).is_none());
}

#[test]
fn ap_edt_29_inheritance_is_never_stale_after_an_ancestor_edit() {
    let (mut store, _, _) = session(&[("source_data/w.gdt", &weapons())]);
    let up2 = id(&store, "ar_up2");
    assert_eq!(store.inherited_value(up2, "damage"), Some("40"));
    store.set_value(id(&store, "ar_up"), "damage", Some("55"), false, t(0));
    assert_eq!(store.inherited_value(up2, "damage"), Some("55"));
}

#[test]
fn parent_cycles_are_cut() {
    let text = gdt(&[derived("a", "b", &[("k", "1")]), derived("b", "a", &[])].concat());
    let (store, _, _) = session(&[("source_data/c.gdt", &text)]);
    let b = id(&store, "b");
    assert_eq!(store.inherited_value(b, "k"), Some("1"));
    assert_eq!(store.ancestors(b).len(), 1);
    assert!(!store.chain_resolves(b));
}

#[test]
fn ap_brw_34_names_are_sanitised_as_typed() {
    assert_eq!(sanitize_identifier("My Gun-2!", false), "my_gun_2");
    assert_eq!(sanitize_identifier("zm.Weapons", true), "zm.weapons");
    assert_eq!(sanitize_identifier("zm.Weapons", false), "zmweapons");
}

#[test]
fn ap_brw_35_a_new_root_asset_holds_every_schema_default() {
    let (mut store, _, gdts) = session(&[("source_data/w.gdt", &weapons())]);
    store.set_schema(schema("weapon", &[("damage", "1"), ("range", "500")]));
    assert_eq!(store.create_asset("ar_base", "weapon", gdts[0]), Err("ar_base already exists.".into()));
    assert_eq!(store.create_asset("  ", "weapon", gdts[0]), Err("Type a name for the asset.".into()));
    let new = store.create_asset("ar_new", "weapon", gdts[0]).unwrap();
    assert_eq!(store.value(new, "range"), Some("500"));
    assert!(store.record(new).is_new());
    assert_eq!(store.session_change_count(), 1);
    // Kept in name order.
    let names: Vec<&str> = store.gdt(gdts[0]).assets().iter().map(|a| store.record(*a).name()).collect();
    let mut sorted = names.clone();
    sorted.sort();
    assert_eq!(names, sorted);
}

#[test]
fn ap_brw_36_a_new_gdt_goes_in_source_data_and_a_taken_name_is_refused() {
    let (mut store, _, _) = session(&[("source_data/w.gdt", &weapons())]);
    assert_eq!(store.create_gdt("W", true), Err("W.gdt already exists.".into()));
    let g = store.create_gdt("fresh", true).unwrap();
    assert_eq!(store.gdt(g).name(), "source_data/fresh.gdt");
    assert!(store.gdt(g).is_created());
    let p = ap_model::plan::path_for(store.gdt(g).name(), None, Some(std::path::Path::new(ROOT))).unwrap();
    assert_eq!(p, path_of("source_data/fresh.gdt"));
    let p = ap_model::plan::path_for("x.gdt", None, Some(std::path::Path::new(ROOT))).unwrap();
    assert_eq!(p, path_of("source_data/x.gdt"));
}

#[test]
fn ap_brw_37_duplicate_copies_values_and_names_copy_then_copy2() {
    let (mut store, _, gdts) = session(&[("source_data/w.gdt", &weapons())]);
    let up = id(&store, "ar_up");
    let c1 = store.duplicate(up).unwrap();
    let c2 = store.duplicate(up).unwrap();
    assert_eq!(store.record(c1).name(), "ar_up_copy");
    assert_eq!(store.record(c2).name(), "ar_up_copy2");
    // A derived copy keeps its parent and only its own values.
    assert_eq!(store.record(c1).parent(), Some("ar_base"));
    assert_eq!(store.values(c1).len(), 1);
    assert_eq!(store.record(c1).gdt(), gdts[0]);
}

#[test]
fn ap_brw_37_a_name_only_extension_data_has_is_not_free() {
    let side = gdt(&block("ar_base_copy", "weapon-tech", &[("k", "1")]));
    let (mut store, _, _) = session(&[("source_data/w.gdt", &weapons()), ("source_data/w.gdtx", &side)]);
    assert_eq!(store.orphan_block_file("ar_base_copy").as_deref(), Some("w.gdtx"));
    let c = store.duplicate(id(&store, "ar_base")).unwrap();
    assert_eq!(store.record(c).name(), "ar_base_copy2");
}

#[test]
fn ap_brw_38_rename_updates_derivers_and_in_memory_references() {
    let refs = gdt(&root("user", "weaponcamo", &[("weapon", "AR_BASE"), ("other", "x")]));
    let (mut store, _, _) = session(&[("source_data/w.gdt", &weapons()), ("source_data/r.gdt", &refs)]);
    let base = id(&store, "ar_base");
    let user = id(&store, "user");
    assert_eq!(store.rename(base, "", &[]), Err(RenameError::Empty));
    assert_eq!(store.rename(base, "ar_up", &[]), Err(RenameError::Exists("ar_up".into())));
    // `user` was found by the corpus scan (never opened): it is read and rewritten too.
    assert_eq!(store.scan_references("ar_base", Some(base)), vec![id(&store, "ar_up"), user]);
    let report = store.rename(base, "ar_main", &[user]).unwrap();
    assert_eq!(report.updated, 2);
    assert_eq!(report.status(), "Renamed ar_base → ar_main · updated 2 references");
    assert_eq!(store.record(id(&store, "ar_up")).parent(), Some("ar_main"));
    assert_eq!(store.value(user, "weapon"), Some("ar_main"));
    assert!(store.find("ar_base").is_none());
    assert_eq!(store.find("AR_MAIN"), Some(base));
    assert!(store.record(user).has_session_edits());
    assert_eq!(store.record(base).disk().unwrap().name, "ar_base", "the save finds it by its old name");
}

#[test]
fn ap_brw_fix_rename_emits_an_event_pins_and_recents_follow() {
    let (mut store, _, _) = session(&[("source_data/w.gdt", &weapons())]);
    let base = id(&store, "ar_base");
    store.take_events();
    store.rename(base, "ar_main", &[]).unwrap();
    assert_eq!(
        store.take_events(),
        vec![StoreEvent::Renamed { record: base, from: "ar_base".into(), to: "ar_main".into() }]
    );
    // Discard all renames it back, and says so.
    store.discard_all();
    assert!(store.take_events().contains(&StoreEvent::Renamed {
        record: base,
        from: "ar_main".into(),
        to: "ar_base".into()
    }));
    assert_eq!(store.record(base).name(), "ar_base");
}

#[test]
fn ap_brw_41_delete_is_refused_while_something_references_it() {
    let (mut store, _, _) = session(&[("source_data/w.gdt", &weapons())]);
    let base = id(&store, "ar_base");
    assert_eq!(store.delete(base, t(0)), Err("Can't delete ar_base: ar_up still references it.".into()));
    let refs = gdt(&[root("x1", "t", &[("w", "ar_up2")]), root("x2", "t", &[("w", "AR_UP2")])].concat());
    let (mut store, _, _) = session(&[("source_data/w.gdt", &weapons()), ("source_data/r.gdt", &refs)]);
    let up2 = id(&store, "ar_up2");
    // Not in memory yet: only the corpus scan sees them.
    assert!(store.references_to("ar_up2", Some(up2)).is_empty());
    assert_eq!(store.scan_references("ar_up2", Some(up2)).len(), 2);
    store.values(id(&store, "x1"));
    store.values(id(&store, "x2"));
    assert_eq!(
        store.delete(up2, t(0)),
        Err("Can't delete ar_up2: 2 assets still reference it. The Inspector's “Used by” list has all of them.".into())
    );
}

#[test]
fn find_typed_prefers_the_type_and_the_weapon_family() {
    let a = gdt(&root("same", "material", &[]));
    let b = gdt(&root("same", "bulletweapon", &[]));
    let (store, _, _) = session(&[("source_data/a.gdt", &a), ("source_data/b.gdt", &b)]);
    let first = store.find("same").unwrap();
    assert_eq!(store.record(first).type_name(), "material");
    let w = store.find_typed("bulletweapon", "same").unwrap();
    assert_eq!(store.record(w).type_name(), "bulletweapon");
    let fam = store.find_typed("weapon", "same").unwrap();
    assert_eq!(store.record(fam).type_name(), "bulletweapon");
    assert_eq!(store.find_typed("image", "same"), Some(first));
}

#[test]
fn ap_pal_10_the_scan_snapshot_reads_bodies_only_when_the_scan_asks_and_sees_session_values() {
    use ap_model::query::{AssetView, Matcher, parse};
    let (mut store, _, _) = session(&[("source_data/w.gdt", &weapons())]);
    let up = id(&store, "ar_up");
    store.set_value(up, "damage", Some("55"), false, t(0));
    let groups = store.scan_snapshot(&std::collections::HashSet::new());
    assert_eq!(groups.len(), 1);
    assert_eq!(groups[0].len(), 4);
    // Nothing was read to make it.
    assert!(!store.record(id(&store, "lost")).is_materialized());
    let tokens = parse("prop:damage>35");
    let mut matcher = Matcher::new(&tokens);
    let hits: Vec<&str> = groups[0].iter().filter(|a| matcher.matches(*a)).map(AssetView::name).collect();
    // ar_base is 30 on disk; ar_up was edited to 55 in the session.
    assert_eq!(hits, vec!["ar_up"]);
    assert!(!store.record(id(&store, "lost")).is_materialized());
}

#[test]
fn ap_tbl_32_a_tables_rows_are_read_one_file_at_a_time_and_kept() {
    let a = gdt(&[root("a1", "weapon", &[("damage", "1")]), root("a2", "weapon", &[("damage", "2")])].concat());
    let b = gdt(&[root("b1", "weapon", &[("damage", "3")]), root("b2", "weapon", &[("damage", "4")])].concat());
    let (store, _, _) = session(&[("source_data/a.gdt", &a), ("source_data/b.gdt", &b)]);
    // Match order hops between the files; the read order does not.
    let rows = [id(&store, "b2"), id(&store, "a1"), id(&store, "b1"), id(&store, "a2")];
    let names: Vec<&str> = store.read_order(&rows).iter().map(|&r| store.record(r).name()).collect();
    assert_eq!(names, ["a1", "a2", "b1", "b2"]);
    assert!(rows.iter().all(|&r| !store.record(r).is_materialized()));
    store.materialize(&rows);
    assert!(rows.iter().all(|&r| store.record(r).is_materialized()), "marked materialised, so value scans find them");
    assert_eq!(store.value(rows[0], "damage"), Some("4"));
}
