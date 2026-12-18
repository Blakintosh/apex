//! The splice, byte for byte: the C# golden splices (Apex.Shots SaveChecks, GdtxGrammarChecks, ExtensionSaveChecks,
//! WeaponClassChecks) ported to the splice level, plus one test per behaviour of GdtSplicer.

#![allow(clippy::unwrap_used, reason = "test helpers: an unwrap that fails is a failed test")]

use ap_gdt::edits::{AssetConflictKind, AssetEdit, DiskRef, KeyConflict, ValueMap};
use ap_gdt::encoding::GdtEncoding;
use ap_gdt::layout::{self, AssetSpan, Layout};
use ap_gdt::splice::{self, EMPTY_FILE, SpliceProblem, SpliceResult, TextFault, TextRole};

const GOLDEN_BASE: &[u8] = include_bytes!("fixtures/write/golden_base.gdt");
const WEAPON_GDTX: &[u8] = include_bytes!("fixtures/write/weapon.gdtx");

fn enc() -> GdtEncoding {
    GdtEncoding::western()
}

fn bytes(s: &str) -> Vec<u8> {
    enc().encode(s).unwrap().into_owned()
}

fn text(b: &[u8]) -> String {
    enc().decode(b).into_owned()
}

fn base() -> String {
    text(GOLDEN_BASE)
}

/// The `nth` asset called `name` in `file`.
fn span_n(file: &[u8], name: &str, nth: usize) -> AssetSpan {
    Layout::scan(file, enc()).assets.into_iter().filter(|a| a.name == name).nth(nth).unwrap()
}

/// An edit of an existing asset that changes nothing yet, with what Apex read as its baseline (as the planner makes).
fn existing(file: &[u8], name: &str) -> AssetEdit {
    existing_at(file, &span_n(file, name, 0))
}

fn existing_at(file: &[u8], a: &AssetSpan) -> AssetEdit {
    let parent = a.is_derived.then(|| a.type_or_parent.clone());
    AssetEdit {
        disk: Some(DiskRef {
            name: a.name.clone(),
            parent: parent.clone(),
            body_offset: a.body_start,
            gdf_type: (!a.is_derived).then(|| a.type_or_parent.clone()),
        }),
        name: a.name.clone(),
        gdf_type: if a.is_derived { String::new() } else { a.type_or_parent.clone() },
        parent,
        baseline: Some(layout::read_values(a.body(file), enc())),
        ..AssetEdit::default()
    }
}

fn set(mut e: AssetEdit, pairs: &[(&str, Option<&str>)]) -> AssetEdit {
    let map = e.set.get_or_insert_with(ValueMap::new);
    for (k, v) in pairs {
        map.insert(*k, v.map(str::to_string));
    }
    e
}

fn values(pairs: &[(&str, &str)]) -> ValueMap<String> {
    pairs.iter().map(|(k, v)| (*k, (*v).to_string())).collect()
}

fn new_root(name: &str, kind: &str, pairs: &[(&str, &str)]) -> AssetEdit {
    AssetEdit { name: name.into(), gdf_type: kind.into(), full: Some(values(pairs)), ..AssetEdit::default() }
}

fn run(file: &[u8], edits: &[AssetEdit], sidecar: bool) -> SpliceResult {
    splice::splice(file, edits, sidecar, enc()).unwrap()
}

/// Splices and expects success; returns the new file as text.
fn ok(file: &[u8], edits: &[AssetEdit]) -> String {
    ok_as(file, edits, false)
}

fn ok_as(file: &[u8], edits: &[AssetEdit], sidecar: bool) -> String {
    let r = run(file, edits, sidecar);
    assert!(r.problems.is_empty(), "problems: {:?}", r.problems);
    assert!(r.conflicts.is_empty(), "conflicts: {:?}", r.conflicts);
    text(&r.bytes.unwrap())
}

fn problems(file: &[u8], edits: &[AssetEdit], sidecar: bool) -> Vec<String> {
    let r = run(file, edits, sidecar);
    assert!(r.bytes.is_none());
    r.problems.iter().map(ToString::to_string).collect()
}

// ═══ Golden splices (SaveChecks.GoldenSpliceChecks) ═════════════════════════

#[test]
fn ap_data_17_a_value_edit_changes_only_that_value() {
    let out = ok(GOLDEN_BASE, &[set(existing(GOLDEN_BASE, "base_gun"), &[("damage", Some("45"))])]);
    assert_eq!(out, base().replace("\"damage\" \"40\"", "\"damage\" \"45\""));
}

#[test]
fn ap_data_18_new_keys_go_in_ape_order_and_removing_every_override_leaves_apes_empty_body() {
    let e = set(
        existing(GOLDEN_BASE, "base_gun_up"),
        &[("clipSize", Some("60")), ("zzLast", Some("1")), ("_first", Some("x"))],
    );
    let out = ok(GOLDEN_BASE, &[e]);
    let up = "\t\"base_gun_up\" [ \"base_gun\" ]\r\n\t{\r\n\t\t\"damage\" \"80\"\r\n";
    assert_eq!(
        out,
        base().replace(
            up,
            "\t\"base_gun_up\" [ \"base_gun\" ]\r\n\t{\r\n\t\t\"_first\" \"x\"\r\n\t\t\"clipSize\" \"60\"\r\n\t\t\"damage\" \"80\"\r\n\t\t\"zzLast\" \"1\"\r\n"
        )
    );

    let file = bytes(&out);
    let e = set(
        existing(&file, "base_gun_up"),
        &[("damage", None), ("_first", None), ("clipSize", None), ("zzLast", None)],
    );
    let emptied = ok(&file, &[e]);
    assert_eq!(
        emptied,
        base().replace(
            "\t\"base_gun_up\" [ \"base_gun\" ]\r\n\t{\r\n\t\t\"damage\" \"80\"\r\n\t}\r\n",
            "\t\"base_gun_up\" [ \"base_gun\" ]\r\n\t{\r\n\t}\r\n"
        )
    );

    let file = bytes(&emptied);
    let refilled = ok(&file, &[set(existing(&file, "base_gun_up"), &[("damage", Some("81"))])]);
    assert_eq!(refilled, base().replace("\"damage\" \"80\"", "\"damage\" \"81\""));
}

#[test]
fn ap_data_17_rename_rewrites_the_name_the_derivers_parent_and_the_reference_only() {
    let mut gun = existing(GOLDEN_BASE, "base_gun");
    gun.name = "hero_gun".into();
    let mut up = existing(GOLDEN_BASE, "base_gun_up");
    up.parent = Some("hero_gun".into());
    let other = set(existing(GOLDEN_BASE, "other"), &[("weapon", Some("hero_gun"))]);
    let out = ok(GOLDEN_BASE, &[gun, up, other]);
    assert_eq!(
        out,
        base()
            .replace("\"base_gun\" (", "\"hero_gun\" (")
            .replace("[ \"base_gun\" ]", "[ \"hero_gun\" ]")
            .replace("\"weapon\" \"base_gun\"", "\"weapon\" \"hero_gun\"")
    );
}

