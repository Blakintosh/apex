//! The record and parts codecs and the record table's edits (Apex.Shots' RecordChecks codec part, EditorPassChecks'
//! parts, paste and undo-text checks, GdtxGrammarChecks' hidden-column rows), as explicit cases.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, reason = "a test fails by panicking")]

mod common;

use ap_ext::manifest::{DisplayColumn, Manifest, RecordList};
use ap_ext::parts::{self, Fill};
use ap_ext::{loader, records, table};
use ap_model::record::Values;
use common::*;

fn kick(wt: &Manifest) -> &RecordList {
    wt.records().find(|r| r.def.key == "wtKick#").unwrap()
}

fn slot(wt: &Manifest) -> &RecordList {
    wt.records().find(|r| r.def.key == "wtAdditiveSlot#").unwrap()
}

/// The fixture's kick table with its columns shown one by one (no `combine`), as the C#'s `PlainTablesDir` makes it.
fn plain_kick() -> RecordList {
    let json = std::fs::read_to_string(group("main").join("weapon-tech").join(loader::FILE_NAME)).unwrap();
    let start = json.find("\"combine\"").unwrap();
    let end = json[start..].find("] } ],").unwrap() + start + "] } ],".len();
    let stripped = format!("{}{}", &json[..start], &json[end..]);
    let mut d = Vec::new();
    let m = loader::read_bytes(stripped.as_bytes(), &group("main").join("weapon-tech").join(loader::FILE_NAME), &mut d)
        .unwrap();
    kick(&m).clone()
}

fn none(_: &str, _: &str) -> bool {
    true
}

#[test]
fn ap_ext_13_records_parse_and_format_back_as_written() {
    let wt = weapon_tech();
    let k = kick(&wt);
    for r in
        ["1,0,3,93,1.5,0.35,1.3,1", "0,1,0,-90,0,0,0,0", "1,0,3,93,1.50,0.350,1.3,1e0", " 1, 0 ,3,93,1.5,0.35,1.3,1"]
    {
        let f = records::parse(k, r);
        assert_eq!(records::format(k, &f.cells, &f.extras), r);
    }
    let trailing = records::parse(k, "1,0,3,93,1.5,0.35,1.3,1,");
    assert_eq!(trailing.extras, [""]);
    assert_eq!(records::format(k, &trailing.cells, &trailing.extras), "1,0,3,93,1.5,0.35,1.3,1,");
    assert!(records::problems(k, &trailing, &none).is_empty());
    let extra = records::parse(k, "1,0,3,93,1.5,0.35,1.3,1,# a note");
    assert_eq!(extra.extras, ["# a note"]);
    let p = records::problems(k, &extra, &none);
    assert!(p.len() == 1 && p[0].contains("after Pitch scale"), "{p:?}");
    let odd = records::parse(k, r"1,2,1.5,a\b,,0.1,0.2");
    let p = records::problems(k, &odd, &none);
    assert!(odd.cells[3] == r"a\b" && odd.cells[7].is_empty());
    for e in [
        "Target: ‘2’ isn't one of 0, 1.",
        "From shot: 1.5 isn't a whole number.",
        r"Direction: ‘a\b’ is not a number.",
        "Deviation is empty.",
        "Pitch scale is empty.",
    ] {
        assert!(p.iter().any(|x| x == e), "{e}: {p:?}");
    }
    let empty = records::parse(k, "");
    assert!(empty.cells.iter().all(String::is_empty));
    assert_eq!(records::problems(k, &empty, &none).len(), 8);
    assert_eq!(records::format(k, &empty.cells, &[]), ",,,,,,,");
}

