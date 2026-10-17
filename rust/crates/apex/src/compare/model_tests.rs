#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, reason = "tests")]

use std::collections::HashSet;

use super::*;
use crate::test_assets::{derived, ext_block, id, root, store, weapon_extensions, weapon_schema};

fn t(ms: u64) -> Timestamp {
    Timestamp(ms)
}

fn sample() -> AssetStore {
    store(
        &[
            root("gun", "bulletweapon", &[("damage", "40"), ("clipSize", "30")]),
            derived("gun_up", "gun", &[("clipSize", "9"), ("extra", "x")]),
            root("other", "bulletweapon", &[("damage", "40.0"), ("clipSize", "30"), ("auto", "1")]),
        ],
        &[],
    )
}

fn key<'k>(keys: &'k [Key], name: &str) -> &'k Key {
    keys.iter().find(|k| k.key == name).unwrap()
}

#[test]
fn ap_cmp_02_values_are_effective_and_inherited_ones_are_marked() {
    let s = sample();
    let keys = keys(&s, Some(&weapon_schema()), &[], &[id(&s, "gun_up")]);
    let kid = id(&s, "gun_up");
    assert_eq!(value_of(&s, kid, key(&keys, "clipSize")), Value { value: "9".into(), inherited: false });
    assert_eq!(value_of(&s, kid, key(&keys, "damage")), Value { value: "40".into(), inherited: true });
    assert_eq!(value_of(&s, kid, key(&keys, "auto")), Value { value: "0".into(), inherited: true }, "the default");
    assert_eq!(shown(key(&keys, "auto"), "1"), "On");
    assert_eq!(shown(key(&keys, "auto"), "0"), "Off");
}

#[test]
fn ap_cmp_09_rows_are_schema_keys_then_held_keys_then_extension_keys() {
    let s = sample();
    let ext = weapon_extensions(&s);
    let keys = keys(&s, Some(&weapon_schema()), &ext, &[id(&s, "gun_up"), id(&s, "other")]);
    let names: Vec<&str> = keys.iter().map(|k| k.key.as_str()).collect();
    assert_eq!(&names[..6], &["damage", "clipSize", "auto", "fireType", "viewModel", "extra"]);
    assert_eq!(names[6], "wtEnabled", "extension fields after the GDT's keys");
    assert!(names.contains(&"wtKick#"));
}

#[test]
fn ap_cmp_04_differences_only_and_each_columns_count() {
    let s = sample();
    let keys = keys(&s, Some(&weapon_schema()), &[], &[id(&s, "gun"), id(&s, "other"), id(&s, "gun_up")]);
    let (rows_all, counts) = rows(&s, &keys, id(&s, "gun"), &[id(&s, "other"), id(&s, "gun_up")], false);
    assert_eq!(rows_all.len(), keys.len());
    // other: damage 40.0 equals 40 by number; auto differs. gun_up: clipSize and extra differ.
    assert_eq!(counts, vec![1, 2]);
    let (rows_diff, _) = rows(&s, &keys, id(&s, "gun"), &[id(&s, "other"), id(&s, "gun_up")], true);
    let shown: Vec<&str> = rows_diff.iter().map(|r| keys[r.key].key.as_str()).collect();
    assert_eq!(shown, vec!["clipSize", "auto", "extra"]);
    assert_eq!(diff_text(1), "1 difference");
    assert_eq!(diff_text(1200), "1,200 differences");
}

#[test]
fn ap_cmp_03_the_add_search_takes_every_word_and_ranks_starts_then_shorter() {
    let s = store(
        &[
            root("base", "bulletweapon", &[]),
            root("zm_ar_long_name", "bulletweapon", &[]),
            root("ar_standard_upgraded", "bulletweapon", &[]),
            root("ar_standard", "bulletweapon", &[]),
            root("smg_ar", "bulletweapon", &[]),
            root("ar_fx", "fx", &[]),
        ],
        &[],
    );
    let base = id(&s, "base");
    let all = candidates(&s, base);
    assert_eq!(all.len(), 4, "only the base's type, not the base");
    let used: HashSet<RecordId> = [base].into_iter().collect();
    let names = |ids: Vec<RecordId>| ids.into_iter().map(|i| s.record(i).name().to_owned()).collect::<Vec<_>>();
    assert_eq!(
        names(add_matches(&s, &all, &used, "AR")),
        vec!["ar_standard", "ar_standard_upgraded", "smg_ar", "zm_ar_long_name"]
    );
    assert_eq!(names(add_matches(&s, &all, &used, "ar up")), vec!["ar_standard_upgraded"]);
    assert!(add_matches(&s, &all, &used, "  ").is_empty());
}