#[test]
fn ap_data_17_delete_removes_exactly_the_block() {
    let e = AssetEdit { delete: true, ..existing(GOLDEN_BASE, "other") };
    let out = ok(GOLDEN_BASE, &[e]);
    assert_eq!(
        out,
        base().replace(
            "\t\"other\" ( \"xmodel.gdf\" )\r\n\t{\r\n\t\t\"filename\" \"a\\\\b\\c.xmodel_bin\"\r\n\t\t\"type\" \"rigid\"\r\n\t\t\"weapon\" \"base_gun\"\r\n\t}\r\n",
            ""
        )
    );
}

#[test]
fn ap_data_17_new_and_duplicated_assets_are_appended_in_the_files_form() {
    let fresh = new_root("new_gun", "bulletweapon", &[("b", "2"), ("A", "1"), ("_c", "3")]);
    let copy = AssetEdit {
        name: "base_gun_up_copy".into(),
        gdf_type: "bulletweapon".into(),
        parent: Some("base_gun".into()),
        full: Some(values(&[("damage", "80")])),
        ..AssetEdit::default()
    };
    let r = run(GOLDEN_BASE, &[fresh, copy], false);
    let out = text(r.bytes.as_ref().unwrap());
    let b = base();
    assert_eq!(
        out,
        b[..b.len() - 3].to_string()
            + "\t\"new_gun\" ( \"bulletweapon.gdf\" )\r\n\t{\r\n\t\t\"_c\" \"3\"\r\n\t\t\"A\" \"1\"\r\n\t\t\"b\" \"2\"\r\n\t}\r\n"
            + "\t\"base_gun_up_copy\" [ \"base_gun\" ]\r\n\t{\r\n\t\t\"damage\" \"80\"\r\n\t}\r\n}\r\n"
    );
    // Both are placed, each existing asset survives under its old offset.
    assert_eq!(r.placed[&0].name, "new_gun");
    assert_eq!(r.placed[&1].name, "base_gun_up_copy");
    assert_eq!(r.survivors.len(), 3);
    for a in Layout::scan(GOLDEN_BASE, enc()).assets {
        assert_eq!(r.survivors[&a.body_start].name, a.name);
    }
}

#[test]
fn ap_data_17_a_new_gdt_is_apes_empty_file_plus_its_assets() {
    let out = ok(EMPTY_FILE, &[new_root("n1", "xmodel", &[("filename", "x.xmodel_bin")])]);
    assert_eq!(out, "{\r\n\t\"n1\" ( \"xmodel.gdf\" )\r\n\t{\r\n\t\t\"filename\" \"x.xmodel_bin\"\r\n\t}\r\n}\r\n");
    let r = run(EMPTY_FILE, &[], false);
    assert_eq!(r.bytes.as_deref(), Some(b"{\r\n}\r\n".as_slice()));
    assert!(!r.changed);
}

#[test]
fn ap_data_19_an_lf_file_with_spaces_and_no_final_newline_keeps_all_three() {
    let file = include_bytes!("fixtures/write/lf_spaces_no_final_newline.gdt");
    let want = include_bytes!("fixtures/write/lf_spaces_no_final_newline.expected.gdt");
    let out = ok(file, &[set(existing(file, "a"), &[("j", Some("2"))]), new_root("b", "x", &[("k", "3")])]);
    assert_eq!(out.as_bytes(), want.as_slice());
}

#[test]
fn ap_data_20_values_a_gdt_cant_hold_are_refused_and_nothing_is_written() {
    let other = || existing(GOLDEN_BASE, "other");
    assert_eq!(
        problems(GOLDEN_BASE, &[set(other(), &[("type", Some("say \"hi\""))])], false),
        ["other · type contains a double quote, which a GDT can't hold."]
    );
    assert_eq!(
        problems(GOLDEN_BASE, &[set(other(), &[("type", Some("two\r\nlines"))])], false),
        ["other · type contains a line break, which a GDT can't hold."]
    );
    assert_eq!(
        problems(GOLDEN_BASE, &[set(other(), &[("type", Some("Benét 中文"))])], false),
        ["other · type contains “中”, which a GDT can't hold (windows-1252, as APE writes them)."]
    );
}

#[test]
fn ap_data_17_accents_backslashes_and_braces_are_written_raw_in_the_code_page() {
    let value = "Benét-Mercié \\\\server\\share\\ {braces} ";
    let r = run(GOLDEN_BASE, &[set(existing(GOLDEN_BASE, "other"), &[("type", Some(value))])], false);
    let out = r.bytes.unwrap();
    assert_eq!(text(&out), base().replace("\"type\" \"rigid\"", &format!("\"type\" \"{value}\"")));
    // An accent is one ANSI byte, as APE writes it.
    assert!(out.windows(5).any(|w| w == [b'B', b'e', b'n', 0xE9, b't']));
}

#[test]
fn ap_data_17_an_edit_beside_an_ansi_accent_keeps_its_byte() {
    let ansi =
        base().replace("\t\t\"weapon\" \"base_gun\"", "\t\t\"weapon\" \"base_gun\"\r\n\t\t\"displayName\" \"Benét\"");
    let file = bytes(&ansi);
    let e = existing(&file, "other");
    assert_eq!(e.baseline.as_ref().unwrap().get("displayName").map(String::as_str), Some("Benét"));
    let r = run(&file, &[set(e, &[("type", Some("animated"))])], false);
    let out = r.bytes.unwrap();
    assert_eq!(text(&out), ansi.replace("\"type\" \"rigid\"", "\"type\" \"animated\""));
    assert!(out.windows(3).any(|w| w == [b'n', 0xE9, b't']));
}

#[test]
fn ap_data_17_an_edited_duplicate_key_is_set_in_every_occurrence() {
    let dup =
        "{\r\n\t\"a\" ( \"x.gdf\" )\r\n\t{\r\n\t\t\"k\" \"1\"\r\n\t\t\"m\" \"0\"\r\n\t\t\"K\" \"2\"\r\n\t}\r\n}\r\n";
    let file = bytes(dup);
    let out = ok(&file, &[set(existing(&file, "a"), &[("k", Some("3"))])]);
    assert_eq!(out, dup.replace("\"1\"", "\"3\"").replace("\"2\"", "\"3\""));
    // And removed at every occurrence.
    let out = ok(&file, &[set(existing(&file, "a"), &[("K", None)])]);
    assert_eq!(out, "{\r\n\t\"a\" ( \"x.gdf\" )\r\n\t{\r\n\t\t\"m\" \"0\"\r\n\t}\r\n}\r\n");
}