#[test]
fn ap_ext_13_slot_lines_prefixes_optional_and_named_columns() {
    let wt = weapon_tech();
    let s = slot(&wt);
    let line = records::parse(s, r"bullet,slot:bullets,vm\ak47_bullets,1,30,side:left");
    assert_eq!(line.cells, ["bullet", "bullets", r"vm\ak47_bullets", "1", "30", "left"]);
    assert_eq!(records::format(s, &line.cells, &line.extras), r"bullet,slot:bullets,vm\ak47_bullets,1,30,side:left");
    let early = records::parse(s, "empty,slot:empty,vm_empty,side:left,0.5");
    assert_eq!(early.cells, ["empty", "empty", "vm_empty", "0.5", "", "left"]);
    assert_eq!(records::format(s, &early.cells, &early.extras), "empty,slot:empty,vm_empty,0.5,side:left");
    let short = records::parse(s, "recoil,slot:recoil,vm_recoil");
    assert_eq!(records::format(s, &short.cells, &[]), "recoil,slot:recoil,vm_recoil");
    assert!(records::problems(s, &short, &none).is_empty());
    let said = |r: &str| records::problems(s, &records::parse(s, r), &none).join(" | ");
    for (r, p) in [
        ("bullet,slot:bullets,vm_b,1", "A bullet line needs a mag size above 0 after the weight."),
        ("bullet,slot:bullets,vm_b,1,0", "A bullet line needs a mag size above 0 after the weight."),
        (
            "recoil,slot:recoil,vm_r,1,1,side:left",
            "side:left works on empty and bullets only: there is no left recoil layer.",
        ),
        ("empty,slot:recoil_ads,vm_r", "slot:recoil_ads takes a recoil line."),
        ("bullet,slot:empty_left,vm_e,1,30", "slot:empty_left takes an empty line."),
        (
            "bullet,slot:bullets,vm_b,,30",
            "Weight is empty but Mag or rate is set: fill it in, or clear Mag or rate too.",
        ),
        ("bullet,bullets,vm_b,1,30", "Purpose should start with slot:"),
        ("bullet,slot:bullets,vm_b,1,30,side:both", "Side: ‘both’ isn't one of right, left."),
        ("melee,slot:bullets,vm_b,1,30", "Kind: ‘melee’ isn't one of empty, bullet, recoil."),
    ] {
        assert!(said(r).contains(p), "{r} → {}", said(r));
    }
    assert_eq!(said(r"bullet,slot:bullets,vm\b,1,30,side:left"), "");
    let rows: Vec<_> = [
        "bullet,slot:bullets,a,1,30",
        "bullet,slot:bullets,b,1,30,side:right",
        "bullet,slot:bullets,c,1,30,side:left",
        "empty,slot:empty,d",
    ]
    .iter()
    .map(|r| records::parse(s, r))
    .collect();
    assert_eq!(records::repeats(s, &rows), [None, Some(0), None, None]);
}

#[test]
fn ap_ext_12_numbered_keys_and_the_joined_value() {
    let wt = weapon_tech();
    let k = kick(&wt);
    let values: Values = [
        ("wtKick10", "j"),
        ("wtKick2", "b"),
        ("wtKickPct", "x"),
        ("wtKick", "y"),
        ("WTKICK1", "a"),
        ("wtKick01", "a0"),
        ("wtKick3a", "z"),
    ]
    .into_iter()
    .map(|(k, v)| (k, v.to_owned()))
    .collect();
    let keys: Vec<String> = records::rows(values.iter(), k).into_iter().map(|r| r.key).collect();
    assert_eq!(keys, ["WTKICK1", "wtKick01", "wtKick2", "wtKick10"]);
    assert_eq!(records::join(Vec::<String>::new()), "");
    assert_eq!(records::join([""]), "\n");
    assert_eq!(records::split("\n"), [""]);
    assert_eq!(records::split("a\nb\n"), ["a", "b"]);
    assert!(records::split("").is_empty());
    let keyed: Vec<String> = records::keys(k, &["a".into(), "b".into()]).into_iter().map(|(k, _)| k).collect();
    assert_eq!(keyed, ["wtKick1", "wtKick2"]);
}

