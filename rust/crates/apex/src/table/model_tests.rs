#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, reason = "tests")]

use std::collections::HashSet;

use super::*;
use crate::test_assets::{derived, id, prop, root, store, weapon_schema};

#[test]
fn ap_tbl_02_one_type_the_most_common_first_met_wins_a_tie_rows_in_match_order() {
    let s = store(
        &[
            root("a", "bulletweapon", &[]),
            root("fx1", "fx", &[]),
            root("b", "bulletweapon", &[]),
            root("fx2", "fx", &[]),
        ],
        &[],
    );
    let order = [id(&s, "fx1"), id(&s, "b"), id(&s, "a"), id(&s, "fx2")];
    let p = pick(&s, &order).unwrap();
    // Two of each: fx was met first.
    assert_eq!(p.type_name, "fx");
    assert_eq!(p.rows, vec![id(&s, "fx1"), id(&s, "fx2")]);
    assert!(p.other_types);
    assert_eq!(p.total, 2);
    assert!(pick(&s, &[]).is_none());
}

#[test]
fn ap_tbl_02_rows_are_capped_at_400() {
    let blocks: Vec<String> = (0..410).map(|i| root(&format!("w{i}"), "bulletweapon", &[])).collect();
    let s = store(&blocks, &[]);
    let all: Vec<_> = s.records().map(|(id, _)| id).collect();
    let p = pick(&s, &all).unwrap();
    assert_eq!(p.rows.len(), ROW_CAP);
    assert_eq!(p.total, 410);
    assert!(!p.other_types);
}

#[test]
fn ap_tbl_05_the_notice_says_what_was_left_out() {
    assert_eq!(
        notice(400, 1234, "xmodel", false).unwrap(),
        "Showing the first 400 of 1,234 xmodel assets. Narrow the Explorer filter to reach the rest."
    );
    assert_eq!(
        notice(400, 1234, "xmodel", true).unwrap(),
        "Showing the first 400 of 1,234 xmodel assets; other asset types are left out. Narrow the Explorer filter to reach the rest."
    );
    assert_eq!(notice(3, 3, "fx", true).unwrap(), "Showing only the fx assets: a table holds one asset type.");
    assert_eq!(notice(3, 3, "fx", false), None);
}

#[test]
fn ap_tbl_06_summary() {
    assert_eq!(summary(1, "fx", 1), "1 fx asset · 1 column");
    assert_eq!(summary(1200, "xmodel", 8), "1,200 xmodel assets · 8 columns");
}

#[test]
fn ap_tbl_07_opening_columns_prefer_properties_that_differ() {
    let defs = weapon_schema().properties.clone();
    // Rows differ on clipSize and fireType only.
    let rows = [["10", "5", "0", "Full Auto", ""], ["10", "6", "0", "Burst", ""]];
    let value = |r: usize, d: &PropertyDef| {
        let i = defs.iter().position(|x| x.key == d.key).unwrap();
        rows[r][i].to_owned()
    };
    let cols = initial_columns(&defs, 2, &value);
    assert_eq!(&cols[..2], &[1, 3], "differing first, in form order");
    assert_eq!(cols.len(), defs.len().min(DEFAULT_COLUMNS), "topped up with the rest");
    // A one-row table takes the first ones.
    assert_eq!(initial_columns(&defs, 1, &value), vec![0, 1, 2, 3, 4]);
    // Extension fields and hidden-by-default properties are never picked.
    let mut more = defs.clone();
    more[0].extension = "weapon-tech".into();
    more[2].default_visible = false;
    assert_eq!(initial_columns(&more, 1, &value), vec![1, 3, 4]);
}

#[test]
fn ap_tbl_08_a_type_without_a_schema_lists_its_keys() {
    let defs = raw_columns(["b".to_owned(), "A".to_owned(), "a".to_owned()]);
    let keys: Vec<&str> = defs.iter().map(|d| d.key.as_str()).collect();
    assert_eq!(keys, vec!["A", "b"]);
    assert_eq!(defs[0].category, "Properties");
}

