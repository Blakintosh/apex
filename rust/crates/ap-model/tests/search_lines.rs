//! Line lists (AP-LINE-01, 02, 08, 09, 11; AP-PROP-68, 69): shapes, items, padding, pairs, problems, summaries.

mod search_support;

use ap_gdf::{PropertyDef, PropertyKind, PropertyTextEditor};
use ap_model::lines::{self, LineShape, SEPARATOR, compose, items, summary, trailing_separators};
use search_support::Known;

fn def(key: &str) -> PropertyDef {
    let mut d = PropertyDef::new(key, key, "c", PropertyKind::Text, "");
    d.text_editor = PropertyTextEditor::Lines;
    d
}

#[test]
fn ap_line_01_the_separator_is_the_literal_text_backslash_r_backslash_n() {
    assert_eq!(SEPARATOR.len(), 4);
    assert_eq!(SEPARATOR, "\\r\\n");
    assert_eq!(items("a\\r\\nb"), ["a", "b"]);
    assert_eq!(items("a\r\nb"), ["a\r\nb"], "a real newline is not the separator");
}

#[test]
fn ap_line_01_blank_lines_are_not_items_each_item_is_as_written() {
    assert_eq!(items(r"a\r\n\r\n  \r\n b \r\n"), ["a", " b "]);
    assert_eq!(items(""), Vec::<&str>::new());
    assert_eq!(items(r"\r\n\r\n"), Vec::<&str>::new());
    assert_eq!(items("single"), ["single"]);
}

#[test]
fn ap_line_01_trailing_separators_counts_the_closing_run() {
    assert_eq!(trailing_separators(""), 0);
    assert_eq!(trailing_separators("a"), 0);
    assert_eq!(trailing_separators(r"a\r\n"), 1);
    assert_eq!(trailing_separators(r"a\r\n\r\n\r\n"), 3);
    assert_eq!(trailing_separators(r"\r\n\r\n"), 2, "all of them, for blank lines only");
    assert_eq!(trailing_separators(r"a\r\nb"), 0);
    assert_eq!(trailing_separators(r"\r\n"), 1);
    assert_eq!(trailing_separators(r"\r"), 0);
}

#[test]
fn ap_prop_68_an_edit_keeps_the_original_run_of_separators() {
    let pad32 = format!("tag_a{}", SEPARATOR.repeat(32));
    let out = compose(&["tag_a", "tag_b"], &pad32, LineShape::Bone);
    assert_eq!(out, format!("tag_a{SEPARATOR}tag_b{}", SEPARATOR.repeat(32)));
    assert_eq!(compose(&["m1", "m2"], r"m1\r\n", LineShape::Material), r"m1\r\nm2\r\n");
    assert_eq!(compose(&["only"], "x", LineShape::Plain), "only");
}

#[test]
fn ap_prop_68_a_value_that_starts_empty_takes_its_fields_style() {
    assert_eq!(compose(&["m"], "", LineShape::Material), r"m\r\n");
    assert_eq!(compose(&["s r"], "", LineShape::SkinOverride), r"s r\r\n");
    assert_eq!(compose(&["t"], "", LineShape::Bone), "t");
    assert_eq!(compose(&["l"], "", LineShape::Plain), "l");
}

#[test]
fn ap_prop_68_an_emptied_list_keeps_its_padding_only_with_two_or_more() {
    assert_eq!(compose::<&str>(&[], r"a\r\n\r\n", LineShape::Bone), r"\r\n\r\n");
    assert_eq!(compose::<&str>(&[], r"a\r\n", LineShape::Material), "");
    assert_eq!(compose::<&str>(&[], "a", LineShape::Plain), "");
    assert_eq!(compose::<&str>(&[], "", LineShape::Material), "");
    assert_eq!(compose::<String>(&[], &SEPARATOR.repeat(32), LineShape::Bone), SEPARATOR.repeat(32));
}

#[test]
fn ap_line_01_compose_then_items_round_trips() {
    let previous = format!("a{}", SEPARATOR.repeat(3));
    let v = compose(&["x", "y z"], &previous, LineShape::Plain);
    assert_eq!(items(&v), ["x", "y z"]);
    assert_eq!(trailing_separators(&v), 3);
}