#[test]
fn ap_ext_13_parts_an_edit_writes_its_part_alone() {
    let wt = weapon_tech();
    let spring = wt.fields().find(|f| f.def.key == "wtSpringViewHip").unwrap().parts.clone().unwrap();
    let keys: Vec<&str> = spring.iter().map(|p| p.key.as_str()).collect();
    assert_eq!(keys, ["accel", "retAccelScale", "retSpeedCurveScale", "maxPitch", "maxYaw"]);
    assert!(spring[0].has_range() && spring[0].min == 0.0 && spring[0].max == 1000.0);
    for (value, index, part, expected) in [
        (" 30, 1.5 ,,4", 1, "2", " 30,2,,4"),
        (" 30, 1.5 ,,4", 1, "1.5", " 30, 1.5 ,,4"),
        ("30,1", 3, "9", "30,1,,9"),
        ("1,2,3,4,5,6,# note", 0, "9", "9,2,3,4,5,6,# note"),
        ("1,2,", 0, "9", "9,2,"),
        ("1,2,3", 2, "", "1,2"),
        ("1,2,3", 1, "", "1,,3"),
        ("1,2,,", 1, "", "1"),
        ("", 0, "7", "7"),
        ("", 2, "", ""),
        (r"a\b,2", 1, "3", r"a\b,3"),
    ] {
        assert_eq!(parts::set(value, index, part, &spring), expected, "'{value}' part {} = '{part}'", index + 1);
    }
    let fire = wt.fields().find(|f| f.def.key == "wtSwayAdvFire").unwrap().parts.clone().unwrap();
    assert_eq!(parts::set("300", 4, "0.7", &fire), "300,,,,0.7");
    assert_eq!(parts::set("300,200,200,0.5", 4, "", &fire), "300,200,200,0.5");

    let said = |v: &str| {
        parts::problems(&spring, v, &none)
            .into_iter()
            .map(|(i, m)| format!("{}:{m}", i.map_or(-1, |i| i as i64)))
            .collect::<Vec<_>>()
            .join(" | ")
    };
    assert_eq!(said(""), "");
    assert_eq!(said("30,1"), "2:Return curve is empty. | 3:Max climb is empty. | 4:Max drift is empty.");
    assert_eq!(said("30,1,1,4,2"), "");
    assert_eq!(
        said("2000,x,1,4,2,9"),
        "0:Stiffness: 2000 is outside 0–1000. | 1:Return speed: ‘x’ is not a number. | -1:There is a value after Max drift that isn't one of its parts; it is kept as written."
    );
    assert_eq!(said("30,1,1,4,2,"), "");
    let msgs: Vec<String> = parts::problems(&fire, "300.5,200,200,0.5", &none).into_iter().map(|(_, m)| m).collect();
    assert_eq!(msgs, ["Fire (ms): 300.5 isn't a whole number."]);
    assert_eq!(parts::changed(&spring, "30,1,1,4,2", "30,2,1,4,2").as_deref(), Some("Return speed"));
    assert_eq!(parts::changed(&spring, "30,1,1,4,2", "31,2,1,4,2").as_deref(), Some("Stiffness and Return speed"));
    assert_eq!(parts::changed(&spring, "1", "2,2,2").as_deref(), Some("3 parts"));
    assert_eq!(parts::changed(&spring, " 30", "30"), None);
    assert_eq!(
        parts::summary(&parts::problems(&spring, " 30, 1.5 ,,4", &none)).as_deref(),
        Some("Return curve is empty. (1 more)")
    );
    assert_eq!(parts::describe(&spring, " 30, 1.5 ,,4", " 30,2,,4"), ("Return speed: 1.5".into(), "2".into()));
}

#[test]
fn ap_ext_13_parts_a_comma_list_fills_the_parts() {
    let wt = weapon_tech();
    let spring = wt.fields().find(|f| f.def.key == "wtSpringViewHip").unwrap().parts.clone().unwrap();
    let label = "Spring, view, hip";
    let base = " 30, 1.5 ,,4";
    assert_eq!(parts::fill_from(base, 3, "2200,0.06,1,10,10", &spring, label), Fill::Value("2200,0.06,1,10,10".into()));
    assert_eq!(parts::fill_from(base, 0, "7,8,9,10,11", &spring, label), Fill::Value("7,8,9,10,11".into()));
    assert_eq!(parts::fill_from(base, 1, "7,8", &spring, label), Fill::Value(" 30,7,8,4".into()));
    assert_eq!(
        parts::fill_from(base, 2, "1,2,3,4,5,6", &spring, label),
        Fill::Refused("That's 6 values; Spring, view, hip has 5 parts.".into())
    );
    assert_eq!(
        parts::fill_from(base, 3, "1,2,3", &spring, label),
        Fill::Refused("That's 3 values; only 2 parts from Max climb on.".into())
    );
    assert!(parts::is_list_paste("1,2") && parts::is_list_paste("2200,0.06,1,10,10"));
    assert!(!parts::is_list_paste("1,234") && !parts::is_list_paste("-12,345.5") && !parts::is_list_paste("6"));
}

#[test]
fn ap_tbl_49_pasted_lines_are_records_cells_or_keyed_lines() {
    let wt = weapon_tech();
    let parsed = records::parse_rows(
        kick(&wt),
        "0,0,1,90,0.5,0.1,0.2,1\r\n\r\n1\t1\t2\t91\t0.5\t0.1\t0.2\t1\n\"wtKick7\" \"0,1,3,92,0,0,0,1\"\nwtKick2 = 1,1,4,93,0,0,0,1\nwtTilt = 1,2\n",
    );
    assert_eq!(
        parsed,
        ["0,0,1,90,0.5,0.1,0.2,1", "1,1,2,91,0.5,0.1,0.2,1", "0,1,3,92,0,0,0,1", "1,1,4,93,0,0,0,1", "wtTilt = 1,2"]
    );
    assert!(table::is_rows("a,b") && table::is_rows("a\nb") && table::is_rows("a\tb") && !table::is_rows("  x  "));
}