#[test]
fn ap_tbl_09_widths_by_kind_and_ap_tbl_10_the_key_line() {
    let defs = weapon_schema().properties.clone();
    let widths: Vec<f32> = defs.iter().map(width_of).collect();
    assert_eq!(widths, vec![150., 150., 104., 168., 232.]);
    assert!(!shows_key(&prop("clip_size", "Clip Size", ap_gdf::PropertyKind::Number, "")));
    assert!(shows_key(&prop("clipSize", "Rounds", ap_gdf::PropertyKind::Number, "")));
    let mut ext = prop("wtKickScale", "Kick scale", ap_gdf::PropertyKind::Number, "");
    ext.extension = "weapon-tech".into();
    ext.description = "How hard it kicks.".into();
    assert_eq!(
        column_tip(&ext),
        "wtKickScale\n\nHow hard it kicks.\n\nFrom the weapon-tech extension: saved in the .gdtx beside the GDT."
    );
}

#[test]
fn ap_tbl_11_numbers_sort_as_numbers_unreadable_lowest_ties_by_name() {
    let values: Vec<String> = ["10", "x", "2", "10", "-1"].iter().map(|s| (*s).to_owned()).collect();
    let names = ["d", "e", "c", "a", "b"];
    assert_eq!(sorted(&values, &names, true, false), vec![1, 4, 2, 3, 0]);
    assert_eq!(sorted(&values, &names, true, true), vec![0, 3, 2, 4, 1]);
    // Text ignores case.
    let text: Vec<String> = ["b", "A", "c"].iter().map(|s| (*s).to_owned()).collect();
    assert_eq!(sorted(&text, &["1", "2", "3"], false, false), vec![1, 0, 2]);
    assert_eq!(sort_glyph(false), "▲");
    assert_eq!(sort_glyph(true), "▼");
}

#[test]
fn ap_tbl_12_the_picker_lists_matches_shown_first_capped() {
    let defs: Vec<PropertyDef> =
        (0..250).map(|i| prop(&format!("k{i}"), &format!("Label {i}"), ap_gdf::PropertyKind::Text, "")).collect();
    let shown: HashSet<usize> = [5, 7].into_iter().collect();
    let rows = picker_rows(&defs, &shown, "");
    assert_eq!(rows.len(), PICKER_CAP);
    assert_eq!(&rows[..3], &[5, 7, 0]);
    let rows = picker_rows(&defs, &shown, "LABEL 24");
    assert_eq!(rows, vec![24, 240, 241, 242, 243, 244, 245, 246, 247, 248, 249]);
    assert_eq!(picker_rows(&defs, &shown, "k7"), vec![7, 70, 71, 72, 73, 74, 75, 76, 77, 78, 79]);
}

#[test]
fn ap_tbl_14_the_select_all_box() {
    assert_eq!(all_selected(0, 4), Some(false));
    assert_eq!(all_selected(4, 4), Some(true));
    assert_eq!(all_selected(2, 4), None);
    assert!(select_all_target(0, 4));
    assert!(select_all_target(2, 4), "indeterminate selects all");
    assert!(!select_all_target(4, 4));
}

#[test]
fn ap_tbl_16_17_bulk_words() {
    assert_eq!(apply_label(0), "Apply");
    assert_eq!(apply_label(1), "Apply to 1 asset");
    assert_eq!(apply_label(1500), "Apply to 1,500 assets");
    assert_eq!(applied_status("Damage", "40", 3, "Ctrl+Z"), "Damage set to 40 on 3 assets · Ctrl+Z undoes it");
    assert_eq!(applied_status("Name", "", 1, "Ctrl+Z"), "Name set to (empty) on 1 asset · Ctrl+Z undoes it");
    assert_eq!(already_status(2, "Damage", "40"), "All 2 selected assets already have Damage set to 40");
    assert_eq!(cell_text("Damage", "ar_standard"), "Damage on ar_standard");
    assert_eq!(history_status(true, "Damage on gun"), "Undid: Damage on gun");
}

