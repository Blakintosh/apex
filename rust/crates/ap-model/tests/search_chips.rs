//! Filter chips (AP-BRW-25, `QueryChips.cs`): finished syntax becomes a chip, aliases are one chip, labels.

use ap_model::chips::{ChipGlyph, QueryChips};
use ap_model::query::TokenKind;

fn chips_of(q: &str) -> QueryChips {
    let mut c = QueryChips::new();
    c.set_query(q);
    c
}

fn raws(c: &QueryChips) -> Vec<&str> {
    c.chips().iter().map(|c| c.raw()).collect()
}

#[test]
fn ap_brw_25_set_query_splits_filters_from_words() {
    let c = chips_of("mg42 type:xanim zm is:changed");
    assert_eq!(raws(&c), ["type:xanim", "is:changed"]);
    assert_eq!(c.words(), "mg42 zm");
    assert!(c.has_chips());
    assert_eq!(c.query(), "type:xanim is:changed mg42 zm");
}

#[test]
fn ap_brw_25_a_query_with_no_filters_is_shown_exactly_as_typed() {
    let c = chips_of("mg42  zm ");
    assert!(!c.has_chips());
    assert_eq!(c.words(), "mg42  zm ");
    assert_eq!(c.query(), "mg42  zm ");
}

#[test]
fn ap_brw_25_a_repeated_filter_is_one_chip_by_its_text_ignoring_case() {
    let c = chips_of("type:fx TYPE:FX t:fx");
    // Same text ignoring case is one; `t:fx` is a different spelling, which the chip rules later treat as the same.
    assert_eq!(raws(&c), ["type:fx", "t:fx"]);
}

#[test]
fn ap_brw_25_labels() {
    let c = chips_of(r#"type:xanim gdt:zm_x prop:damage>=100 prop:=7 prop:ads is:changed is:modified has:problems"#);
    let labels: Vec<String> = c.chips().iter().map(|c| c.label()).collect();
    assert_eq!(
        labels,
        ["xanim", "zm_x", "damage >= 100", "any property = 7", "ads", "changed", "off-default", "problems"]
    );
    assert_eq!(c.chips()[0].glyph(), ChipGlyph::Type("xanim".into()));
    assert_eq!(c.chips()[1].glyph(), ChipGlyph::Gdt);
    assert_eq!(c.chips()[2].glyph(), ChipGlyph::None);
    assert_eq!(c.chips()[0].remove_name(), "Remove type:xanim");
}

#[test]
fn ap_brw_25_a_value_in_quotes_keeps_its_raw_text() {
    let c = chips_of(r#"type:"weapon camo" x"#);
    assert_eq!(raws(&c), [r#"type:"weapon camo""#]);
    assert_eq!(c.chips()[0].label(), "weapon camo");
    assert_eq!(c.query(), r#"type:"weapon camo" x"#);
}

#[test]
fn ap_brw_25_typing_a_filter_becomes_a_chip_once_a_space_follows() {
    let mut c = QueryChips::new();
    assert!(!c.set_words("type:xanim"), "still being typed");
    assert!(c.set_words("type:xanim "));
    assert_eq!(raws(&c), ["type:xanim"]);
    // The text it came from leaves in a second step.
    assert_eq!(c.words(), "type:xanim ");
    assert!(c.strip_finished_filters());
    assert_eq!(c.words(), "");
    assert!(!c.strip_finished_filters());
}

#[test]
fn ap_brw_25_only_finished_filters_move_the_word_being_typed_stays() {
    let mut c = QueryChips::new();
    assert!(c.set_words("mg42 is:changed type:fx"));
    assert_eq!(raws(&c), ["is:changed"]);
    assert!(c.strip_finished_filters());
    assert_eq!(c.words(), "mg42 type:fx");
}

#[test]
fn ap_brw_25_a_filter_already_a_chip_still_leaves_the_text() {
    let mut c = chips_of("type:fx");
    assert!(c.set_words("type:fx x "));
    assert_eq!(c.chips().len(), 1);
    assert!(c.strip_finished_filters());
    assert_eq!(c.words(), "x");
}

#[test]
fn ap_brw_fix_an_open_quote_is_not_a_finished_chip() {
    // 0.4.4 made a chip of `type:"wea ` the moment the space went in, with the half-typed value and a trailing space.
    let mut c = QueryChips::new();
    assert!(!c.set_words(r#"type:"wea "#));
    assert!(!c.has_chips());
    assert!(c.set_words(r#"type:"weapon camo" "#));
    assert_eq!(raws(&c), [r#"type:"weapon camo""#]);
}

#[test]
fn ap_brw_25_add_is_deduped_by_meaning() {
    let mut c = QueryChips::new();
    assert!(c.add("is:modified"));
    assert!(!c.add("is:off-default"));
    assert!(c.add("t:fx"));
    assert!(!c.add("type:FX"));
    assert!(!c.add("not a filter"));
    assert!(!c.add("fx"));
    assert!(c.add("prop:damage>=1"));
    assert!(!c.add("p:DAMAGE>=1"));
    assert!(c.add("prop:damage>=2"));
    assert_eq!(c.chips().len(), 4);
}

#[test]
fn ap_brw_25_contains_knows_aliases() {
    let c = chips_of("is:off-default t:fx");
    assert!(c.contains("is:modified"));
    assert!(c.contains("type:fx"));
    assert!(!c.contains("type:xanim"));
    assert!(!c.contains("fx"));
}

#[test]
fn ap_brw_25_toggle_adds_then_removes() {
    let mut c = QueryChips::new();
    assert!(c.toggle("is:changed"));
    assert!(c.contains("is:changed"));
    assert!(c.toggle("is:changed"));
    assert!(!c.has_chips());
    assert!(!c.toggle("plain"));
}

#[test]
fn ap_brw_fix_toggle_removes_every_alias() {
    // 0.4.4 removed the first chip meaning the same: a query that came in as `t:fx type:fx` kept its filter.
    let mut c = chips_of("t:fx type:fx is:changed");
    assert_eq!(c.chips().len(), 3);
    assert!(c.toggle("type:FX"));
    assert_eq!(raws(&c), ["is:changed"]);
    assert!(!c.contains("type:fx"));
}

#[test]
fn ap_brw_25_remove_remove_last_and_clear() {
    let mut c = chips_of("type:fx gdt:zm is:changed type:xanim");
    assert!(c.remove_last(Some(TokenKind::Gdt)));
    assert_eq!(raws(&c), ["type:fx", "is:changed", "type:xanim"]);
    assert!(!c.remove_last(Some(TokenKind::Gdt)));
    assert!(c.remove_last(None));
    assert_eq!(raws(&c), ["type:fx", "is:changed"]);
    assert!(c.remove(0));
    assert!(!c.remove(5));
    assert_eq!(raws(&c), ["is:changed"]);
    c.set_words("abc");
    assert!(c.clear());
    assert!(!c.clear());
    assert_eq!(c.query(), "");
}