#[test]
fn ap_dock_08_columns_share_the_width_within_200_to_420() {
    assert!((column_width(1000., 2) - 420.).abs() < 0.01);
    assert!((column_width(600., 2) - 276.).abs() < 0.01);
    assert!((column_width(600., 5) - 200.).abs() < 0.01);
}

#[test]
fn ap_cmp_05_take_is_one_undo_step_on_the_base() {
    let mut s = sample();
    let ext = weapon_extensions(&s);
    let keys = keys(&s, Some(&weapon_schema()), &ext, &[id(&s, "gun"), id(&s, "other")]);
    let gun = id(&s, "gun");
    let changes = take(&mut s, &ext, gun, key(&keys, "auto"), "1", t(0));
    assert_eq!(changes.len(), 1);
    assert_eq!(s.value(gun, "auto"), Some("1"));
    assert_eq!(s.record(gun).history().undo_len(), 1);
    s.undo_record(gun, t(1));
    assert_eq!(s.value(gun, "auto"), None);
    assert_eq!(history_status(true, 1, "gun"), "Undid 1 value on gun");
    assert_eq!(history_status(false, 3, "gun"), "Redid 3 values on gun");
}

#[test]
fn ap_cmp_fix_copy_reinherits_instead_of_writing_an_explicit_key() {
    let mut s = sample();
    let ext = weapon_extensions(&s);
    let kid = id(&s, "gun_up");
    let keys = keys(&s, Some(&weapon_schema()), &ext, &[kid, id(&s, "gun")]);
    // Taking the parent's clip size: gun_up drops its own key and inherits 30 again (0.4.4 wrote "30" into it).
    let changes = take(&mut s, &ext, kid, key(&keys, "clipSize"), "30", t(0));
    assert_eq!(changes.len(), 1);
    assert_eq!(s.value(kid, "clipSize"), None);
    assert_eq!(value_of(&s, kid, key(&keys, "clipSize")), Value { value: "30".into(), inherited: true });
    // A root asset taking the default holds no key for it either.
    let other = id(&s, "other");
    take(&mut s, &ext, other, key(&keys, "auto"), "0", t(1));
    assert_eq!(s.value(other, "auto"), None);
    // Taking what it already reads changes nothing.
    assert!(take(&mut s, &ext, kid, key(&keys, "damage"), "40", t(2)).is_empty());
    // A different value is written.
    take(&mut s, &ext, kid, key(&keys, "clipSize"), "12", t(3));
    assert_eq!(s.value(kid, "clipSize"), Some("12"));
}

#[test]
fn ap_cmp_fix_values_follow_an_ancestor_edit() {
    let mut s = sample();
    let keys = keys(&s, Some(&weapon_schema()), &[], &[id(&s, "gun_up")]);
    let (gun, kid) = (id(&s, "gun"), id(&s, "gun_up"));
    assert_eq!(value_of(&s, kid, key(&keys, "damage")).value, "40");
    s.set_value(gun, "damage", Some("55"), false, t(0));
    assert_eq!(value_of(&s, kid, key(&keys, "damage")).value, "55", "0.4.4's cache kept 40");
    s.undo_record(gun, t(1));
    assert_eq!(value_of(&s, kid, key(&keys, "damage")).value, "40");
}