// ═══ .gdtx (GdtxGrammarChecks, ExtensionSaveChecks) ═════════════════════════

fn block_edit(file: &[u8], set_pairs: &[(&str, Option<&str>)]) -> AssetEdit {
    let a = &Layout::scan(file, enc()).assets[0];
    set(
        AssetEdit {
            disk: Some(DiskRef { name: a.name.clone(), parent: None, body_offset: a.body_start, gdf_type: None }),
            name: a.name.clone(),
            gdf_type: a.type_or_parent.clone(),
            ..AssetEdit::default()
        },
        set_pairs,
    )
}

const COMMENTED_BLOCK: &str = "{\r\n\t\"ar_c_zm\" ( \"weapon-tech\" )\r\n\t{\r\n\t\t// tuned by hand\r\n\t\t\"wtEnabled\" \"1\"\r\n\t\t\"wtKick3\" \"c\" // keep me\r\n\t\t// rows below\r\n\t\t\"wtKick1\" \"a\"\r\n\t\t\"wtKick2\" \"b\"\r\n\t}\r\n}\r\n";

#[test]
fn ap_data_18_gdtx_comments_stay_byte_for_byte_and_the_block_is_spliced_in_place() {
    let file = bytes(COMMENTED_BLOCK);
    let e = block_edit(&file, &[("wtKick1", Some("A")), ("wtKick3", None), ("wtKick2", None), ("wtKick4", Some("d"))]);
    assert_eq!(
        ok_as(&file, &[e], true),
        "{\r\n\t\"ar_c_zm\" ( \"weapon-tech\" )\r\n\t{\r\n\t\t// tuned by hand\r\n\t\t\"wtEnabled\" \"1\"\r\n\t\t// keep me\r\n\t\t// rows below\r\n\t\t\"wtKick1\" \"A\"\r\n\t\t\"wtKick4\" \"d\"\r\n\t}\r\n}\r\n"
    );
}

#[test]
fn ap_data_18_a_gdtx_block_without_comments_is_rewritten_in_row_order() {
    let clean = COMMENTED_BLOCK
        .replace("\t\t// tuned by hand\r\n", "")
        .replace(" // keep me", "")
        .replace("\t\t// rows below\r\n", "");
    let file = bytes(&clean);
    let out = ok_as(&file, &[block_edit(&file, &[("wtKick1", Some("A"))])], true);
    assert_eq!(
        out,
        "{\r\n\t\"ar_c_zm\" ( \"weapon-tech\" )\r\n\t{\r\n\t\t\"wtEnabled\" \"1\"\r\n\t\t\"wtKick1\" \"A\"\r\n\t\t\"wtKick2\" \"b\"\r\n\t\t\"wtKick3\" \"c\"\r\n\t}\r\n}\r\n"
    );
    // A GDT (APE order) never rewrites: the same edit is a plain splice.
    let gdt = clean.replace("weapon-tech", "x.gdf");
    let file = bytes(&gdt);
    assert_eq!(ok(&file, &[block_edit(&file, &[("wtKick1", Some("A"))])]), gdt.replace("\"a\"", "\"A\""));
}

#[test]
fn ap_data_18_gdtx_rewrite_keeps_numbered_rows_numeric_and_respects_untouched_tables() {
    // wtKick10 before wtKick2 is out of order for a .gdtx: rewritten, with a new row in its numeric place.
    let file = bytes(
        "{\r\n\t\"g\" ( \"weapon-tech\" )\r\n\t{\r\n\t\t\"wtKick1\" \"a\"\r\n\t\t\"wtKick10\" \"j\"\r\n\t\t\"wtKick2\" \"b\"\r\n\t}\r\n}\r\n",
    );
    let out = ok_as(&file, &[block_edit(&file, &[("wtKick3", Some("c"))])], true);
    assert_eq!(
        out,
        "{\r\n\t\"g\" ( \"weapon-tech\" )\r\n\t{\r\n\t\t\"wtKick1\" \"a\"\r\n\t\t\"wtKick2\" \"b\"\r\n\t\t\"wtKick3\" \"c\"\r\n\t\t\"wtKick10\" \"j\"\r\n\t}\r\n}\r\n"
    );
    // Another table out of order that the edit doesn't touch: no rewrite, so the new row goes after the last key.
    let file = bytes(
        "{\r\n\t\"g\" ( \"weapon-tech\" )\r\n\t{\r\n\t\t\"wtSway2\" \"y\"\r\n\t\t\"wtSway1\" \"x\"\r\n\t\t\"wtKick1\" \"a\"\r\n\t}\r\n}\r\n",
    );
    let out = ok_as(&file, &[block_edit(&file, &[("wtKick2", Some("b"))])], true);
    assert_eq!(
        out,
        "{\r\n\t\"g\" ( \"weapon-tech\" )\r\n\t{\r\n\t\t\"wtSway2\" \"y\"\r\n\t\t\"wtSway1\" \"x\"\r\n\t\t\"wtKick1\" \"a\"\r\n\t\t\"wtKick2\" \"b\"\r\n\t}\r\n}\r\n"
    );
    // A key written twice: never rewritten (a rewrite would lose a line).
    let file = bytes(
        "{\r\n\t\"g\" ( \"weapon-tech\" )\r\n\t{\r\n\t\t\"wtKick2\" \"b\"\r\n\t\t\"wtKick1\" \"a\"\r\n\t\t\"wtKick1\" \"z\"\r\n\t}\r\n}\r\n",
    );
    let out = ok_as(&file, &[block_edit(&file, &[("wtKick2", Some("B"))])], true);
    assert_eq!(out, text(&file).replace("\"b\"", "\"B\""));
}

#[test]
fn ap_data_20_a_comment_between_key_and_value_the_value_splices_removal_is_refused() {
    let split = "{\r\n\t\"ar_c_zm\" ( \"weapon-tech\" )\r\n\t{\r\n\t\t\"wtKick1\" // note\r\n\t\t\"a\"\r\n\t\t\"wtKick2\" \"b\"\r\n\t}\r\n}\r\n";
    let file = bytes(split);
    assert_eq!(ok_as(&file, &[block_edit(&file, &[("wtKick1", Some("A"))])], true), split.replace("\"a\"", "\"A\""));
    assert_eq!(
        problems(&file, &[block_edit(&file, &[("wtKick1", None)])], true),
        [
            "ar_c_zm: Apex can't remove wtKick1 without the comment between it and its value. Move the comment off that line in a text editor."
        ]
    );
    let other = block_edit(&file, &[("wtKick1", Some("A")), ("wtKick2", None), ("wtKick3", Some("c"))]);
    assert_eq!(
        ok_as(&file, &[other], true),
        "{\r\n\t\"ar_c_zm\" ( \"weapon-tech\" )\r\n\t{\r\n\t\t\"wtKick1\" // note\r\n\t\t\"A\"\r\n\t\t\"wtKick3\" \"c\"\r\n\t}\r\n}\r\n"
    );
}

