//! Validation messages (AP-PROP-09, 11, 12, 14; AP-PROP-48 fix): the exact strings and the one number parser.

mod search_support;

use ap_gdf::runtime::PropertyRule;
use ap_gdf::{AssetSchema, CiMap, PropertyDef, PropertyKind, PropertyTextEditor};
use ap_model::validate::{ProblemRecord, check, count_problems, parent_values, parse_number};
use search_support::Known;

fn num(min: f64, max: f64) -> PropertyDef {
    let mut d = PropertyDef::new("damage", "Damage", "c", PropertyKind::Number, "");
    d.min = min;
    d.max = max;
    d
}

fn nobody() -> Known {
    Known::new(&[])
}

#[test]
fn ap_prop_09_a_non_number_is_flagged_empty_is_fine() {
    let d = num(0.0, 0.0);
    assert_eq!(check(&d, "x", &nobody(), true, None), Some("‘x’ is not a number".to_owned()));
    assert_eq!(check(&d, "", &nobody(), true, None), None);
    assert_eq!(check(&d, " ", &nobody(), true, None), Some("‘ ’ is not a number".to_owned()));
    assert_eq!(check(&d, "12", &nobody(), true, None), None);
    assert_eq!(check(&d, " -1.5e3 ", &nobody(), true, None), None);
}

#[test]
fn ap_prop_09_out_of_range_names_the_range_in_the_0_hash_format() {
    let d = num(0.0, 100.0);
    assert_eq!(check(&d, "101", &nobody(), true, None), Some("101 is outside 0–100".to_owned()));
    assert_eq!(check(&d, "-1", &nobody(), true, None), Some("-1 is outside 0–100".to_owned()));
    assert_eq!(check(&d, "100", &nobody(), true, None), None);
    assert_eq!(check(&d, "0", &nobody(), true, None), None);
    let f = num(-0.5, 1.2345);
    assert_eq!(check(&f, "2", &nobody(), true, None), Some("2 is outside -0.5–1.235".to_owned()));
    // Never clamped, and a value is shown as written.
    assert_eq!(check(&f, "2.000", &nobody(), true, None), Some("2.000 is outside -0.5–1.235".to_owned()));
}

#[test]
fn ap_prop_09_no_range_unless_max_is_above_min() {
    assert_eq!(check(&num(5.0, 5.0), "999", &nobody(), true, None), None);
    assert_eq!(check(&num(5.0, 1.0), "999", &nobody(), true, None), None);
}

#[test]
fn ap_prop_09_range_bound_format() {
    use ap_model::validate::format_range_bound as f;
    assert_eq!(
        (f(0.0), f(100.0), f(1.5), f(0.1234), f(0.1235), f(-2.0)),
        ("0".into(), "100".into(), "1.5".into(), "0.123".into(), "0.124".into(), "-2".into())
    );
    assert_eq!(f(1e6), "1000000");
    assert_eq!(f(f64::INFINITY), "Infinity");
}

#[test]
fn ap_prop_09_parse_number_is_the_invariant_cultures() {
    for (s, v) in [
        ("1", 1.0),
        ("-1", -1.0),
        ("+2.5", 2.5),
        (".5", 0.5),
        ("5.", 5.0),
        ("1e3", 1000.0),
        ("1E-2", 0.01),
        (" 7\t", 7.0),
        ("1.e2", 100.0),
    ] {
        assert_eq!(parse_number(s), Some(v), "{s}");
    }
    for s in ["", " ", "x", "1x", "e5", "1e", "1e+", ".", "-", "+-1", "--1", "1.2.3", "0x10", "1 2", "5-", "(5)", "$5"]
    {
        assert_eq!(parse_number(s), None, "{s:?}");
    }
    assert_eq!(parse_number("Infinity"), Some(f64::INFINITY));
    assert_eq!(parse_number("-infinity"), Some(f64::NEG_INFINITY));
    assert!(parse_number("NaN").is_some_and(f64::is_nan));
    assert_eq!(parse_number("1e999"), Some(f64::INFINITY));
}