#[test]
fn ap_cmp_06_extension_fields_and_record_tables_compare_and_take() {
    let gdtx = [
        ext_block(
            "gun",
            "weapon-tech",
            &[("wtEnabled", "1"), ("wtKick1", "0,0,1,2,3,4,5,6"), ("wtKick2", "1,1,1,2,3,4,5,6")],
        ),
        ext_block("other", "weapon-tech", &[("wtFireTimeMs", "80")]),
    ];
    let mut s = store(
        &[root("gun", "bulletweapon", &[]), derived("gun_up", "gun", &[]), root("other", "bulletweapon", &[])],
        &gdtx,
    );
    let ext = weapon_extensions(&s);
    let (gun, kid, other) = (id(&s, "gun"), id(&s, "gun_up"), id(&s, "other"));
    let keys = keys(&s, Some(&weapon_schema()), &ext, &[gun, kid, other]);
    let kick = key(&keys, "wtKick#");
    // A table is inherited whole and shown with its rows joined.
    let v = value_of(&s, kid, kick);
    assert!(v.inherited);
    assert_eq!(shown(kick, &v.value), "0,0,1,2,3,4,5,6 | 1,1,1,2,3,4,5,6");
    // ◀ of gun's table into other writes rows 1..N into other's block, as one step.
    let table = value_of(&s, gun, kick).value;
    let changes = take(&mut s, &ext, other, kick, &table, t(0));
    assert_eq!(changes.len(), 2);
    assert_eq!(s.extension_value(other, "weapon-tech", "wtKick2").as_deref(), Some("1,1,1,2,3,4,5,6"));
    assert_eq!(s.record(other).history().undo_len(), 1);
    // ◀ of an inherited table into the child that inherits it writes nothing.
    assert!(take(&mut s, &ext, kid, kick, &table, t(1)).is_empty());
    // A field: other's fire time into gun, then the default back re-inherits (the key goes).
    let fire = key(&keys, "wtFireTimeMs");
    take(&mut s, &ext, gun, fire, "80", t(2));
    assert_eq!(s.extension_value(gun, "weapon-tech", "wtFireTimeMs").as_deref(), Some("80"));
    take(&mut s, &ext, gun, fire, "100", t(3));
    assert_eq!(s.extension_value(gun, "weapon-tech", "wtFireTimeMs"), None);
}

#[test]
fn an_extension_value_can_be_written_where_there_is_no_gdtx_yet() {
    let mut s = store(&[root("gun", "bulletweapon", &[])], &[]);
    let ext = weapon_extensions(&s);
    let gun = id(&s, "gun");
    let read = ap_ext::AssetExtensions::read(&s, gun, ext.clone());
    let out = ap_ext::asset::write_field(&mut s, &read, "wtEnabled", "1", false, t(0));
    assert!(matches!(out, Ok(ap_model::store::EditOutcome::Written { .. })), "{out:?}");
    assert_eq!(s.extension_value(gun, "weapon-tech", "wtEnabled").as_deref(), Some("1"));
}

#[test]
fn ap_dock_01_first_column_is_the_parent_when_loaded_else_the_first_of_the_type() {
    let s = store(
        &[
            root("gun", "bulletweapon", &[]),
            derived("gun_up", "gun", &[]),
            root("other", "bulletweapon", &[]),
            root("solo", "fx", &[]),
        ],
        &[],
    );
    let (gun, up, other) = (id(&s, "gun"), id(&s, "gun_up"), id(&s, "other"));
    assert_eq!(crate::compare::first_column(&s, up), Some(gun), "the parent, when it is loaded");
    assert_eq!(crate::compare::first_column(&s, gun), Some(up), "no parent: the first other of the type by name");
    assert_eq!(crate::compare::first_column(&s, other), Some(gun));
    assert_eq!(crate::compare::first_column(&s, id(&s, "solo")), None);
    assert_eq!(no_others("fx"), "There are no other fx assets loaded to compare against.");
}

#[test]
fn ap_cmp_08_explorer_pick_needs_two_assets_and_takes_the_first_as_base() {
    let s = store(
        &[
            root("gun", "bulletweapon", &[]),
            derived("gun_up", "gun", &[]),
            root("other", "bulletweapon", &[]),
            root("fx_one", "fx", &[]),
        ],
        &[],
    );
    let (gun, up, other, fx) = (id(&s, "gun"), id(&s, "gun_up"), id(&s, "other"), id(&s, "fx_one"));
    assert_eq!(explorer_pick(&s, &[gun]), None, "one selected asset doesn't open compare from the Explorer");
    assert_eq!(explorer_pick(&s, &[]), None);
    assert_eq!(explorer_pick(&s, &[gun, other]), Some((gun, vec![other])));
    // The first selected is the base, even when a later one sorts first by name; other types are left out.
    assert_eq!(explorer_pick(&s, &[other, fx, gun, up]), Some((other, vec![gun, up])));
    assert_eq!(explorer_pick(&s, &[gun, fx]), Some((gun, vec![])), "no same-type asset: the caller alerts");
}

#[test]
fn ap_dock_06_removing_the_last_column_closes_compare() {
    let s = sample();
    let (gun, other, up) = (id(&s, "gun"), id(&s, "other"), id(&s, "gun_up"));
    let mut columns = vec![other, up];
    assert!(drop_column(&mut columns, other));
    assert_eq!(columns, vec![up]);
    assert!(!drop_column(&mut columns, up), "the last column: compare closes");
    assert_eq!(columns, vec![up], "and nothing is removed");
    assert!(!drop_column(&mut columns, gun));
}
