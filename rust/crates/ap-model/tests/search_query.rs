//! The query language: tokens, matching, operators, numbers (AP-BRW-17..22, AP-PROP-39). Expected answers are read off
//! `AssetQuery.cs`, not off this port.

mod search_support;

use std::cell::Cell;
use std::ops::ControlFlow;

use ap_model::query::{self, AssetView, PropOp, QueryToken, TokenKind, match_all, matches, parse};
use search_support::{TestAsset, names, weapon_schema};

fn one(q: &str) -> QueryToken {
    let mut t = parse(q);
    assert_eq!(t.len(), 1, "{q}");
    t.remove(0)
}

fn corpus() -> Vec<TestAsset> {
    let s = weapon_schema();
    vec![
        TestAsset::new("zm_mg42", "weapon", "source_data/zm/zm_weapons.gdt")
            .prop("damage", "150")
            .prop("fireType", "auto")
            .schema(&s),
        TestAsset::new("zm_mg42_camo", "weaponcamo", "source_data/zm/zm_weapons.gdt").prop("damage", "7"),
        TestAsset::new("mp_ar", "weapon", "source_data/mp/mp_weapons.gdt")
            .prop("minDamage", "20")
            .prop("Ads", "0")
            .schema(&s)
            .changed(),
        TestAsset::new("mp_pistol", "weapon", "source_data/mp/mp_weapons.gdt")
            .prop("damage", "100")
            .prop("fireType", "AUTO")
            .schema(&s),
        TestAsset::new("Castle_Fx", "fx", "source_data/zm_castle.gdt").prop("note", "Big Boom").problems(),
    ]
}

fn run(q: &str) -> Vec<String> {
    let c = corpus();
    names(&match_all(&c, &parse(q))).into_iter().map(str::to_owned).collect()
}

#[test]
fn ap_brw_17_bare_words_are_name_contains_and_and_case_insensitive() {
    assert_eq!(run("mg42"), ["zm_mg42", "zm_mg42_camo"]);
    assert_eq!(run("ZM MG"), ["zm_mg42", "zm_mg42_camo"]);
    assert_eq!(run("castle fx"), ["Castle_Fx"]);
    assert_eq!(run("mg42 pistol"), Vec::<String>::new());
}

#[test]
fn ap_brw_17_an_empty_query_matches_everything() {
    assert_eq!(run("").len(), 5);
    assert_eq!(run("   ").len(), 5);
    let c = corpus();
    assert!(matches(&c[0], &[]));
}