#[test]
fn ap_data_20_other_text_in_a_block_is_refused_in_plain_words() {
    let file = bytes(
        "{\r\n\t\"ar_c_zm\" ( \"weapon-tech\" )\r\n\t{\r\n\t\t\"wtKick1\" \"a\"\r\n\t\t# note\r\n\t\t\"wtKick2\" \"b\"\r\n\t}\r\n}\r\n",
    );
    assert_eq!(
        problems(&file, &[block_edit(&file, &[("wtKick1", Some("A"))])], true),
        [
            "ar_c_zm's weapon-tech values in the .gdtx hold text that isn't a \"key\" \"value\" pair or a // comment, so Apex can't change them safely. Edit that block in a text editor."
        ]
    );
    let gdt = bytes("{\r\n\t\"gun\" ( \"weapon.gdf\" )\r\n\t{\r\n\t\t\"damage\" \"10\"\r\n\t\t# note\r\n\t}\r\n}\r\n");
    assert_eq!(
        problems(&gdt, &[block_edit(&gdt, &[("damage", Some("11"))])], false),
        ["gun: its text in the GDT isn't in a form Apex can edit safely. Edit it in a text editor or APE."]
    );
}

#[test]
fn ap_data_17_a_gdt_asset_with_a_comment_saves_around_it() {
    let gdt = "{\r\n\t\"gun\" ( \"weapon.gdf\" )\r\n\t{\r\n\t\t// by hand\r\n\t\t\"damage\" \"10\"\r\n\t\t\"displayName\" \"Gun\"\r\n\t}\r\n}\r\n";
    let file = bytes(gdt);
    assert_eq!(
        ok(&file, &[block_edit(&file, &[("damage", Some("11")), ("clipSize", Some("30"))])]),
        "{\r\n\t\"gun\" ( \"weapon.gdf\" )\r\n\t{\r\n\t\t// by hand\r\n\t\t\"clipSize\" \"30\"\r\n\t\t\"damage\" \"11\"\r\n\t\t\"displayName\" \"Gun\"\r\n\t}\r\n}\r\n"
    );
}

/// A .gdtx block is known by name and extension id: the same name under two ids is two blocks.
fn gdtx_edit(file: &[u8], name: &str, ext: &str) -> AssetEdit {
    let a = Layout::scan(file, enc()).assets.into_iter().find(|a| a.name == name && a.type_or_parent == ext).unwrap();
    AssetEdit {
        disk: Some(DiskRef { name: name.into(), parent: None, body_offset: a.body_start, gdf_type: None }),
        name: name.into(),
        gdf_type: ext.into(),
        ..AssetEdit::default()
    }
}

#[test]
fn ap_data_17_gdtx_an_edit_changes_only_its_value_and_a_new_block_is_appended_with_its_id() {
    let edit = set(gdtx_edit(WEAPON_GDTX, "ar_foo_zm", "weapon-tech"), &[("wtKick1", Some("0.75"))]);
    let fresh = new_root("ar_bar_zm", "weapon-tech", &[("wtEnabled", "1")]);
    let out = ok_as(WEAPON_GDTX, &[edit, fresh], true);
    let w = text(WEAPON_GDTX).replace("\"wtKick1\" \"0.5\"", "\"wtKick1\" \"0.75\"");
    assert_eq!(
        out,
        w[..w.len() - 3].to_string()
            + "\t\"ar_bar_zm\" ( \"weapon-tech\" )\r\n\t{\r\n\t\t\"wtEnabled\" \"1\"\r\n\t}\r\n}\r\n"
    );
}

#[test]
fn ap_data_17_gdtx_the_first_value_creates_the_sidecar_crlf_tabs_ape_order_id_in_place_of_the_gdf() {
    let fresh = new_root(
        "ar_foo_zm",
        "weapon-tech",
        &[("wtKick1", "0.5"), ("wtEnabled", "1"), ("wtCurve", "curves\\kick.graph")],
    );
    assert_eq!(
        ok_as(EMPTY_FILE, &[fresh], true),
        "{\r\n\t\"ar_foo_zm\" ( \"weapon-tech\" )\r\n\t{\r\n\t\t\"wtCurve\" \"curves\\kick.graph\"\r\n\t\t\"wtEnabled\" \"1\"\r\n\t\t\"wtKick1\" \"0.5\"\r\n\t}\r\n}\r\n"
    );
}

#[test]
fn ap_data_17_gdtx_an_odd_lf_sidecar_keeps_content_apex_doesnt_write() {
    let odd = "{\n  \"ar_foo_zm\" ( \"weapon-tech\" )\n  {\n    \"wtKick1\" \"1\"\n  }\n  \"ar_foo_zm\" [ \"strange\" ]\n  {\n  }\n}";
    let file = bytes(odd);
    let out = ok_as(&file, &[set(gdtx_edit(&file, "ar_foo_zm", "weapon-tech"), &[("wtKick1", Some("2"))])], true);
    assert_eq!(out, odd.replace("\"wtKick1\" \"1\"", "\"wtKick1\" \"2\""));
}

#[test]
fn ap_data_17_gdtx_clearing_blocks_removes_exactly_them_down_to_an_empty_shell() {
    let one = AssetEdit { delete: true, ..gdtx_edit(WEAPON_GDTX, "ar_foo_zm", "other-ext") };
    let after = ok_as(WEAPON_GDTX, &[one], true);
    assert_eq!(
        after,
        text(WEAPON_GDTX)
            .replace("\t\"ar_foo_zm\" ( \"other-ext\" )\r\n\t{\r\n\t\t\"oxPath\" \"a\\\\b\\c\"\r\n\t}\r\n", "")
    );
    let file = bytes(&after);
    let all = [
        AssetEdit { delete: true, ..gdtx_edit(&file, "ar_foo_zm", "weapon-tech") },
        AssetEdit { delete: true, ..gdtx_edit(&file, "ghost_gun", "weapon-tech") },
    ];
    let r = run(&file, &all, true);
    let out = r.bytes.unwrap();
    assert_eq!(out, b"{\r\n}\r\n");
    assert!(r.layout.unwrap().assets.is_empty() && splice::is_empty_shell(&out));
}