#[test]
fn ap_prop_fix_a_decimal_comma_is_not_a_number() {
    // 0.4.4 validated with NumberStyles.Any, which reads `,` as a thousands separator: `0,5` was 5, a number, no
    // problem, while the editor parsed another way. One parser, no comma.
    assert_eq!(parse_number("0,5"), None);
    assert_eq!(parse_number("1,000"), None);
    let d = num(0.0, 10.0);
    assert_eq!(check(&d, "0,5", &nobody(), true, None), Some("‘0,5’ is not a number".to_owned()));
    assert_eq!(check(&d, "1,000", &nobody(), true, None), Some("‘1,000’ is not a number".to_owned()));
}

#[test]
fn ap_prop_11_toggle_allows_0_1_and_empty() {
    let d = PropertyDef::new("ads", "ADS", "c", PropertyKind::Toggle, "");
    for ok in ["0", "1", ""] {
        assert_eq!(check(&d, ok, &nobody(), true, None), None);
    }
    assert_eq!(check(&d, "2", &nobody(), true, None), Some("‘2’ should be 0 or 1".to_owned()));
    assert_eq!(check(&d, "true", &nobody(), true, None), Some("‘true’ should be 0 or 1".to_owned()));
    assert_eq!(check(&d, "1.0", &nobody(), true, None), Some("‘1.0’ should be 0 or 1".to_owned()));
}

fn choice(key: &str, options: &[&str]) -> PropertyDef {
    let mut d = PropertyDef::new(key, key, "c", PropertyKind::Choice, "");
    d.choices = options.iter().map(|s| (*s).to_owned()).collect();
    d
}

#[test]
fn ap_prop_12_choice_matches_ignoring_case_empty_or_no_options_is_fine() {
    let d = choice("fireType", &["auto", "single"]);
    assert_eq!(check(&d, "AUTO", &nobody(), true, None), None);
    assert_eq!(check(&d, "", &nobody(), true, None), None);
    assert_eq!(
        check(&d, "burst", &nobody(), true, None),
        Some("‘burst’ isn't one of this property's options".to_owned())
    );
    assert_eq!(check(&choice("k", &[]), "anything", &nobody(), true, None), None);
}

#[test]
fn ap_prop_12_options_for_this_asset_replace_the_schemas() {
    let d = choice("compressionMethod", &["a", "b"]);
    let only_c = vec!["c".to_owned()];
    assert_eq!(check(&d, "c", &nobody(), true, Some(&only_c)), None);
    assert!(check(&d, "a", &nobody(), true, Some(&only_c)).is_some());
    // An empty list of options for this asset offers nothing to check against.
    assert_eq!(check(&d, "zzz", &nobody(), true, Some(&[])), None);
}

#[test]
fn ap_prop_12_surface_type_error_is_refused_by_name() {
    let d = choice("surfaceType", &["<error>", "default"]);
    assert_eq!(
        check(&d, "<error>", &nobody(), true, None),
        Some("Pick another option: <error> means nothing was chosen, and the build rejects it".to_owned())
    );
    assert_eq!(check(&d, "default", &nobody(), true, None), None);
    // Only that key, spelled exactly.
    let other = choice("SurfaceType", &["<error>"]);
    assert_eq!(check(&other, "<error>", &nobody(), true, None), None);
}

#[test]
fn ap_prop_14_a_reference_must_name_an_indexed_or_shipped_asset() {
    let mut d = PropertyDef::new("gunModel", "Model", "c", PropertyKind::AssetRef, "");
    d.ref_type = "xmodel".into();
    let mut known = Known::new(&[("xmodel", "gun_a")]);
    known.shipped = vec![("xmodel", "stock_gun")];
    assert_eq!(check(&d, "gun_a", &known, true, None), None);
    assert_eq!(check(&d, "stock_gun", &known, true, None), None);
    assert_eq!(check(&d, "", &known, true, None), None);
    assert_eq!(check(&d, "gun_b", &known, true, None), Some("No xmodel named ‘gun_b’".to_owned()));
    // The type matters.
    assert_eq!(
        check(&d, "gun_a", &Known::new(&[("fx", "gun_a")]), true, None),
        Some("No xmodel named ‘gun_a’".to_owned())
    );
}

