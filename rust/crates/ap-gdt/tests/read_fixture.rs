//! The read side end to end on a small hand-edited GDT: index it, parse a body from its range, resolve types.

use ap_gdt::derive::resolve_indexed;
use ap_gdt::encoding::GdtEncoding;
use ap_gdt::index::{Header, index};
use ap_gdt::parse::parse_at;

const SAMPLE: &[u8] = include_bytes!("fixtures/read/sample.gdt");

#[test]
fn ap_data_08_sample_indexes_in_file_order() {
    let assets = index(SAMPLE, GdtEncoding::western());
    let names: Vec<_> = assets.iter().map(|a| a.name.as_str()).collect();
    assert_eq!(names, vec!["w_base", "w_child", "w_orphan", "w_after"]);
    assert_eq!(assets[0].kind, Header::Type("weapon".into()));
    assert_eq!(assets[1].kind, Header::Parent("w_base".into()));
    assert_eq!(assets[3].kind, Header::Type("material".into()));
}

#[test]
fn ap_data_09_sample_body_parses_from_its_indexed_range() {
    let enc = GdtEncoding::western();
    let assets = index(SAMPLE, enc);
    let b = &assets[0].body;
    let p = parse_at(SAMPLE, b.start, b.len(), enc);
    assert_eq!(p.get("displayName"), Some("Caf\u{e9} {Base}"));
    assert_eq!(p.get("path"), Some(r"model_export\a\\b.xmodel_bin"));
    assert_eq!(p.get("skinOverride"), Some(r"a\r\nb"));
    assert_eq!(p.get_entry("mindamage"), Some(("minDamage", "12")));
    assert_eq!(p.len(), 4);
}

#[test]
fn ap_data_09_sample_dangling_key_keeps_the_pairs_before_it() {
    let enc = GdtEncoding::western();
    let assets = index(SAMPLE, enc);
    let b = &assets[3].body;
    let p = parse_at(SAMPLE, b.start, b.len(), enc);
    assert_eq!(p.iter().collect::<Vec<_>>(), vec![("colorMap", "tex_a")]);
}

#[test]
fn ap_data_12_sample_derived_types_resolve() {
    let assets = index(SAMPLE, GdtEncoding::western());
    assert_eq!(resolve_indexed(&assets), vec!["weapon", "weapon", "unknown", "material"]);
}