#[test]
fn ap_data_22_gdtx_a_name_under_another_id_is_not_taken() {
    // ar_foo_zm exists under weapon-tech and other-ext; a third id is a new block, not a name clash.
    let out = ok_as(WEAPON_GDTX, &[new_root("ar_foo_zm", "third", &[("k", "v")])], true);
    assert!(out.ends_with("\t\"ar_foo_zm\" ( \"third\" )\r\n\t{\r\n\t\t\"k\" \"v\"\r\n\t}\r\n}\r\n"));
    let r = run(WEAPON_GDTX, &[new_root("AR_FOO_ZM", "Weapon-Tech", &[("k", "v")])], true);
    assert_eq!(r.conflicts[0].kind, AssetConflictKind::NameTaken);
}

// ═══ Weapon class (WeaponClassChecks) ═══════════════════════════════════════

#[test]
fn ap_data_19_change_weapon_class_rewrites_only_the_roots_gdf_and_its_values() {
    let gdt = "{\r\n\t\"wpn_a\" ( \"bulletweapon.gdf\" )\r\n\t{\r\n\t\t\"damage\" \"40\"\r\n\t\t\"penetrateType\" \"medium\"\r\n\t}\r\n\t\"wpn_a_up\" [ \"wpn_a\" ]\r\n\t{\r\n\t\t\"damage\" \"80\"\r\n\t}\r\n}\r\n";
    let file = bytes(gdt);
    let mut e = set(existing(&file, "wpn_a"), &[("penetrateType", None)]);
    e.gdf_type = "projectileweapon".into();
    assert_eq!(
        ok(&file, &[e]),
        gdt.replace("bulletweapon.gdf", "projectileweapon.gdf").replace("\t\t\"penetrateType\" \"medium\"\r\n", "")
    );
}

#[test]
fn ap_data_19_class_change_keeps_the_files_spelling_of_the_header() {
    // Written without .gdf: stays without. A .GDF in capitals is recognised and written as .gdf.
    let file = bytes("{\r\n\t\"a\" ( \"bulletweapon\" )\r\n\t{\r\n\t}\r\n}\r\n");
    let mut e = existing(&file, "a");
    e.gdf_type = "projectileweapon".into();
    assert_eq!(ok(&file, &[e]), "{\r\n\t\"a\" ( \"projectileweapon\" )\r\n\t{\r\n\t}\r\n}\r\n");
    let file = bytes("{\r\n\t\"a\" ( \"bulletweapon.GDF\" )\r\n\t{\r\n\t}\r\n}\r\n");
    let mut e = existing(&file, "a");
    assert_eq!(e.gdf_type, "bulletweapon");
    e.gdf_type = "projectileweapon".into();
    assert_eq!(ok(&file, &[e]), "{\r\n\t\"a\" ( \"projectileweapon.gdf\" )\r\n\t{\r\n\t}\r\n}\r\n");
    // Same type in other case: nothing to change.
    let mut e = existing(&file, "a");
    e.gdf_type = "BulletWeapon".into();
    let r = run(&file, &[e], false);
    assert!(!r.changed);
}

// ═══ Header edits ═══════════════════════════════════════════════════════════

#[test]
fn ap_data_19_underive_and_rederive_swap_the_header_as_ape_writes_it() {
    let mut up = existing(GOLDEN_BASE, "base_gun_up");
    up.parent = None;
    up.gdf_type = "bulletweapon".into();
    let out = ok(GOLDEN_BASE, &[up]);
    assert_eq!(out, base().replace("\"base_gun_up\" [ \"base_gun\" ]", "\"base_gun_up\" ( \"bulletweapon.gdf\" )"));

    let file = bytes(&out);
    let mut up = existing(&file, "base_gun_up");
    up.parent = Some("base_gun".into());
    assert_eq!(ok(&file, &[up]), base());
}

#[test]
fn ap_data_19_a_tight_header_is_swapped_with_its_brackets() {
    let file = bytes("{\r\n\t\"a\" ( \"x.gdf\" )\r\n\t{\r\n\t}\r\n\t\"b\" [\"a\"]\r\n\t{\r\n\t}\r\n}\r\n");
    let mut b = existing(&file, "b");
    b.parent = None;
    b.gdf_type = "x".into();
    assert_eq!(
        ok(&file, &[b]),
        "{\r\n\t\"a\" ( \"x.gdf\" )\r\n\t{\r\n\t}\r\n\t\"b\" ( \"x.gdf\" )\r\n\t{\r\n\t}\r\n}\r\n"
    );
}

#[test]
fn ap_data_20_header_edits_apex_cant_make_safely_are_refused() {
    let mut up = existing(GOLDEN_BASE, "base_gun_up");
    up.parent = None;
    assert_eq!(
        problems(GOLDEN_BASE, &[up], false),
        ["base_gun_up: Apex doesn't know its type, so it can't write it as a root asset."]
    );

    let file = bytes("{\r\n\t\"b\" // c\r\n\t[ \"a\" ]\r\n\t{\r\n\t}\r\n}\r\n");
    let mut b = existing(&file, "b");
    b.parent = None;
    b.gdf_type = "x".into();
    assert_eq!(
        problems(&file, &[b], false),
        ["b: its header isn't in a form Apex can edit safely. Edit it in a text editor or APE."]
    );

    let file = bytes("{\r\n\t\"b\" [ a ]\r\n\t{\r\n\t}\r\n\t\"c\" ( x.gdf )\r\n\t{\r\n\t}\r\n}\r\n");
    let mut b = existing(&file, "b");
    assert_eq!(b.parent.as_deref(), Some(""));
    b.parent = Some("z".into());
    let mut c = existing(&file, "c");
    c.gdf_type = "y".into();
    assert_eq!(
        problems(&file, &[b, c], false),
        [
            "b: its parent isn't quoted in the GDT, so Apex can't change it.",
            "c: its type isn't quoted in the GDT, so Apex can't change it.",
        ]
    );
}

#[test]
fn ap_data_19_reparent_patches_only_between_the_parent_quotes() {
    let mut up = existing(GOLDEN_BASE, "base_gun_up");
    up.parent = Some("other".into());
    assert_eq!(ok(GOLDEN_BASE, &[up]), base().replace("[ \"base_gun\" ]", "[ \"other\" ]"));
}

#[test]
fn ap_data_17_a_rename_that_only_changes_case_is_written_and_is_not_a_clash() {
    let mut gun = existing(GOLDEN_BASE, "base_gun");
    gun.name = "Base_Gun".into();
    assert_eq!(ok(GOLDEN_BASE, &[gun]), base().replace("\"base_gun\" (", "\"Base_Gun\" ("));
}

// ═══ Removing keys ══════════════════════════════════════════════════════════