#[test]
fn ap_ext_15_combined_columns_show_the_choice_and_write_each_column() {
    let wt = weapon_tech();
    let k = kick(&wt);
    let applies = DisplayColumn::Combine(0);
    let row = " 1 , 0 ,3,93,1.5,0.35,1.3,1";
    assert_eq!(records::display_cell(k, &records::parse(k, row), applies), "1,0");
    assert_eq!(records::display_cell(k, &records::parse(k, "2,0,4,90,1,0.3,1.2,1"), applies), "2,0");
    assert_eq!(k.combines[0].def.choice_label("2,0"), "custom: 2,0");
    assert_eq!(table::edit_cell(k, row, applies, "0,1").as_deref(), Some("0,1,3,93,1.5,0.35,1.3,1"));
    assert_eq!(table::edit_cell(k, row, applies, "1,0"), None, "picking the choice a row matches writes nothing");
    assert_eq!(
        table::edit_cell(k, row, DisplayColumn::Column(3), "94").as_deref(),
        Some(" 1 , 0 ,3,94,1.5,0.35,1.3,1")
    );
    assert_eq!(table::accessible_name(k, DisplayColumn::Column(2), 1), "From shot row 1");
}

#[test]
fn ap_tbl_51_the_tables_edits_and_their_words() {
    let k = plain_kick();
    assert_eq!(k.display_columns().len(), 8);
    let rows: Vec<String> =
        vec![" 1, 0 ,3,93,1.5,0.35,1.3,1,".into(), r"0,1,2,a\b,,,,".into(), "0,0,10,100,5.0,0.05,1.0,1".into()];
    assert_eq!(table::count_text(&k, rows.len()), "3 of 24");
    // Add puts a copy of the row above below it.
    let added = table::insert(&k, &rows, 1).unwrap();
    assert_eq!(added[1], added[0]);
    assert_eq!(
        table::describe_step("Kick patterns", &records::join(&rows), &records::join(&added)),
        "adding row 2 to Kick patterns"
    );
    let moved = table::move_row(&added, 2, -2).unwrap();
    assert_eq!(moved[0], rows[1]);
    assert_eq!(
        table::describe_step("Kick patterns", &records::join(&added), &records::join(&moved)),
        "Kick patterns rows 1 and 3"
    );
    assert!(table::move_row(&added, 0, -1).is_none() && table::move_row(&added, 3, 1).is_none());
    let mut full = rows.clone();
    while let Some(next) = table::insert(&k, &full, full.len()) {
        full = next;
    }
    assert_eq!(full.len(), 24);
    assert!(!table::can_add(&k, 24));
    assert_eq!(table::add_tip(&k, 24), "Kick patterns holds up to 24 rows");
    assert_eq!(table::add_tip(&k, 3), "Add a row (Ctrl+Enter in a row adds a copy of it below)");

    // Paste: replaces from the row pasted at, adds past the last; rows past the limit are left out.
    let two: Vec<String> = vec![" 1 , 0 ,3,93,1.5,0.35,1.3,1".into(), "2,0,4,90,1,0.3,1.2,1".into()];
    let p = table::paste(
        &k,
        &two,
        1,
        &["0,0,1,90,0.5,0.1,0.2,1".into(), "1,1,2,91,0.5,0.1,0.2,1".into(), "0,1,3,92,0,0,0,1".into()],
    );
    assert_eq!((p.replaced, p.added, p.left_out), (1, 2, 0));
    assert_eq!(p.rows[0], two[0]);
    assert_eq!(
        table::describe_step("Kick patterns", &records::join(&two), &records::join(&p.rows)),
        "Kick patterns from 2 rows to 4 rows"
    );
    let thirty: Vec<String> = (0..30).map(|i| format!("0,0,{i},90,0,0,0,1")).collect();
    let p = table::paste(&k, &two, 2, &thirty);
    assert_eq!((p.replaced, p.added, p.left_out, p.rows.len()), (0, 22, 8, 24));
    assert_eq!(
        table::paste_status(&k, 2, &p, 0, "Ctrl+Z"),
        "Pasted into Kick patterns: added 22 rows. 8 more didn't fit: it holds up to 24. Ctrl+Z undoes it."
    );
    let bad = table::paste(&k, &two, 2, &["1,0,x,90,0,0,0,1".into()]);
    let v = table::validate(&k, &bad.rows, &none);
    assert!(v.rows[2].as_deref().unwrap().contains("From shot"));
    assert_eq!(table::copy(&two), " 1 , 0 ,3,93,1.5,0.35,1.3,1\r\n2,0,4,90,1,0.3,1.2,1");
    assert_eq!(table::copy_status(&k, 1, 1), "Copied Kick patterns row 1. Ctrl+V in a table pastes it.");

    // Undo words.
    let a = records::join(&two);
    let swapped = records::join(&[two[1].clone(), two[0].clone()]);
    assert_eq!(table::describe_step("Kick patterns", &a, &swapped), "Kick patterns rows 1 and 2");
    assert_eq!(
        table::describe_step("Kick patterns", &a, &records::join(&two[1..])),
        "removing row 1 from Kick patterns"
    );
    assert_eq!(
        table::describe(&a, &swapped),
        ("row 1:  1 , 0 ,3,93,1.5,0.35,1.3,1".into(), "2,0,4,90,1,0.3,1.2,1".into())
    );

    // The table's problem: its first bad row's, and how many more.
    let v = table::validate(&k, &rows, &none);
    assert!(v.table.as_deref().unwrap().starts_with(r"Row 2: Direction: ‘a\b’ is not a number."), "{:?}", v.table);
    assert!(v.rows[1].is_some() && v.rows[0].is_none());
}