#[test]
fn ap_line_02_shape_by_key() {
    assert_eq!(lines::shape_of(&def("materials")), LineShape::Material);
    assert_eq!(lines::shape_of(&def("MATERIALS")), LineShape::Material);
    assert_eq!(lines::shape_of(&def("skinOverride")), LineShape::SkinOverride);
    assert_eq!(lines::shape_of(&def("comments")), LineShape::Plain);
    let mut tags = def("hideTags");
    tags.model_keys = vec!["gunModel".into()];
    assert_eq!(lines::shape_of(&tags), LineShape::Bone);
}

#[test]
fn ap_line_11_pairs_split_at_the_first_space_or_tab() {
    assert_eq!(lines::split_pair("surf mat"), ("surf", "mat"));
    assert_eq!(lines::split_pair("  surf \t  mat two  "), ("surf", "mat two"));
    assert_eq!(lines::split_pair("surf\tmat"), ("surf", "mat"));
    assert_eq!(lines::split_pair("surf"), ("surf", ""));
    assert_eq!(lines::split_pair("  surf "), ("surf", ""));
    assert_eq!(lines::split_pair(""), ("", ""));
    assert_eq!(lines::join_pair(" surf ", " mat "), "surf mat");
    assert_eq!(lines::join_pair(" surf ", ""), "surf");
}

#[test]
fn ap_prop_69_material_of_a_line() {
    assert_eq!(lines::material_of("  mat_a ", LineShape::Material), Some("mat_a"));
    assert_eq!(lines::material_of("surf mat_b", LineShape::SkinOverride), Some("mat_b"));
    assert_eq!(lines::material_of("surf nodraw", LineShape::SkinOverride), None);
    assert_eq!(lines::material_of("surf NoDraw", LineShape::SkinOverride), None);
    assert_eq!(lines::material_of("surf", LineShape::SkinOverride), None);
    assert_eq!(lines::material_of("tag", LineShape::Bone), None);
    assert_eq!(lines::material_of("x", LineShape::Plain), None);
}

#[test]
fn ap_line_08_problem_names_the_missing_materials() {
    let known = Known::new(&[("material", "mat_a"), ("material", "mat_b")]);
    let d = def("materials");
    assert_eq!(lines::problem(&d, r"mat_a\r\nmat_b\r\n", &known), None);
    assert_eq!(lines::problem(&d, r"mat_a\r\nmat_x\r\n", &known), Some("No material named ‘mat_x’".to_owned()));
    assert_eq!(
        lines::problem(&d, r"mat_x\r\nmat_a\r\nmat_y", &known),
        Some("2 materials not found: mat_x, mat_y".to_owned())
    );
    assert_eq!(lines::problem(&d, "", &known), None);
}

#[test]
fn ap_line_08_shipped_materials_and_nodraw_are_never_problems() {
    let mut known = Known::new(&[]);
    known.shipped = vec![("material", "stock_mat")];
    let d = def("skinOverride");
    assert_eq!(lines::problem(&d, r"s1 stock_mat\r\ns2 nodraw\r\n", &known), None);
    assert_eq!(lines::problem(&d, r"s1 gone\r\ns2 nodraw\r\n", &known), Some("No material named ‘gone’".to_owned()));
}

#[test]
fn ap_line_08_only_materials_and_overrides_have_problems() {
    let known = Known::new(&[]);
    assert_eq!(lines::problem(&def("comments"), "anything", &known), None);
    let mut tags = def("hideTags");
    tags.model_keys = vec!["gunModel".into()];
    assert_eq!(lines::problem(&tags, "tag_x", &known), None);
}

#[test]
fn ap_line_09_summary() {
    assert_eq!(summary(LineShape::Bone, 0), "No tags");
    assert_eq!(summary(LineShape::Bone, 1), "1 tag");
    assert_eq!(summary(LineShape::Bone, 3), "3 tags");
    assert_eq!(summary(LineShape::Material, 1), "1 material");
    assert_eq!(summary(LineShape::Material, 2), "2 materials");
    assert_eq!(summary(LineShape::SkinOverride, 1), "1 override");
    assert_eq!(summary(LineShape::SkinOverride, 0), "No overrides");
    assert_eq!(summary(LineShape::Plain, 1), "1 line");
    assert_eq!(summary(LineShape::Plain, 12), "12 lines");
}