#[test]
fn ap_data_17_a_key_not_alone_on_its_line_loses_the_pair_and_the_blanks_after_it() {
    let file = bytes("{\r\n\t\"a\" ( \"x.gdf\" )\r\n\t{\r\n\t\t\"j\" \"1\"  \"k\" \"2\"\t\"m\" \"3\" }\r\n}\r\n");
    assert_eq!(
        ok(&file, &[set(existing(&file, "a"), &[("j", None)])]),
        "{\r\n\t\"a\" ( \"x.gdf\" )\r\n\t{\r\n\t\t\"k\" \"2\"\t\"m\" \"3\" }\r\n}\r\n"
    );
    assert_eq!(
        ok(&file, &[set(existing(&file, "a"), &[("m", None)])]),
        "{\r\n\t\"a\" ( \"x.gdf\" )\r\n\t{\r\n\t\t\"j\" \"1\"  \"k\" \"2\"\t}\r\n}\r\n"
    );
}

#[test]
fn ap_data_17_a_key_with_a_trailing_comment_leaves_the_comment() {
    let file = bytes("{\r\n\t\"a\" ( \"x.gdf\" )\r\n\t{\r\n\t\t\"k\" \"1\" // why\r\n\t\t\"m\" \"2\"\r\n\t}\r\n}\r\n");
    assert_eq!(
        ok(&file, &[set(existing(&file, "a"), &[("k", None)])]),
        "{\r\n\t\"a\" ( \"x.gdf\" )\r\n\t{\r\n\t\t// why\r\n\t\t\"m\" \"2\"\r\n\t}\r\n}\r\n"
    );
}

#[test]
fn ap_data_17_removing_a_key_that_isnt_there_changes_nothing() {
    let r = run(GOLDEN_BASE, &[set(existing(GOLDEN_BASE, "other"), &[("absent", None)])], false);
    assert_eq!(r.bytes.as_deref(), Some(GOLDEN_BASE));
    assert!(!r.changed);
    assert_eq!(r.placed[&0].name, "other");
}

// ═══ Inserting keys ═════════════════════════════════════════════════════════

#[test]
fn ap_data_18_an_unsorted_body_gets_new_keys_after_its_last_key() {
    let file = bytes("{\r\n\t\"a\" ( \"x.gdf\" )\r\n\t{\r\n\t\t\"z\" \"1\"\r\n\t\t\"b\" \"2\"\r\n\t}\r\n}\r\n");
    assert_eq!(
        ok(&file, &[set(existing(&file, "a"), &[("m", Some("3")), ("c", Some("4"))])]),
        "{\r\n\t\"a\" ( \"x.gdf\" )\r\n\t{\r\n\t\t\"z\" \"1\"\r\n\t\t\"b\" \"2\"\r\n\t\t\"c\" \"4\"\r\n\t\t\"m\" \"3\"\r\n\t}\r\n}\r\n"
    );
}

#[test]
fn ap_data_19_a_new_key_copies_its_neighbours_line_ending_so_a_mixed_file_gets_mixed_lines() {
    let file = include_bytes!("fixtures/write/mixed_eol.gdt");
    let want = include_bytes!("fixtures/write/mixed_eol.expected.gdt");
    let out = ok(file, &[set(existing(file, "a"), &[("c", Some("x")), ("e", Some("y")), ("g", Some("z"))])]);
    assert_eq!(out.as_bytes(), want.as_slice());
}

#[test]
fn ap_data_18_a_new_key_copies_the_indent_of_the_line_it_goes_before() {
    let file = bytes("{\r\n\t\"a\" ( \"x.gdf\" )\r\n\t{\r\n\t\t\"b\" \"1\"\r\n   \"d\" \"2\"\r\n\t}\r\n}\r\n");
    assert_eq!(
        ok(&file, &[set(existing(&file, "a"), &[("c", Some("x"))])]),
        "{\r\n\t\"a\" ( \"x.gdf\" )\r\n\t{\r\n\t\t\"b\" \"1\"\r\n   \"c\" \"x\"\r\n   \"d\" \"2\"\r\n\t}\r\n}\r\n"
    );
}

#[test]
fn ap_data_18_a_new_key_before_a_pair_that_shares_its_line_goes_on_that_line() {
    let file = bytes("{\r\n\t\"a\" ( \"x.gdf\" )\r\n\t{\r\n\t\t\"b\" \"1\" \"d\" \"2\"\r\n\t}\r\n}\r\n");
    assert_eq!(
        ok(&file, &[set(existing(&file, "a"), &[("c", Some("x"))])]),
        "{\r\n\t\"a\" ( \"x.gdf\" )\r\n\t{\r\n\t\t\"b\" \"1\" \"c\" \"x\" \"d\" \"2\"\r\n\t}\r\n}\r\n"
    );
}

#[test]
fn ap_data_18_after_a_last_key_that_shares_the_closing_braces_line() {
    let file = bytes("{\r\n\t\"a\" ( \"x.gdf\" )\r\n\t{\r\n\t\t\"b\" \"1\" }\r\n}\r\n");
    assert_eq!(
        ok(&file, &[set(existing(&file, "a"), &[("c", Some("x"))])]),
        "{\r\n\t\"a\" ( \"x.gdf\" )\r\n\t{\r\n\t\t\"b\" \"1\"\r\n\t\t\"c\" \"x\" }\r\n}\r\n"
    );
}

#[test]
fn ap_data_18_after_a_last_key_with_a_trailing_comment_uses_the_files_property_indent() {
    let file = bytes("{\r\n\t\"a\" ( \"x.gdf\" )\r\n\t{\r\n\t\t\"b\" \"1\"\r\n  \"c\" \"2\" // c\r\n\t}\r\n}\r\n");
    assert_eq!(
        ok(&file, &[set(existing(&file, "a"), &[("d", Some("x"))])]),
        "{\r\n\t\"a\" ( \"x.gdf\" )\r\n\t{\r\n\t\t\"b\" \"1\"\r\n  \"c\" \"2\" // c\r\n\t\t\"d\" \"x\"\r\n\t}\r\n}\r\n"
    );
}

#[test]
fn ap_data_18_an_inline_empty_body_is_opened_onto_lines() {
    let file =
        bytes("{\r\n\t\"a\" ( \"x.gdf\" )\r\n\t{\r\n\t\t\"k\" \"1\"\r\n\t}\r\n\t\"b\" ( \"x.gdf\" ) {}\r\n}\r\n");
    assert_eq!(
        ok(&file, &[set(existing(&file, "b"), &[("k", Some("2"))])]),
        "{\r\n\t\"a\" ( \"x.gdf\" )\r\n\t{\r\n\t\t\"k\" \"1\"\r\n\t}\r\n\t\"b\" ( \"x.gdf\" ) {\r\n\t\t\"k\" \"2\"\r\n\t}\r\n}\r\n"
    );
}