#[test]
fn ap_ext_13_hidden_columns_in_new_edited_and_pasted_rows() {
    let loaded = loader::load_all(&group("grammar"));
    let grammar = loaded.manifests.iter().find(|m| m.id == "grammar").unwrap();
    let rows_list = grammar.records().find(|r| r.def.key == "grRow#").unwrap();
    let rows: Vec<String> = vec!["1,2,0.5".into(), "3,4".into()];
    let v = table::validate(rows_list, &rows, &none);
    assert!(v.rows[0].is_none());
    assert_eq!(
        v.rows[1].as_deref(),
        Some("Scale is empty. The table doesn't show it; changing any cell of the row writes 1.")
    );
    assert!(!table::matches_more(rows_list, "scale") && table::matches_more(rows_list, "A"));
    // A cell edit keeps the row's hidden value; a row missing it gets the default.
    let r0 = table::edit_cell(rows_list, &rows[0], DisplayColumn::Column(0), "7").unwrap();
    let r1 = table::edit_cell(rows_list, &rows[1], DisplayColumn::Column(1), "9").unwrap();
    assert_eq!(records::join([&r0, &r1]), "7,2,0.5\n3,9,1\n");
    // New rows hold the default, also when copying a row whose hidden value differs.
    let edited = vec![r0, r1];
    assert_eq!(table::insert(rows_list, &edited, 1).unwrap()[1], "7,2,1");
    assert_eq!(table::insert(rows_list, &[], 0).unwrap()[0], "0,0,1");
    // Pasted rows keep their hidden value, and get the default when they have none.
    let pasted = records::parse_rows(rows_list, "5\t6\t0.25\r\n8,9\r\n");
    let p = table::paste(rows_list, &edited, 2, &pasted);
    assert_eq!(records::join(&p.rows), "7,2,0.5\n3,9,1\n5,6,0.25\n8,9,1\n");
    assert_eq!(p.added, 2);
    assert_eq!(
        table::column_tip(rows_list, DisplayColumn::Column(0)),
        "A\n\nStored as the a field of each grRow# row.\n\nEmpty means 0."
    );
}

#[test]
fn ap_ext_05_ranges_both_or_neither_and_toggle_defaults() {
    let loaded = loader::load_all(&group("edges"));
    let m = loaded.manifests.iter().find(|m| m.id == "comments").unwrap();
    let f = |k: &str| &m.fields().find(|f| f.def.key == k).unwrap().def;
    assert!(!f("cmA").has_range(), "max not above min: no range");
    assert!(f("cmB").has_range() && f("cmB").step == 1.0, "a range of 250 steps by a unit");
    assert!(f("cmC").has_range() && f("cmC").step == 0.01);
    assert_eq!(f("cmD").default, "0", "a toggle's default that isn't 0 or 1 is 0");
    let wt = weapon_tech();
    let maintain = &wt.fields().find(|f| f.def.key == "wtKickMaintain").unwrap().def;
    // Out of range warns, never clamps.
    assert_eq!(ap_model::validate::check(maintain, "2", &none, false, None).as_deref(), Some("2 is outside 0–1"));
}