#[test]
fn ap_tbl_fix_a_derived_assets_cell_shows_what_it_inherits() {
    let s = store(
        &[root("gun", "bulletweapon", &[("damage", "40")]), derived("gun_up", "gun", &[("clipSize", "9")])],
        &[],
    );
    let kid = id(&s, "gun_up");
    let schema = weapon_schema();
    let damage = &schema.properties[0];
    let (value, inherited) = super::super::effective(&s, kid, damage, None);
    assert_eq!((value.as_str(), inherited), ("40", true), "0.4.4 showed the default, 10");
    let (value, inherited) = super::super::effective(&s, kid, &schema.properties[1], None);
    assert_eq!((value.as_str(), inherited), ("9", false));
    let (value, inherited) = super::super::effective(&s, kid, &schema.properties[2], None);
    assert_eq!((value.as_str(), inherited), ("0", false), "nothing up the chain: the default, not dimmed");
}

#[test]
fn ap_tbl_09_the_header_is_38_and_rows_32() {
    assert_eq!(HEADER_HEIGHT, 38.);
    assert_eq!(ROW_HEIGHT, 32.);
}

#[test]
fn ap_tbl_04_the_selection_opens_as_its_most_common_type_and_says_what_it_left_out() {
    let s = store(
        &[
            root("a", "bulletweapon", &[]),
            root("fx1", "fx", &[]),
            root("b", "bulletweapon", &[]),
            root("c", "xmodel", &[]),
        ],
        &[],
    );
    let selection = [id(&s, "a"), id(&s, "fx1"), id(&s, "b")];
    let p = pick(&s, &selection).unwrap();
    assert_eq!(p.type_name, "bulletweapon");
    assert_eq!(p.rows, vec![id(&s, "a"), id(&s, "b")]);
    assert!(p.other_types);
    assert_eq!(
        notice(p.rows.len(), p.total, &p.type_name, p.other_types).unwrap(),
        "Showing only the bulletweapon assets: a table holds one asset type."
    );
    assert!(!pick(&s, &[id(&s, "fx1")]).unwrap().other_types);
}

#[test]
fn ap_tbl_13_the_bulk_column_stays_or_falls_back_to_the_first_shown() {
    assert_eq!(bulk_column_after(&[3, 1], Some(1)), Some(1), "still shown: it stays");
    assert_eq!(bulk_column_after(&[3, 1], Some(5)), Some(3), "its column went: the first shown");
    assert_eq!(bulk_column_after(&[], Some(5)), None);
    assert_eq!(bulk_column_after(&[4], None), Some(4));
}

#[test]
fn ap_tbl_13_the_picker_offers_extension_fields_and_the_opening_columns_never_take_them() {
    let mut defs = weapon_schema().properties.clone();
    let mut ext = prop("wtKickScale", "Kick scale", ap_gdf::PropertyKind::Number, "");
    ext.extension = "weapon-tech".into();
    defs.push(ext);
    let idx = defs.len() - 1;
    assert!(picker_rows(&defs, &HashSet::new(), "kick").contains(&idx));
    let value = |_: usize, _: &PropertyDef| "x".to_owned();
    assert!(!initial_columns(&defs, 3, &value).contains(&idx));
}

#[test]
fn ap_tbl_16_apply_waits_for_rows_a_column_and_a_valid_value() {
    assert_eq!(apply_blocked(0, true, false), Some("Select rows first"));
    assert_eq!(apply_blocked(2, false, false), Some("Pick a column first"));
    assert_eq!(apply_blocked(2, true, true), Some("The value has a problem: see ⚠"));
    assert_eq!(apply_blocked(1, true, false), None);
    assert_eq!(apply_label(1), "Apply to 1 asset");
}

#[test]
fn ap_tbl_19_an_extension_value_at_its_unowned_default_removes_a_key_the_block_never_held() {
    assert_eq!(extension_write(false, "1", "1"), None);
    assert_eq!(extension_write(false, "2", "1"), Some("2".to_owned()));
    assert_eq!(extension_write(true, "1", "1"), Some("1".to_owned()));
}