#[test]
fn ap_data_19_indentation_comes_from_the_first_asset_only() {
    // The second asset is indented with spaces; its new key still gets the first asset's two tabs.
    let file = bytes(
        "{\r\n\t\"a\" ( \"x.gdf\" )\r\n\t{\r\n\t\t\"k\" \"1\"\r\n\t}\r\n  \"b\" ( \"x.gdf\" )\r\n  {\r\n  }\r\n}\r\n",
    );
    assert_eq!(
        ok(&file, &[set(existing(&file, "b"), &[("k", Some("2"))])]),
        "{\r\n\t\"a\" ( \"x.gdf\" )\r\n\t{\r\n\t\t\"k\" \"1\"\r\n\t}\r\n  \"b\" ( \"x.gdf\" )\r\n  {\r\n\t\t\"k\" \"2\"\r\n  }\r\n}\r\n"
    );
}

#[test]
fn ap_data_18_removing_and_inserting_in_one_edit() {
    let file = bytes("{\r\n\t\"a\" ( \"x.gdf\" )\r\n\t{\r\n\t\t\"b\" \"1\"\r\n\t\t\"d\" \"2\"\r\n\t}\r\n}\r\n");
    assert_eq!(
        ok(&file, &[set(existing(&file, "a"), &[("d", None), ("c", Some("x")), ("b", None), ("e", Some("y"))])]),
        "{\r\n\t\"a\" ( \"x.gdf\" )\r\n\t{\r\n\t\t\"c\" \"x\"\r\n\t\t\"e\" \"y\"\r\n\t}\r\n}\r\n"
    );
}

// ═══ New assets ═════════════════════════════════════════════════════════════

#[test]
fn ap_data_20_new_assets_need_the_closing_brace_on_its_own_line() {
    let file = bytes("{\r\n\t\"a\" ( \"x.gdf\" )\r\n\t{\r\n\t} }");
    assert_eq!(
        problems(&file, &[new_root("b", "x", &[])], false),
        ["Apex can't add assets to this GDT: its closing brace doesn't sit on a line of its own."]
    );
    assert_eq!(problems(b"", &[new_root("b", "x", &[])], false).len(), 1);
    // Indented braces are still on their own line.
    let file = bytes("{\r\n\t\"a\" ( \"x.gdf\" )\r\n\t{\r\n\t}\r\n  }");
    assert_eq!(
        ok(&file, &[new_root("b", "x", &[])]),
        "{\r\n\t\"a\" ( \"x.gdf\" )\r\n\t{\r\n\t}\r\n\t\"b\" ( \"x.gdf\" )\r\n\t{\r\n\t}\r\n  }"
    );
}

// ═══ Refusals ═══════════════════════════════════════════════════════════════

#[test]
fn ap_data_20_every_text_of_an_edit_is_checked() {
    let mut fresh = new_root("", "", &[("", "v"), ("k", "a\0b"), ("j", "\u{FFFD}")]);
    fresh.name = String::new();
    let got = problems(EMPTY_FILE, &[fresh], false);
    assert_eq!(
        got,
        [
            "The name of “” is empty.",
            "'s type is empty.",
            "A key of  is empty.",
            " · k contains a null character.",
            " · j contains characters Apex couldn't read from the file, so it can't write them back exactly.",
        ]
    );
    let mut renamed = existing(GOLDEN_BASE, "base_gun_up");
    renamed.name = "a\"b".into();
    renamed.parent = Some("p\nq".into());
    let got = problems(GOLDEN_BASE, &[renamed], false);
    assert_eq!(
        got,
        [
            "The name of “a\"b” contains a double quote, which a GDT can't hold.",
            "a\"b's parent contains a line break, which a GDT can't hold.",
        ]
    );
    // A deleted asset's text is never checked.
    let gone = AssetEdit { delete: true, name: "x\"y".into(), ..existing(GOLDEN_BASE, "other") };
    assert!(run(GOLDEN_BASE, &[gone], false).problems.is_empty());
}

#[test]
fn ap_data_20_text_roles_and_faults_are_typed() {
    let r = run(GOLDEN_BASE, &[set(existing(GOLDEN_BASE, "other"), &[("type", Some("q\""))])], false);
    assert_eq!(
        r.problems,
        [SpliceProblem::Unwritable {
            what: TextRole::Value { asset: "other".into(), key: "type".into() },
            fault: TextFault::Quote,
        }]
    );
}

#[test]
fn ap_data_20_an_unclosed_body_is_refused() {
    let file = bytes("{\r\n\t\"a\" ( \"x.gdf\" )\r\n\t{\r\n\t\t\"k\" \"1\"\r\n");
    assert_eq!(
        problems(&file, &[set(existing(&file, "a"), &[("k", Some("2"))])], false),
        ["a: its text in the GDT isn't in a form Apex can edit safely. Edit it in a text editor or APE."]
    );
}

#[test]
fn ap_data_20_a_value_running_to_the_end_of_the_body_is_refused() {
    let file = bytes("{\r\n\t\"a\" ( \"x.gdf\" )\r\n\t{\r\n\t\t\"k\" \"1\"\r\n\t\t\"j\" \"x }\r\n}\r\n");
    assert_eq!(problems(&file, &[set(existing(&file, "a"), &[("k", Some("2"))])], false).len(), 1);
}

#[test]
fn ap_data_22_an_asset_edited_twice_in_one_save_is_refused() {
    let one = set(existing(GOLDEN_BASE, "other"), &[("type", Some("a"))]);
    let two = set(existing(GOLDEN_BASE, "other"), &[("type", Some("b"))]);
    assert_eq!(problems(GOLDEN_BASE, &[one, two], false), ["other is part of this save twice."]);
}

// ═══ Conflicts ══════════════════════════════════════════════════════════════

#[test]
fn ap_data_22_a_key_changed_on_disk_to_something_else_is_a_conflict() {
    let e = set(existing(GOLDEN_BASE, "base_gun"), &[("damage", Some("45")), ("clipSize", Some("31"))]);
    // On disk meanwhile: damage changed to 50 (conflict), clipSize changed to 31 (the same as ours: fine).
    let disk = bytes(&base().replace("\"damage\" \"40\"", "\"damage\" \"50\"").replace("\"30\"", "\"31\""));
    let r = run(&disk, &[e], false);
    assert!(r.bytes.is_none());
    assert_eq!(r.conflicts.len(), 1);
    let c = &r.conflicts[0];
    assert_eq!((c.edit, c.asset.as_str(), c.kind), (0, "base_gun", AssetConflictKind::ValuesChanged));
    assert_eq!(
        c.keys,
        [KeyConflict {
            key: "damage".into(),
            was: Some("40".into()),
            on_disk: Some("50".into()),
            mine: Some("45".into())
        }]
    );
}

