//! Row AP-BRW-42: what changing a weapon family's class does to its values.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, reason = "tests")]

use ap_gdf::{AssetSchema, PropertyDef, PropertyKind};

use super::*;

fn text(key: &str, label: &str, default: &str) -> PropertyDef {
    let mut p = PropertyDef::new(key, label, "Weapon", PropertyKind::Text, "");
    p.default = default.to_owned();
    p
}

fn choice(key: &str, label: &str, choices: &[&str], default: &str) -> PropertyDef {
    let mut p = PropertyDef::new(key, label, "Weapon", PropertyKind::Choice, "");
    p.choices = choices.iter().map(|c| (*c).to_owned()).collect();
    p.default = default.to_owned();
    p
}

fn values(pairs: &[(&str, &str)]) -> Values {
    pairs.iter().map(|&(k, v)| (k, v.to_owned())).collect()
}

fn bullet() -> AssetSchema {
    AssetSchema::new(
        "bulletweapon",
        "bulletweapon.gdf",
        vec![
            text("name", "Name", ""),
            text("damage", "Damage", "25"),
            choice("fireType", "Fire type", &["Full Auto", "Single Shot"], "Full Auto"),
            text("spread", "Spread", "1"),
            text("bulletOnly", "Bullet only", "0"),
        ],
    )
}

fn projectile() -> AssetSchema {
    let mut extension = text("extKey", "Extension key", "");
    extension.extension = "mod".to_owned();
    AssetSchema::new(
        "projectileweapon",
        "projectileweapon.gdf",
        vec![
            text("name", "Name", ""),
            text("damage", "Damage", "25"),
            choice("fireType", "Fire type", &["Single Shot", "Burst"], "Single Shot"),
            text("explosionRadius", "Explosion radius", "100"),
            text("launchSpeed", "Launch speed", "1"),
            extension,
        ],
    )
}

#[test]
fn ap_brw_42_values_both_classes_have_carry_over_as_they_are() {
    let root = values(&[("name", "ar"), ("damage", "30"), ("fireType", "Single Shot")]);
    let p = plan(&[&root], &bullet(), &projectile());
    assert_eq!((p.from.as_str(), p.to.as_str()), ("bulletweapon", "projectileweapon"));
    assert_eq!(p.carried, 3);
    assert!(p.choices.is_empty() && p.orphans.is_empty());
    assert!(apply(&p, &[&root], &projectile(), &[], false).is_empty(), "nothing changes, so nothing is returned");
}

#[test]
fn ap_brw_42_a_choice_the_new_class_lacks_asks_for_a_pick_and_is_counted_per_asset() {
    let a = values(&[("fireType", "Full Auto")]);
    let b = values(&[("FIRETYPE", "Full Auto")]);
    let c = values(&[("fireType", "Single Shot")]);
    let p = plan(&[&a, &b, &c], &bullet(), &projectile());
    assert_eq!(p.carried, 1);
    assert_eq!(p.choices.len(), 1);
    assert_eq!((p.choices[0].old_value.as_str(), p.choices[0].assets), ("Full Auto", 2));
    assert_eq!(p.choices[0].def.key, "fireType");
    assert_eq!(p.choices[0].suggested(), "Single Shot", "the new class's default");
}

#[test]
fn ap_brw_42_the_suggestion_is_the_default_else_the_first_choice() {
    let none_default = RemapChoice { def: choice("k", "K", &["one", "two"], ""), old_value: "x".into(), assets: 1 };
    assert_eq!(none_default.suggested(), "one");
    let no_choices = RemapChoice { def: choice("k", "K", &[], ""), old_value: "x".into(), assets: 1 };
    assert_eq!(no_choices.suggested(), "");
}

#[test]
fn ap_brw_42_a_pick_replaces_the_value_and_an_unpicked_choice_takes_the_suggestion() {
    let a = values(&[("fireType", "Full Auto"), ("damage", "9")]);
    let b = values(&[("fireType", "Full Auto")]);
    let to = projectile();
    let p = plan(&[&a, &b], &bullet(), &to);
    let picked = apply(
        &p,
        &[&a, &b],
        &to,
        &[Pick { key: "FIRETYPE".into(), old_value: "Full Auto".into(), value: "Burst".into() }],
        false,
    );
    assert_eq!(picked.len(), 2);
    assert_eq!(picked[0].1.get("fireType").map(String::as_str), Some("Burst"));
    assert_eq!(picked[0].1.get("damage").map(String::as_str), Some("9"), "the rest is carried");
    let unpicked = apply(&p, &[&a, &b], &to, &[], false);
    assert_eq!(unpicked[1].1.get("fireType").map(String::as_str), Some("Single Shot"));
    // A pick for another old value does not apply.
    let other =
        apply(&p, &[&a], &to, &[Pick { key: "fireType".into(), old_value: "Burst".into(), value: "X".into() }], false);
    assert_eq!(other[0].1.get("fireType").map(String::as_str), Some("Single Shot"));
}