#[test]
fn ap_brw_17_quoted_values_keep_their_spaces_and_are_one_token() {
    assert_eq!(query::tokenize(r#"a "b c" d"#), ["a", r#""b c""#, "d"]);
    assert_eq!(query::tokenize(r#"  type:"x y"   z "#), [r#"type:"x y""#, "z"]);
    let t = one(r#""zm mg""#);
    assert_eq!((t.kind, t.value.as_str()), (TokenKind::Name, "zm mg"));
}

#[test]
fn ap_brw_17_type_tokens_or_and_gdt_tokens_or() {
    assert_eq!(run("type:fx type:camo"), ["zm_mg42_camo", "Castle_Fx"]);
    assert_eq!(run("gdt:mp_weapons gdt:castle"), ["mp_ar", "mp_pistol", "Castle_Fx"]);
    assert_eq!(run("t:fx g:castle"), ["Castle_Fx"]);
    assert_eq!(run("type:weapon gdt:castle"), Vec::<String>::new());
}

#[test]
fn ap_brw_18_type_and_gdt_match_any_part_unless_exact() {
    // Partial: weapon is also weaponcamo; weap is both.
    assert_eq!(run("type:weapon"), ["zm_mg42", "zm_mg42_camo", "mp_ar", "mp_pistol"]);
    assert_eq!(run("type:weap").len(), 4);
    // Quoted is the whole type.
    assert_eq!(run(r#"type:"weapon""#), ["zm_mg42", "mp_ar", "mp_pistol"]);
    assert_eq!(run(r#"type:"WEAPON""#), ["zm_mg42", "mp_ar", "mp_pistol"]);
    assert!(one(r#"type:"weapon""#).exact);
    assert!(!one("type:weapon").exact);
}

#[test]
fn ap_brw_18_a_caller_marks_a_token_exact_for_a_type_that_exists() {
    let mut tokens = parse("type:weapon");
    tokens[0].exact = true;
    let c = corpus();
    assert_eq!(names(&match_all(&c, &tokens)), ["zm_mg42", "mp_ar", "mp_pistol"]);
}

#[test]
fn ap_brw_18_exact_gdt_matches_the_file_name_or_the_whole_path() {
    assert_eq!(run(r#"gdt:"zm_weapons""#), ["zm_mg42", "zm_mg42_camo"]);
    assert_eq!(run(r#"gdt:"ZM_WEAPONS.GDT""#), Vec::<String>::new());
    assert_eq!(run(r#"gdt:"source_data/zm/zm_weapons.gdt""#), ["zm_mg42", "zm_mg42_camo"]);
    assert_eq!(run(r#"gdt:"zm""#), Vec::<String>::new());
    assert_eq!(run("gdt:zm"), ["zm_mg42", "zm_mg42_camo", "Castle_Fx"]);
}

#[test]
fn ap_brw_18_partial_gdt_matches_only_the_file_name_not_its_path_or_extension() {
    let assets = [
        TestAsset::new("syrette", "weapon", "source_data/wpn_t8/t8_morphine_syrette.gdt"),
        TestAsset::new("spoon", "weapon", r"source_data\wpn_t8\t8_spoon.gdt"),
        TestAsset::new("an94", "weapon", "source_data/weapons/wpn_ar_an94.gdt"),
        TestAsset::new("table", "weapon", "source_data/wpn_tables/table_assets.gdt"),
    ];
    let hit = |q: &str| names(&match_all(&assets, &parse(q)));
    assert_eq!(hit("gdt:wpn_"), ["an94"]);
    assert_eq!(hit("gdt:WPN_"), ["an94"]);
    assert_eq!(hit("gdt:source_data"), Vec::<&str>::new());
    assert_eq!(hit("gdt:wpn_t8"), Vec::<&str>::new());
    assert_eq!(hit("gdt:weapons"), Vec::<&str>::new());
    assert_eq!(hit("gdt:.gdt"), Vec::<&str>::new());
    assert_eq!(hit("gdt:t8_"), ["syrette", "spoon"]);
    assert_eq!(hit("gdt:wpn_t8/"), Vec::<&str>::new());
    // Exact full path still matches so duplicate short names stay distinct.
    assert_eq!(hit(r#"gdt:"source_data/wpn_t8/t8_morphine_syrette.gdt""#), ["syrette"]);
    assert_eq!(hit("gdt:t8_spoon"), ["spoon"]);
    // Repeated matcher pass across path-only vs name matches must not poison last_gdt cache.
    let mut m = query::Matcher::new(&parse("gdt:wpn_"));
    let got: Vec<bool> = assets.iter().map(|a| m.matches(a)).collect();
    assert_eq!(got, [false, false, true, false]);
    let rev: Vec<bool> = assets.iter().rev().map(|a| m.matches(a)).collect();
    assert_eq!(rev, [false, true, false, false]);
}

#[test]
fn ap_brw_17_unknown_prefixes_and_empty_values_are_name_words() {
    let t = one("foo:bar");
    assert_eq!((t.kind, t.value.as_str(), t.raw.as_str()), (TokenKind::Name, "foo:bar", "foo:bar"));
    assert_eq!(one("type:").kind, TokenKind::Name);
    assert_eq!(one(":x").kind, TokenKind::Name);
    assert_eq!(one("has:modified").kind, TokenKind::Name);
    assert_eq!(one("is:bogus").kind, TokenKind::Name);
    assert_eq!(one("TYPE:fx").kind, TokenKind::Type);
}

#[test]
fn ap_brw_17_values_are_lower_cased_but_prop_values_are_kept() {
    assert_eq!(one("type:FX").value, "fx");
    assert_eq!(one("Mg42").value, "mg42");
    assert_eq!(one("prop:fireType=AUTO").value, "AUTO");
}

#[test]
fn ap_brw_19_prop_forms_and_operator_order() {
    let t = one("prop:damage>=100");
    assert_eq!((t.key.as_str(), t.op, t.value.as_str()), ("damage", PropOp::Ge, "100"));
    for (q, op) in [
        ("p:a<=1", PropOp::Le),
        ("p:a!=1", PropOp::Ne),
        ("p:a=1", PropOp::Eq),
        ("p:a>1", PropOp::Gt),
        ("p:a<1", PropOp::Lt),
        ("p:a~1", PropOp::Contains),
    ] {
        assert_eq!(one(q).op, op, "{q}");
    }
    let bare = one("prop:damage");
    assert_eq!((bare.key.as_str(), bare.op, bare.value.as_str()), ("damage", PropOp::None, ""));
    let any = one("prop:=7");
    assert_eq!((any.key.as_str(), any.op), ("", PropOp::Eq));
    // `>=` is tried before `=`: this reads `a` >= `b=c`, not `a>` = `b=c`.
    let both = one("prop:a>=b=c");
    assert_eq!((both.key.as_str(), both.op, both.value.as_str()), ("a", PropOp::Ge, "b=c"));
}

#[test]
fn ap_brw_19_prop_key_exists_and_partial_keys() {
    assert_eq!(run("prop:damage"), ["zm_mg42", "zm_mg42_camo", "mp_ar", "mp_pistol"]);
    assert_eq!(run("prop:DAMAGE"), ["zm_mg42", "zm_mg42_camo", "mp_ar", "mp_pistol"]);
    assert_eq!(run("prop:minDam"), ["mp_ar"]);
    assert_eq!(run("prop:nothing"), Vec::<String>::new());
}

#[test]
fn ap_brw_19_equals_is_case_insensitive_and_any_key_works() {
    assert_eq!(run("prop:fireType=auto"), ["zm_mg42", "mp_pistol"]);
    assert_eq!(run("prop:fireType!=auto"), Vec::<String>::new());
    assert_eq!(run("prop:=7"), ["zm_mg42_camo"]);
    assert_eq!(run("prop:~boom"), ["Castle_Fx"]);
    assert_eq!(run(r#"prop:note="big boom""#), ["Castle_Fx"]);
}

#[test]
fn ap_brw_19_numeric_comparisons_need_both_sides_to_be_numbers() {
    assert_eq!(run("prop:damage>=100"), ["zm_mg42", "mp_pistol"]);
    assert_eq!(run("prop:damage>100"), ["zm_mg42"]);
    assert_eq!(run("prop:damage<100"), ["zm_mg42_camo", "mp_ar"]);
    assert_eq!(run("prop:damage<=100"), ["zm_mg42_camo", "mp_ar", "mp_pistol"]);
    // fireType's values are not numbers: no comparison holds.
    assert_eq!(run("prop:fireType>1"), Vec::<String>::new());
    assert_eq!(run("prop:damage>abc"), Vec::<String>::new());
}

#[test]
fn ap_brw_19_a_not_equal_holds_for_any_property_that_differs() {
    // Some matching property has a different value, even when another equals it.
    assert_eq!(run("prop:damage!=100"), ["zm_mg42", "zm_mg42_camo", "mp_ar"]);
}

#[test]
fn ap_brw_20_off_default_and_changed_and_problems() {
    // zm_mg42: damage 150 vs 100; mp_ar: Ads 0 vs 1 (minDamage is no schema key); mp_pistol: AUTO equals auto.
    assert_eq!(run("is:modified"), ["zm_mg42", "mp_ar"]);
    assert_eq!(run("is:off-default"), ["zm_mg42", "mp_ar"]);
    assert_eq!(run("IS:OffDefault"), ["zm_mg42", "mp_ar"]);
    assert_eq!(run("is:changed"), ["mp_ar"]);
    assert_eq!(run("is:problems"), ["Castle_Fx"]);
    assert_eq!(run("has:problems"), ["Castle_Fx"]);
    assert_eq!(run("is:modified is:changed"), ["mp_ar"]);
}

#[test]
fn ap_brw_20_an_asset_with_no_schema_is_never_off_default() {
    assert_eq!(run("type:camo is:modified"), Vec::<String>::new());
}

#[test]
fn ap_prop_39_values_equal_is_case_insensitive_or_numeric_within_1e9() {
    assert!(query::values_equal("Auto", "auto"));
    assert!(query::values_equal("1", "1.0"));
    assert!(query::values_equal("0.5", "5e-1"));
    assert!(query::values_equal("1", "1.0000000001"));
    assert!(!query::values_equal("1", "1.00000001"));
    assert!(!query::values_equal("abc", "abd"));
    assert!(query::values_equal("", ""));
    assert!(!query::values_equal("", "0"));
}

#[test]
fn ap_prop_39_a_numeric_default_equal_to_the_value_is_not_modified() {
    let s = weapon_schema();
    let a = TestAsset::new("w", "weapon", "g.gdt")
        .prop("damage", "100.0")
        .prop("Ads", "1")
        .prop("fireType", "Auto")
        .schema(&s);
    assert!(!matches(&a, &parse("is:modified")));
    let b = TestAsset::new("w", "weapon", "g.gdt").prop("damage", "100.5").schema(&s);
    assert!(matches(&b, &parse("is:modified")));
    // Schema keys match ignoring case.
    let c = TestAsset::new("w", "weapon", "g.gdt").prop("DAMAGE", "5").schema(&s);
    assert!(matches(&c, &parse("is:modified")));
}

#[test]
fn ap_brw_21_prop_also_reads_extension_values() {
    let a = TestAsset::new("w", "weapon", "g.gdt").prop("damage", "1").ext("wtKick1", "2.5");
    assert!(matches(&a, &parse("prop:wtKick")));
    assert!(matches(&a, &parse("prop:wtKick1>2")));
    assert!(matches(&a, &parse("prop:=2.5")));
    assert!(!matches(&a, &parse("prop:wtKick1>3")));
    assert!(!matches(&a, &parse("prop:other")));
}

#[test]
fn ap_brw_22_tokens_combine_as_and_in_any_order() {
    assert_eq!(run("type:\"weapon\" prop:damage>=100 gdt:zm"), ["zm_mg42"]);
    assert_eq!(run("gdt:zm prop:damage>=100 type:\"weapon\""), ["zm_mg42"]);
    assert_eq!(run("is:problems type:fx castle"), ["Castle_Fx"]);
}

/// An asset that counts how often its values are read.
struct Counting<'a>(&'a Cell<usize>, TestAsset);

impl AssetView for Counting<'_> {
    fn name(&self) -> &str {
        self.1.name()
    }
    fn type_name(&self) -> &str {
        self.1.type_name()
    }
    fn gdt_name(&self) -> &str {
        self.1.gdt_name()
    }
    fn props(&self, visit: &mut dyn FnMut(&str, &str) -> ControlFlow<()>) {
        self.0.set(self.0.get() + 1);
        self.1.props(visit);
    }
    fn changed_this_session(&self) -> bool {
        false
    }
    fn has_problems(&self) -> bool {
        false
    }
    fn schema(&self) -> Option<&ap_gdf::AssetSchema> {
        None
    }
}

#[test]
fn ap_brw_22_property_tokens_are_read_only_after_the_cheap_ones_pass() {
    let reads = Cell::new(0);
    let list = [
        Counting(&reads, TestAsset::new("a", "weapon", "g.gdt").prop("damage", "9")),
        Counting(&reads, TestAsset::new("b", "fx", "g.gdt").prop("damage", "9")),
        Counting(&reads, TestAsset::new("c", "weapon", "g.gdt").prop("damage", "9")),
    ];
    let mut m = query::Matcher::new(&parse("type:\"weapon\" prop:damage>1"));
    assert!(m.touches_properties());
    let hits = list.iter().filter(|a| m.matches(*a)).count();
    assert_eq!((hits, reads.get()), (2, 2), "the fx is never read");
}

#[test]
fn ap_brw_22_a_matcher_follows_a_changing_type_and_gdt() {
    // The matcher remembers the last type's answer; it must not carry it to the next type.
    let c = corpus();
    let mut m = query::Matcher::new(&parse("type:\"weapon\" gdt:\"mp_weapons\""));
    let got: Vec<bool> = c.iter().map(|a| m.matches(a)).collect();
    assert_eq!(got, [false, false, true, true, false]);
    let back: Vec<bool> = c.iter().rev().map(|a| m.matches(a)).collect();
    assert_eq!(back, [false, true, true, false, false]);
}

#[test]
fn ap_brw_17_gdt_helpers() {
    assert_eq!(query::short_gdt("source_data/zm/zm_weapons.gdt"), "zm_weapons");
    assert_eq!(query::short_gdt("source_data\\zm\\ZM_Weapons.GDT"), "ZM_Weapons");
    assert_eq!(query::short_gdt("plain"), "plain");
    assert_eq!(query::short_gdt(".gdt"), "");
    assert_eq!(query::gdt_folder("source_data/zm/zm_weapons.gdt"), "source_data/zm");
    assert_eq!(query::gdt_folder("zm_weapons.gdt"), "");
    assert_eq!(query::gdt_folder("/x.gdt"), "");
}

#[test]
fn ap_brw_17_touches_properties_and_first_name_word() {
    assert!(query::touches_properties(&parse("a prop:x")));
    assert!(query::touches_properties(&parse("is:modified")));
    assert!(!query::touches_properties(&parse("a type:x is:changed is:problems")));
    assert_eq!(query::first_name_word(&parse("type:fx Castle zm")), "castle");
    assert_eq!(query::first_name_word(&parse("type:fx")), "");
}

#[test]
fn ap_brw_17_non_ascii_names_match_ignoring_case() {
    let a = TestAsset::new("Größe_Äxt", "weapon", "g.gdt").prop("Größe", "Ä");
    assert!(matches(&a, &parse("äxt")));
    assert!(!matches(&a, &parse("GRÖSSE")), "ß does not fold to SS in OrdinalIgnoreCase");
    assert!(matches(&a, &parse("prop:größe=ä")));
    assert!(matches(&a, &parse("prop:~Ä")));
}

#[test]
fn ap_brw_fix_an_unclosed_quote_is_a_value_still_being_typed() {
    // 0.4.4 kept the quote in the value, so `"zm m` searched for the text `"zm m` and found nothing while typing, and
    // `type:"weap` was an exact type named `"weap`. The quote that has not closed is dropped; the token still holds the
    // rest of the text, spaces included.
    let t = one(r#""zm m"#);
    assert_eq!((t.kind, t.value.as_str()), (TokenKind::Name, "zm m"));
    assert_eq!(run(r#""zm_mg4"#), ["zm_mg42", "zm_mg42_camo"]);
    let ty = one(r#"type:"weap"#);
    assert_eq!((ty.kind, ty.value.as_str(), ty.exact), (TokenKind::Type, "weap", false));
    assert_eq!(run(r#"type:"weap"#).len(), 4);
    // A trailing space inside the open quote is not part of the value.
    assert_eq!(one("type:\"fx ").value, "fx");
    // A bare quote is nothing yet.
    assert_eq!(run("\"").len(), 5);
    // Quotes inside a word are harmless as before.
    assert_eq!(one(r#"a"b c"d"#).value, r#"a"b c"d"#);
}

#[test]
fn ap_brw_the_open_quote_swallows_the_rest_of_the_query_as_before() {
    // Kept: an unbalanced quote carries everything after it into its token (it is how a value with spaces is typed).
    assert_eq!(query::tokenize(r#"type:fx "a b c"#), ["type:fx", r#""a b c"#]);
    assert!(query::has_open_quote(r#"x "a b"#));
    assert!(!query::has_open_quote(r#"x "a b""#));
}

#[test]
fn ap_prop_fix_a_decimal_comma_is_not_a_number_in_a_query() {
    // 0.4.4 read `0,5` as 5 (NumberStyles.Any takes the comma as a group separator), so `prop:damage>=0,5` matched a
    // damage of 3 and `is:modified` thought "1,5" equalled a default of 15.
    let a = TestAsset::new("w", "weapon", "g.gdt").prop("damage", "3");
    assert!(!matches(&a, &parse("prop:damage>=0,5")));
    assert!(matches(&a, &parse("prop:damage>=0.5")));
    let b = TestAsset::new("w", "weapon", "g.gdt").prop("damage", "0,5");
    assert!(!matches(&b, &parse("prop:damage<10")));
    assert!(!query::values_equal("1,5", "15"));
}

#[test]
fn ap_brw_a_second_pass_over_the_same_matcher_is_pure() {
    let c = corpus();
    let tokens = parse("prop:damage>=100 type:weapon");
    let mut m = query::Matcher::new(&tokens);
    let a: Vec<bool> = c.iter().map(|x| m.matches(x)).collect();
    let b: Vec<bool> = c.iter().map(|x| m.matches(x)).collect();
    assert_eq!(a, b);
}

#[test]
fn ap_brw_18_a_value_naming_an_existing_type_or_gdt_is_exact() {
    use ap_model::query::Existing;
    let c = corpus();
    let existing = Existing::new(
        c.iter().map(|a| a.ty.as_str()),
        c.iter().map(|a| a.gdt.as_str()),
    );
    let mut exact = parse("type:weapon");
    existing.mark(&mut exact);
    assert!(exact[0].exact);
    let found: Vec<&str> = names(&match_all(&c, &exact));
    assert_eq!(found, ["zm_mg42", "mp_ar", "mp_pistol"], "weapon, not weaponcamo");
    // A partial name stays a partial match.
    let mut partial = parse("type:weap");
    existing.mark(&mut partial);
    assert!(!partial[0].exact);
    assert_eq!(names(&match_all(&c, &partial)).len(), 4, "weap still finds the camo");
    // A GDT by its short name, by its path, and not by a part.
    for q in ["gdt:zm_weapons", "gdt:source_data/zm/zm_weapons.gdt", "GDT:ZM_Weapons"] {
        let mut t = parse(q);
        existing.mark(&mut t);
        assert!(t[0].exact, "{q}");
    }
    let mut part = parse("gdt:zm_w");
    existing.mark(&mut part);
    assert!(!part[0].exact);
    // Already exact (quoted) stays so; other kinds are never marked.
    let mut mixed = parse("\"type:weapon\" is:changed fire");
    existing.mark(&mut mixed);
    assert!(mixed.iter().filter(|t| t.kind != TokenKind::Type).all(|t| !t.exact));
}