#[test]
fn ap_data_22_changes_elsewhere_on_disk_do_not_conflict_and_the_splice_lays_over_them() {
    // The probe the save runs over the file as it is now: another asset changed, and offsets moved.
    let e = set(existing(GOLDEN_BASE, "other"), &[("type", Some("animated"))]);
    let disk = base().replace("\"ammoName\" \"base\"", "\"ammoName\" \"a_much_longer_name\"");
    let out = ok(&bytes(&disk), &[e]);
    assert_eq!(out, disk.replace("\"type\" \"rigid\"", "\"type\" \"animated\""));
}

#[test]
fn ap_data_22_a_key_removed_on_disk_or_added_on_disk_conflicts() {
    let e = set(existing(GOLDEN_BASE, "base_gun"), &[("damage", Some("45")), ("newKey", Some("1"))]);
    let disk = base()
        .replace("\t\t\"damage\" \"40\"\r\n", "")
        .replace("\"clipSize\" \"30\"", "\"clipSize\" \"30\"\r\n\t\t\"newKey\" \"2\"");
    let r = run(&bytes(&disk), &[e], false);
    let keys = &r.conflicts[0].keys;
    assert_eq!(
        keys[0],
        KeyConflict { key: "damage".into(), was: Some("40".into()), on_disk: None, mine: Some("45".into()) }
    );
    assert_eq!(
        keys[1],
        KeyConflict { key: "newKey".into(), was: None, on_disk: Some("2".into()), mine: Some("1".into()) }
    );
}

#[test]
fn ap_data_22_without_a_baseline_nothing_conflicts() {
    let mut e = set(existing(GOLDEN_BASE, "base_gun"), &[("damage", Some("45"))]);
    e.baseline = None;
    let disk = base().replace("\"damage\" \"40\"", "\"damage\" \"50\"");
    assert_eq!(ok(&bytes(&disk), &[e]), base().replace("\"damage\" \"40\"", "\"damage\" \"45\""));
}

#[test]
fn ap_data_22_an_asset_gone_from_disk_is_missing() {
    let e = set(existing(GOLDEN_BASE, "other"), &[("type", Some("x"))]);
    let r = run(EMPTY_FILE, &[e], false);
    assert_eq!(r.conflicts[0].kind, AssetConflictKind::MissingOnDisk);
}

#[test]
fn ap_data_22_two_assets_by_the_name_and_the_offset_moved_is_ambiguous() {
    let twice = bytes(&base().replace("\"base_gun_up\" [", "\"other\" ["));
    let mut e = set(existing(GOLDEN_BASE, "other"), &[("type", Some("x"))]);
    e.disk.as_mut().unwrap().body_offset = 1;
    let r = run(&twice, &[e], false);
    assert_eq!(r.conflicts[0].kind, AssetConflictKind::Ambiguous);
    // At its offset it is still known, even with a namesake in the file.
    let first = span_n(&twice, "other", 1);
    let e = set(existing_at(&twice, &first), &[("type", Some("x"))]);
    assert_eq!(ok(&twice, &[e]), text(&twice).replace("\"type\" \"rigid\"", "\"type\" \"x\""));
}

#[test]
fn ap_data_22_a_name_already_used_is_taken() {
    let r = run(GOLDEN_BASE, &[new_root("OTHER", "x", &[])], false);
    assert_eq!((r.conflicts[0].kind, r.conflicts[0].asset.as_str()), (AssetConflictKind::NameTaken, "OTHER"));
    let mut gun = existing(GOLDEN_BASE, "base_gun");
    gun.name = "other".into();
    let r = run(GOLDEN_BASE, &[gun], false);
    assert_eq!((r.conflicts[0].kind, r.conflicts[0].asset.as_str()), (AssetConflictKind::NameTaken, "base_gun"));
    // Swapping two names in one save is fine; so is reusing the name of an asset deleted in the same save.
    let mut a = existing(GOLDEN_BASE, "base_gun");
    a.name = "other".into();
    let mut b = existing(GOLDEN_BASE, "other");
    b.name = "base_gun".into();
    assert!(run(GOLDEN_BASE, &[a, b], false).conflicts.is_empty());
    let gone = AssetEdit { delete: true, ..existing(GOLDEN_BASE, "other") };
    let out = ok(GOLDEN_BASE, &[gone, new_root("other", "xmodel", &[])]);
    assert!(out.ends_with("\t\"other\" ( \"xmodel.gdf\" )\r\n\t{\r\n\t}\r\n}\r\n"));
}

#[test]
fn ap_data_22_an_asset_changed_on_disk_before_its_delete_conflicts() {
    let gone = AssetEdit { delete: true, ..existing(GOLDEN_BASE, "other") };
    let disk = base().replace("\"type\" \"rigid\"", "\"type\" \"animated\"\r\n\t\t\"extra\" \"1\"");
    let r = run(&bytes(&disk), &[gone], false);
    let c = &r.conflicts[0];
    assert_eq!(c.kind, AssetConflictKind::ChangedBeforeDelete);
    assert_eq!(
        c.keys,
        [
            KeyConflict { key: "type".into(), was: Some("rigid".into()), on_disk: Some("animated".into()), mine: None },
            KeyConflict { key: "extra".into(), was: None, on_disk: Some("1".into()), mine: None },
        ]
    );
}

#[test]
fn ap_data_22_conflicts_and_problems_come_together_and_nothing_is_written() {
    let bad = set(existing(GOLDEN_BASE, "other"), &[("type", Some("\""))]);
    let r = run(GOLDEN_BASE, &[bad, new_root("base_gun", "x", &[])], false);
    assert!(r.bytes.is_none() && r.layout.is_none() && !r.changed);
    assert_eq!(r.problems.len(), 1);
    assert_eq!(r.conflicts.len(), 1);
}

// ═══ No-ops ═════════════════════════════════════════════════════════════════

#[test]
fn ap_data_21_no_edits_or_edits_to_the_same_values_give_the_same_bytes() {
    let r = run(GOLDEN_BASE, &[], false);
    assert_eq!(r.bytes.as_deref(), Some(GOLDEN_BASE));
    assert!(!r.changed);
    let all: Vec<AssetEdit> = Layout::scan(GOLDEN_BASE, enc())
        .assets
        .iter()
        .map(|a| {
            let e = existing_at(GOLDEN_BASE, a);
            let same: Vec<(String, Option<String>)> =
                e.baseline.as_ref().unwrap().iter().map(|(k, v)| (k.to_string(), Some(v.clone()))).collect();
            let pairs: Vec<(&str, Option<&str>)> = same.iter().map(|(k, v)| (k.as_str(), v.as_deref())).collect();
            set(e.clone(), &pairs)
        })
        .collect();
    let r = run(GOLDEN_BASE, &all, false);
    assert_eq!(r.bytes.as_deref(), Some(GOLDEN_BASE));
    assert!(!r.changed);
    assert_eq!(r.placed.len(), 3);
}