#[test]
fn ap_brw_42_a_key_the_new_class_has_no_field_for_is_dropped_unless_kept() {
    let a = values(&[("name", "ar"), ("spread", "1"), ("bulletOnly", "5")]);
    let b = values(&[("spread", "1")]);
    let to = projectile();
    let p = plan(&[&a, &b], &bullet(), &to);
    assert_eq!(p.orphans.len(), 2);
    let dropped = apply(&p, &[&a, &b], &to, &[], false);
    assert_eq!(dropped.len(), 2);
    assert!(dropped[0].1.get("spread").is_none() && dropped[0].1.get("bulletOnly").is_none());
    assert_eq!(dropped[0].1.get("name").map(String::as_str), Some("ar"));
    assert!(dropped[1].1.is_empty());
    assert!(apply(&p, &[&a, &b], &to, &[], true).is_empty(), "kept: nothing changes");
}

#[test]
fn ap_brw_42_orphans_at_the_old_default_sort_last_and_show_the_first_value_that_differs() {
    let a = values(&[("spread", "1"), ("bulletOnly", "0")]);
    let b = values(&[("SPREAD", "1.0000000001"), ("bulletOnly", "7")]);
    let c = values(&[("spread", "3")]);
    let p = plan(&[&a, &b, &c], &bullet(), &projectile());
    let by_key: Vec<_> = p.orphans.iter().map(|o| (o.key.as_str(), o.value.as_str(), o.assets, o.at_default)).collect();
    // `spread` holds the default in a and (within 1e-9) in b, then 3 in c; `bulletOnly` is 0 then 7.
    assert_eq!(by_key, vec![("bulletOnly", "7", 2, false), ("spread", "3", 3, false)]);
    let all_default = plan(&[&a], &bullet(), &projectile());
    let order: Vec<_> = all_default.orphans.iter().map(|o| (o.key.as_str(), o.at_default)).collect();
    assert_eq!(order, vec![("bulletOnly", true), ("spread", true)]);
}

#[test]
fn ap_brw_42_orphans_not_at_default_come_before_those_at_it() {
    let a = values(&[("aaa", "x"), ("zzz", "9")]);
    let mut from_props = bullet().properties;
    from_props.push(text("zzz", "Z", "0"));
    from_props.push(text("aaa", "A", "x"));
    let from = AssetSchema::new("bulletweapon", "b.gdf", from_props);
    let p = plan(&[&a], &from, &projectile());
    let order: Vec<_> = p.orphans.iter().map(|o| (o.key.as_str(), o.at_default)).collect();
    assert_eq!(order, vec![("zzz", false), ("aaa", true)]);
}

#[test]
fn ap_brw_42_an_extension_field_is_not_a_field_of_the_class() {
    let a = values(&[("extKey", "1")]);
    let p = plan(&[&a], &bullet(), &projectile());
    assert_eq!(p.orphans.len(), 1);
    assert_eq!(p.carried, 0);
}

#[test]
fn ap_brw_42_new_fields_count_the_classes_own_keys_the_old_one_lacks() {
    let p = plan(&[], &bullet(), &projectile());
    // explosionRadius and launchSpeed; the extension field is not counted.
    assert_eq!(p.new_fields, 2);
    assert_eq!(p.family_len, 0);
}

#[test]
fn ap_brw_42_an_empty_choice_value_is_carried() {
    let a = values(&[("fireType", "")]);
    let p = plan(&[&a], &bullet(), &projectile());
    assert_eq!(p.carried, 1);
    assert!(p.choices.is_empty());
}

#[test]
fn ap_brw_42_choices_sort_by_label_then_old_value_ignoring_case() {
    let mut to = projectile();
    to.properties.push(choice("zoom", "Aim", &["a"], "a"));
    let a = values(&[("zoom", "Z"), ("fireType", "full auto")]);
    let b = values(&[("zoom", "Y"), ("fireType", "Full Auto")]);
    let p = plan(&[&a, &b], &bullet(), &to);
    let order: Vec<_> = p.choices.iter().map(|c| (c.def.label.as_str(), c.old_value.as_str())).collect();
    // Two spellings of one choice tie ignoring case and keep the order they were first seen in.
    assert_eq!(order, vec![("Aim", "Y"), ("Aim", "Z"), ("Fire type", "full auto"), ("Fire type", "Full Auto")]);
}

#[test]
fn ap_brw_42_targets_are_the_other_weapon_types_in_name_order() {
    let names = ["xmodel", "projectileweapon", "BulletWeapon", "meleeweapon", "weapon", "image", "gadgetweapon"];
    assert_eq!(targets("bulletweapon", names), vec!["gadgetweapon", "meleeweapon", "projectileweapon", "weapon"]);
    assert!(targets("x", ["image"]).is_empty());
}