#[test]
fn ap_prop_16_a_file_field_asks_the_cache_only_when_files_are_wanted() {
    let d = PropertyDef::new("path", "Path", "c", PropertyKind::Text, "");
    let mut known = Known::new(&[]);
    known.file_problem = Some("No file at ‘x’");
    assert_eq!(check(&d, "x", &known, true, None), Some("No file at ‘x’".to_owned()));
    assert_eq!(check(&d, "x", &known, false, None), None);
    assert_eq!(check(&d, "x", &nobody(), true, None), None);
}

#[test]
fn ap_prop_20_a_line_list_field_reports_its_missing_materials() {
    let mut d = PropertyDef::new("materials", "Materials", "c", PropertyKind::Text, "");
    d.text_editor = PropertyTextEditor::Lines;
    assert_eq!(
        check(&d, r"m1\r\nm2\r\n", &Known::new(&[("material", "m1")]), true, None),
        Some("No material named ‘m2’".to_owned())
    );
    // A line list is never asked about files.
    let mut known = Known::new(&[]);
    known.file_problem = Some("never");
    let plain = {
        let mut p = PropertyDef::new("comments", "Comments", "c", PropertyKind::Text, "");
        p.text_editor = PropertyTextEditor::Lines;
        p
    };
    assert_eq!(check(&plain, "x", &known, true, None), None);
}

#[test]
fn ap_prop_09_a_closure_is_a_lookup_that_ships_nothing() {
    let mut d = PropertyDef::new("ref", "Ref", "c", PropertyKind::AssetRef, "");
    d.ref_type = "fx".into();
    let exists = |t: &str, n: &str| t == "fx" && n == "boom";
    assert_eq!(check(&d, "boom", &exists, true, None), None);
    assert!(check(&d, "bang", &exists, true, None).is_some());
}

// ── The problem count ─────────────────────────────────────────────────────────────────────────────────────────────

struct Rec {
    ty: &'static str,
    name: &'static str,
    parent: Option<&'static str>,
    props: Vec<(&'static str, &'static str)>,
}

impl ProblemRecord for Rec {
    fn type_name(&self) -> &str {
        self.ty
    }
    fn name(&self) -> &str {
        self.name
    }
    fn parent(&self) -> Option<&str> {
        self.parent
    }
    fn each_property(&self, visit: &mut dyn FnMut(&str, &str)) {
        for (k, v) in &self.props {
            visit(k, v);
        }
    }
}

fn schema() -> AssetSchema {
    let mut damage = num(0.0, 100.0);
    damage.default = "50".into();
    let mut ads = PropertyDef::new("ads", "ADS", "c", PropertyKind::Toggle, "");
    ads.default = "0".into();
    let mut fire = choice("fireType", &["auto", "single"]);
    fire.default = "auto".into();
    let mut hidden = num(0.0, 1.0);
    hidden.key = "hidden".into();
    hidden.default = "9".into(); // would be out of range, but the deffile hides it
    hidden.default_visible = false;
    AssetSchema::new("weapon", "weapon.gdf", vec![damage, ads, fire, hidden])
}

fn lookup<'r>(all: &'r [Rec]) -> impl Fn(&str, &str) -> Option<&'r Rec> {
    move |t, n| all.iter().find(|r| r.ty == t && r.name.eq_ignore_ascii_case(n))
}

fn no_overlay(_: &CiMap<String>) -> Option<CiMap<PropertyRule>> {
    None
}

