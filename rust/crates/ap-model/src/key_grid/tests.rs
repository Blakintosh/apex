//! Row AP-MTX-01: when a section's labels make a grid.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, reason = "tests")]

use ap_gdf::{PropertyDef, PropertyKind};

use super::*;

fn prop(key: &str, label: &str, kind: PropertyKind) -> PropertyDef {
    PropertyDef::new(key, label, "Damage", kind, "")
}

/// One number property per (row, column) cell, labelled "<row> <column>", keyed `<row>_<column>`.
fn cells(rows: &[&str], columns: &[&str]) -> Vec<PropertyDef> {
    rows.iter()
        .flat_map(|r| {
            columns
                .iter()
                .map(move |c| prop(&format!("{r}_{c}").replace(' ', ""), &format!("{r} {c}"), PropertyKind::Number))
        })
        .collect()
}

const ROWS: [&str; 4] = ["Zombie", "Human", "Dog", "Boss"];
const COLUMNS: [&str; 4] = ["Head", "Torso", "Arm", "Leg"];

#[test]
fn ap_mtx_01_four_by_four_is_a_grid() {
    let grid = detect("Damage", &cells(&ROWS, &COLUMNS)).unwrap();
    assert_eq!(grid.section, "Damage");
    assert_eq!(grid.rows, ROWS);
    assert_eq!(grid.columns, COLUMNS);
    assert_eq!((grid.cells(), grid.filled()), (16, 16));
    assert_eq!(grid.key(0, 0), Some("Zombie_Head"));
    assert_eq!(grid.key(3, 2), Some("Boss_Arm"));
    assert_eq!(grid.key(4, 0), None);
    assert_eq!(grid.key(0, 4), None);
}

#[test]
fn ap_mtx_01_a_column_can_be_two_words_and_a_row_two_as_well() {
    let rows = ["Zombie", "Human", "Big Dog", "Boss"];
    let columns = ["Head fatal", "Torso fatal", "Arm fatal", "Leg fatal"];
    let grid = detect("Damage", &cells(&rows, &columns)).unwrap();
    assert_eq!(grid.rows, rows);
    assert_eq!(grid.columns, columns);
    assert_eq!(grid.key(2, 1), Some("BigDog_Torsofatal"));
}

#[test]
fn ap_mtx_01_endings_and_rows_match_ignoring_case() {
    let mut props = cells(&ROWS, &COLUMNS);
    props[0].label = "ZOMBIE head".into();
    props[5].label = "human TORSO".into();
    let grid = detect("s", &props).unwrap();
    assert_eq!((grid.rows.len(), grid.columns.len()), (4, 4));
    assert_eq!(grid.columns[0], "head", "the first spelling is kept: the column was first seen as 'head'");
    assert_eq!(grid.rows[0], "ZOMBIE");
}

#[test]
fn ap_mtx_01_fewer_than_sixteen_properties_is_a_list() {
    let props = cells(&["A", "B", "C", "D", "E"], &["x", "y", "z"]);
    assert_eq!(props.len(), 15);
    assert!(detect("s", &props).is_none());
}

#[test]
fn ap_mtx_01_one_kind_of_value_only() {
    let mut props = cells(&ROWS, &COLUMNS);
    props[7].kind = PropertyKind::Toggle;
    assert!(detect("s", &props).is_none());
}

#[test]
fn ap_mtx_01_vector_components_are_ignored() {
    let mut props = cells(&ROWS, &COLUMNS);
    for i in 0..5 {
        let mut v = prop(&format!("v{i}"), &format!("Offset {i}"), PropertyKind::Number);
        v.vector_key = Some("offset".into());
        props.push(v);
    }
    let grid = detect("s", &props).unwrap();
    assert_eq!(grid.filled(), 16, "the vector rows are not stray labels, so coverage stays whole");
    // Take them away from the count and the section is too small.
    let mut small = cells(&ROWS[..3], &COLUMNS);
    for i in 0..5 {
        let mut v = prop(&format!("v{i}"), "Offset", PropertyKind::Number);
        v.vector_key = Some("offset".into());
        small.push(v);
    }
    assert_eq!(small.len(), 17);
    assert!(detect("s", &small).is_none(), "12 properties once the vector's are not counted");
}

#[test]
fn ap_mtx_01_needs_three_rows() {
    let props = cells(&["Zombie", "Human"], &["a", "b", "c", "d", "e", "f", "g", "h"]);
    assert_eq!(props.len(), 16);
    assert!(detect("s", &props).is_none());
}

#[test]
fn ap_mtx_01_needs_two_columns() {
    // Four-word labels ending in the same word: one column of 16 rows.
    let props = cells(
        &[
            "a b", "c d", "e f", "g h", "i j", "k l", "m n", "o p", "q r", "s t", "u v", "w x", "y z", "aa bb",
            "cc dd", "ee ff",
        ],
        &["tail"],
    );
    assert_eq!(props.len(), 16);
    assert!(detect("s", &props).is_none());
}