#[test]
fn ap_ext_14_row_problems_are_said_never_rewritten() {
    let wt = weapon_tech();
    let s = slot(&wt);
    let rows: Vec<String> = vec!["bullet,slot:bullets,a,1,30".into(), "bullet,slot:bullets,b,1,30,side:right".into()];
    let v = table::validate(s, &rows, &none);
    assert_eq!(v.rows[1].as_deref(), Some("Same purpose and side as row 1: weapon-tech uses the first."));
    assert_eq!(v.table.as_deref(), Some("Row 2: Same purpose and side as row 1: weapon-tech uses the first."));
    assert_eq!(records::unique_labels(s), "purpose and side");
    let record = "bullet,bullets,vm_b,1,30";
    let before = record.to_owned();
    let _ = records::problems(s, &records::parse(s, record), &none);
    assert_eq!(record, before);
}

#[test]
fn ap_tbl_35_the_table_is_one_value_its_rows_joined() {
    let wt = weapon_tech();
    let k = kick(&wt);
    let rows = vec!["a".to_owned(), String::new(), "c".to_owned()];
    let joined = records::join(&rows);
    assert_eq!(joined, "a\n\nc\n");
    assert_eq!(records::split(&joined), rows);
    let keys: Vec<String> = records::keys(k, &rows).into_iter().map(|(k, _)| k).collect();
    assert_eq!(keys, ["wtKick1", "wtKick2", "wtKick3"]);
}

#[test]
fn ap_tbl_37_column_tooltips() {
    let wt = weapon_tech();
    let k = kick(&wt);
    let tip = table::column_tip(k, DisplayColumn::Combine(0));
    assert!(
        tip.ends_with("\n\nStored as the ads and gun fields of each wtKick# row; a choice sets them together."),
        "{tip}"
    );
    let s = slot(&wt);
    let purpose = table::column_tip(s, DisplayColumn::Column(1));
    assert!(
        purpose.contains("Stored as the purpose field of each wtAdditiveSlot# row. Written as slot:<value>."),
        "{purpose}"
    );
    let weight = table::column_tip(s, DisplayColumn::Column(3));
    assert!(weight.contains("\n\nEmpty means 1.") && weight.ends_with("\n\nOptional."), "{weight}");
}

#[test]
fn ap_tbl_52_problems_and_the_row_limit() {
    let loaded = loader::load_all(&group("grammar"));
    let grammar = loaded.manifests.iter().find(|m| m.id == "grammar").unwrap();
    let list = grammar.records().find(|r| r.def.key == "grRow#").unwrap();
    let rows: Vec<String> = (0..10).map(|i| format!("{i},{i},1")).collect();
    let v = table::validate(list, &rows, &none);
    assert_eq!(v.table.as_deref(), Some("10 rows; grammar reads the first 8."));
    let bad: Vec<String> = vec!["x,1,1".into(), "y,1,1".into(), "z,1,1".into()];
    let v = table::validate(list, &bad, &none);
    assert_eq!(v.table.as_deref(), Some("Row 1: A: ‘x’ is not a number. (2 more rows with problems)"));
    assert_eq!(table::count_text(list, 3), "3 of 8");
    let tail = grammar.records().find(|r| r.def.key == "grTail#").unwrap();
    assert_eq!((table::count_text(tail, 1), table::count_text(tail, 2)), ("1 row".to_owned(), "2 rows".to_owned()));
}

#[test]
fn ap_tbl_57_the_form_reserves_the_tables_height() {
    assert_eq!(table::reserved_height(0), 30.0 + 20.0 + 28.0 + 26.0 + 6.0);
    assert_eq!(table::reserved_height(3), 30.0 + 20.0 + 84.0 + 26.0 + 6.0);
}

#[test]
fn ap_tbl_53_the_count_beside_the_label() {
    let wt = weapon_tech();
    assert_eq!(table::count_text(kick(&wt), 3), "3 of 24");
    assert_eq!(table::count_text(slot(&wt), 1), "1 row");
    assert_eq!(table::count_text(slot(&wt), 0), "0 rows");
    assert_eq!(table::display_value(2), "2 rows");
}