#[test]
fn ap_brw_27_the_count_is_every_visible_property_failing_its_check() {
    let s = schema();
    let all = vec![Rec { ty: "weapon", name: "w", parent: None, props: vec![("damage", "500"), ("ads", "7")] }];
    let n = count_problems(&all[0], Some(&s), &lookup(&all), &nobody(), &no_overlay);
    assert_eq!(n, 2, "damage out of range and ads not a toggle; the hidden default is nobody's problem");
    assert_eq!(count_problems(&all[0], None, &lookup(&all), &nobody(), &no_overlay), 0);
}

#[test]
fn ap_brw_27_an_inherited_value_counts_and_the_childs_own_overrides_it() {
    let s = schema();
    let all = vec![
        Rec { ty: "weapon", name: "base", parent: None, props: vec![("damage", "500")] },
        Rec { ty: "weapon", name: "kid", parent: Some("BASE"), props: vec![] },
        Rec { ty: "weapon", name: "fixed", parent: Some("base"), props: vec![("damage", "10")] },
    ];
    assert_eq!(count_problems(&all[1], Some(&s), &lookup(&all), &nobody(), &no_overlay), 1);
    assert_eq!(count_problems(&all[2], Some(&s), &lookup(&all), &nobody(), &no_overlay), 0);
}

#[test]
fn ap_brw_27_parent_chains_stop_at_cycles_and_missing_parents() {
    let all = vec![
        Rec { ty: "weapon", name: "a", parent: Some("b"), props: vec![("x", "from_a"), ("y", "from_a")] },
        Rec { ty: "weapon", name: "b", parent: Some("a"), props: vec![("x", "from_b"), ("z", "from_b")] },
        Rec { ty: "weapon", name: "c", parent: Some("ghost"), props: vec![] },
        Rec { ty: "weapon", name: "d", parent: None, props: vec![] },
    ];
    let values = parent_values(&all[0], &lookup(&all)).expect("has a parent");
    assert_eq!(values.get("x").map(String::as_str), Some("from_b"));
    assert_eq!(values.get("z").map(String::as_str), Some("from_b"));
    assert_eq!(values.get("y"), None);
    assert_eq!(parent_values(&all[2], &lookup(&all)).map(|m| m.len()), Some(0));
    assert!(parent_values(&all[3], &lookup(&all)).is_none());
}

#[test]
fn ap_brw_27_the_overlay_hides_properties_and_narrows_choices_per_asset() {
    let s = schema();
    let all =
        vec![Rec { ty: "weapon", name: "w", parent: None, props: vec![("damage", "500"), ("fireType", "single")] }];
    let overlay = |_: &CiMap<String>| {
        let mut o = CiMap::new();
        o.insert("damage", PropertyRule { visible: false, enabled: true, choices: None, choice_labels: None });
        o.insert(
            "fireType",
            PropertyRule { visible: true, enabled: true, choices: Some(vec!["auto".into()]), choice_labels: None },
        );
        o.insert("hidden", PropertyRule { visible: true, enabled: true, choices: None, choice_labels: None });
        Some(o)
    };
    // damage is hidden; fireType single isn't offered; hidden is shown by the overlay and its default 9 is out of range.
    assert_eq!(count_problems(&all[0], Some(&s), &lookup(&all), &nobody(), &overlay), 2);
}

#[test]
fn ap_prop_09_range_bound_rounds_from_fifteen_digits_half_away_from_zero() {
    use ap_model::validate::format_range_bound as f;
    for (n, want) in [
        (1.2345, "1.235"),
        (-1.2345, "-1.235"),
        (0.0005, "0.001"),
        (0.0004, "0"),
        (-0.0004, "-0"),
        (999.9995, "1000"),
        (0.9996, "1"),
        (1234567.0, "1234567"),
        (0.05, "0.05"),
        (12.3, "12.3"),
        (1e-7, "0"),
        (123456789012.5, "123456789012.5"),
        (-0.0, "-0"),
    ] {
        assert_eq!(f(n), want, "{n}");
    }
}