#[test]
fn ap_mtx_01_at_most_sixteen_columns() {
    let names: Vec<String> = (0..17).map(|i| format!("col{}", char::from(b'a' + u8::try_from(i).unwrap()))).collect();
    let columns: Vec<&str> = names.iter().map(String::as_str).collect();
    assert!(detect("s", &cells(&["R1", "R2", "R3"], &columns)).is_none(), "17 columns");
    let sixteen = detect("s", &cells(&["R1", "R2", "R3"], &columns[..16])).unwrap();
    assert_eq!(sixteen.columns.len(), 16);
}

#[test]
fn ap_mtx_01_a_column_named_only_by_digits_is_a_numbered_list() {
    assert!(detect("s", &cells(&ROWS, &["1", "2", "3", "4"])).is_none());
    assert!(detect("s", &cells(&ROWS, &["1 2", "3 4", "5 6", "7 8"])).is_none(), "digits and spaces");
    assert!(detect("s", &cells(&ROWS, &["Part 1", "Part 2", "Part 3", "Part 4"])).is_some());
}

#[test]
fn ap_mtx_01_ninety_percent_of_labels_must_land_in_a_cell() {
    let mut props = cells(&ROWS, &COLUMNS);
    // Two stray one-word labels: 16 of 18 = 88.9%.
    props.push(prop("s1", "Alone", PropertyKind::Number));
    props.push(prop("s2", "Single", PropertyKind::Number));
    assert!(detect("s", &props).is_none());
    // One stray label of 17 is 94.1%: a grid with the stray key outside it.
    props.truncate(17);
    let grid = detect("s", &props).unwrap();
    assert_eq!(grid.filled(), 16);
}

#[test]
fn ap_mtx_01_seventy_five_percent_of_cells_must_be_filled() {
    let rows = ["R0", "R1", "R2", "R3", "R4", "R5"];
    let columns = ["c0", "c1", "c2", "c3"];
    let all = cells(&rows, &columns);
    let without = |gone: &[&str]| -> Vec<PropertyDef> {
        all.iter().filter(|p| !gone.contains(&p.key.as_str())).cloned().collect()
    };
    // 24 cells: 17 filled is 70.8%, 18 is exactly 75%.
    let seventeen = without(&["R0_c0", "R0_c1", "R0_c2", "R1_c0", "R1_c1", "R1_c2", "R2_c3"]);
    assert_eq!(seventeen.len(), 17);
    assert!(detect("s", &seventeen).is_none());
    let eighteen = without(&["R0_c0", "R0_c1", "R0_c2", "R1_c0", "R1_c1", "R1_c2"]);
    assert_eq!(eighteen.len(), 18);
    let grid = detect("s", &eighteen).unwrap();
    assert_eq!((grid.cells(), grid.filled()), (24, 18));
    // Columns are in the order they are first seen, which row R0 (holding only c3) starts.
    assert_eq!(grid.columns, ["c3", "c0", "c1", "c2"]);
    assert_eq!(grid.key(0, 0), Some("R0_c3"));
    assert_eq!(grid.key(0, 1), None, "a missing cell is empty");
    assert_eq!(grid.key(2, 1), Some("R2_c0"));
}

#[test]
fn ap_mtx_01_two_keys_on_one_cell_reject_the_grid() {
    let mut props = cells(&ROWS, &COLUMNS);
    props.push(prop("dup", "zombie HEAD", PropertyKind::Number));
    assert!(detect("s", &props).is_none());
}

#[test]
fn ap_mtx_01_an_ending_needs_three_labels_to_be_a_column() {
    // Rows share every ending but each row has its own column word: no ending reaches three labels.
    let props: Vec<PropertyDef> =
        (0..16).map(|i| prop(&format!("k{i}"), &format!("Row{} Col{}", i / 2, i), PropertyKind::Number)).collect();
    assert!(detect("s", &props).is_none());
}

#[test]
fn ap_mtx_01_the_best_scoring_reading_wins() {
    // Read as one-word endings these are 4 rows by 4 columns; the two-word reading finds no shared ending, so the
    // one-word reading is the only grid and is returned whatever order the readings are tried in.
    let grid = detect(
        "s",
        &cells(&["North Wing", "South Wing", "East Wing", "West Wing"], &["Door", "Window", "Roof", "Floor"]),
    )
    .unwrap();
    assert_eq!(grid.columns, ["Door", "Window", "Roof", "Floor"]);
    assert_eq!(grid.rows, ["North Wing", "South Wing", "East Wing", "West Wing"]);
}
