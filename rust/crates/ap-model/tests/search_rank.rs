//! Ranking and facets (AP-BRW-23, 24, 25; AP-PROP-64): the Explorer's flat list, the search menu's top 50, the
//! reference field's suggestions.

mod search_support;

use ap_model::query::{self, FLAT_RESULT_LIMIT, build_facets, effective_facet, name_rank, rank_results, top_ranked};
use search_support::{TestAsset, names};

fn assets(list: &[(&str, &str)]) -> Vec<TestAsset> {
    list.iter().map(|(n, t)| TestAsset::new(n, t, "g.gdt")).collect()
}

fn refs(v: &[TestAsset]) -> Vec<&TestAsset> {
    v.iter().collect()
}

#[test]
fn ap_brw_23_prefix_first_then_shorter_then_name_then_hit_order() {
    let list = assets(&[
        ("mg42_long_name", "weapon"),
        ("mg42", "weapon"),
        ("MG41", "weapon"),
        ("mg4b", "weapon"),
        ("a_mg4", "weapon"),
        ("Mg42", "weapon"), // same name as "mg42" ignoring case: hit order decides
    ]);
    let groups = vec![refs(&list)];
    let got = names(&top_ranked(&groups, None, "mg4", 100));
    // starts with mg4: lengths 4 (mg4b, MG41, mg42, Mg42 by name in natural order, numbers by value (issue #1), then
    // hit order), then 14; contains: a_mg4 (5).
    assert_eq!(got, ["mg4b", "MG41", "mg42", "Mg42", "mg42_long_name", "a_mg4"]);
}

#[test]
fn ap_brw_23_hit_order_runs_across_groups_in_order() {
    let a = assets(&[("zz", "t")]);
    let b = assets(&[("ZZ", "t")]);
    let got = names(&top_ranked(&[refs(&a), refs(&b)], None, "z", 10));
    assert_eq!(got, ["zz", "ZZ"]);
    let got = names(&top_ranked(&[refs(&b), refs(&a)], None, "z", 10));
    assert_eq!(got, ["ZZ", "zz"]);
}

#[test]
fn ap_brw_23_a_facet_narrows_the_list_by_type_ignoring_case() {
    let list = assets(&[("mg_a", "weapon"), ("mg_b", "fx"), ("mg_c", "WEAPON")]);
    let groups = vec![refs(&list)];
    assert_eq!(names(&top_ranked(&groups, Some("weapon"), "mg", 10)), ["mg_a", "mg_c"]);
    assert_eq!(names(&top_ranked(&groups, Some("fx"), "mg", 10)), ["mg_b"]);
    assert!(top_ranked(&groups, Some("xanim"), "mg", 10).is_empty());
}

#[test]
fn ap_brw_24_the_list_stops_at_5000_with_its_note() {
    let list: Vec<TestAsset> = (0..5200).map(|i| TestAsset::new(&format!("mg_{i:05}"), "weapon", "g.gdt")).collect();
    let groups = vec![refs(&list)];
    let r = rank_results(&groups, None, "mg");
    assert_eq!(FLAT_RESULT_LIMIT, 5000);
    assert_eq!(r.rows.len(), 5000);
    assert_eq!(r.shown, 5200);
    assert_eq!(r.note, "Showing the first 5,000 of 5,200. Refine the search to see the rest.");
    assert_eq!(r.rows[0].name, "mg_00000");
    assert_eq!(r.rows[4999].name, "mg_04999");
}

#[test]
fn ap_brw_24_no_note_at_or_under_the_limit_or_for_a_small_facet() {
    let mut list: Vec<TestAsset> =
        (0..5000).map(|i| TestAsset::new(&format!("mg_{i:05}"), "weapon", "g.gdt")).collect();
    assert!(rank_results(&[refs(&list)], None, "mg").note.is_empty());
    list.push(TestAsset::new("mg_fx", "fx", "g.gdt"));
    let groups = vec![refs(&list)];
    assert!(!rank_results(&groups, None, "mg").note.is_empty());
    let fx = rank_results(&groups, Some("fx"), "mg");
    assert_eq!((fx.rows.len(), fx.shown), (1, 1));
    assert!(fx.note.is_empty());
    assert!(rank_results::<TestAsset>(&[], None, "mg").rows.is_empty());
}

#[test]
fn ap_brw_24_the_cut_keeps_the_best_rows_not_the_first_found() {
    // 5,100 contain-only hits found first; the prefix hits come last and must still lead.
    let mut list: Vec<TestAsset> =
        (0..5100).map(|i| TestAsset::new(&format!("x_mg_{i:05}"), "weapon", "g.gdt")).collect();
    list.push(TestAsset::new("mg_late", "weapon", "g.gdt"));
    let groups = vec![refs(&list)];
    let rows = top_ranked(&groups, None, "mg", 5000);
    assert_eq!(rows[0].name, "mg_late");
    assert_eq!(rows.len(), 5000);
}

#[test]
fn ap_brw_25_facets_by_count_then_type_and_hidden_for_one_type() {
    let by_type = query::sort_counts(vec![("fx".into(), 2), ("weapon".into(), 8), ("camo".into(), 2)]);
    assert_eq!(by_type, [("weapon".to_owned(), 8), ("camo".to_owned(), 2), ("fx".to_owned(), 2)]);
    let labels: Vec<String> = build_facets(&by_type, None).into_iter().map(|f| f.label).collect();
    assert_eq!(labels, ["All 12", "weapon 8", "camo 2", "fx 2"]);
    let picked = build_facets(&by_type, Some("CAMO"));
    assert_eq!(picked.iter().map(|f| f.active).collect::<Vec<_>>(), [false, false, true, false]);
    assert_eq!(picked[0].type_name, None);
    assert!(build_facets(&by_type[..1], None).is_empty());
    assert!(build_facets(&[], None).is_empty());
    let big = build_facets(&[("weapon".into(), 12_345), ("fx".into(), 1)], None);
    assert_eq!(big[0].label, "All 12,346");
    assert_eq!(big[1].label, "weapon 12,345");
}

#[test]
fn ap_brw_25_a_facet_the_query_no_longer_finds_clears() {
    let by_type = vec![("weapon".to_owned(), 3)];
    assert_eq!(effective_facet(&by_type, Some("WEAPON")), Some("WEAPON"));
    assert_eq!(effective_facet(&by_type, Some("fx")), None);
    assert_eq!(effective_facet(&by_type, None), None);
}

#[test]
fn ap_brw_25_type_counts_over_groups() {
    let a = assets(&[("a", "weapon"), ("b", "fx")]);
    let b = assets(&[("c", "weapon")]);
    let counts = query::type_counts(&[refs(&a), refs(&b)]);
    assert_eq!(counts, [("weapon".to_owned(), 2), ("fx".to_owned(), 1)]);
}

#[test]
fn ap_prop_64_name_rank_exact_prefix_contains() {
    assert_eq!(name_rank("mg42", "MG42"), Some((0, 4)));
    assert_eq!(name_rank("mg42_x", "mg42"), Some((1, 6)));
    assert_eq!(name_rank("a_mg42", "mg42"), Some((2, 6)));
    assert_eq!(name_rank("mg41", "mg42"), None);
    // An empty query is a prefix of everything (exact for the empty name).
    assert_eq!(name_rank("abc", ""), Some((1, 3)));
    assert_eq!(name_rank("", ""), Some((0, 0)));
    // Lengths are .NET UTF-16 lengths.
    assert_eq!(name_rank("ä😀", "ä"), Some((1, 3)));
}

#[test]
fn ap_prop_64_suggestions_rank_exact_prefix_contains_then_shorter_then_name_top_50() {
    let mut list = assets(&[
        ("zm_gun", "weapon"),
        ("gun", "weapon"),
        ("gunner", "weapon"),
        ("Gun2", "weapon"),
        ("a_gun", "weapon"),
    ]);
    for i in 0..80 {
        list.push(TestAsset::new(&format!("gun_{i:02}"), "weapon", "g.gdt"));
    }
    let got = query::suggest_refs(&list, "gun");
    assert_eq!(got.len(), 50);
    assert_eq!(names(&got[..5]), ["gun", "Gun2", "gunner", "gun_00", "gun_01"]);
    // a_gun / zm_gun (contains) come after every prefix hit, which fill the 50.
    assert!(got.iter().all(|a| a.name != "a_gun"));
    let few = assets(&[("zm_gun", "weapon"), ("a_gun", "weapon"), ("gun", "weapon")]);
    assert_eq!(names(&query::suggest_refs(&few, "GUN")), ["gun", "a_gun", "zm_gun"]);
    assert!(query::suggest_refs(&few, "nothing").is_empty());
}

#[test]
fn ap_brw_the_search_menu_keeps_the_best_50_and_counts_every_hit() {
    let list: Vec<TestAsset> = (0..120).map(|i| TestAsset::new(&format!("mg{i:03}"), "weapon", "g.gdt")).collect();
    let groups = vec![refs(&list[..60]), refs(&list[60..])];
    let (top, total) = query::menu_top(&groups, "mg");
    assert_eq!((top.len(), total), (50, 120));
    assert_eq!(top[0].name, "mg000");
    assert_eq!(top[49].name, "mg049");
    assert_eq!(query::menu_count_text(1), "1 result");
    assert_eq!(query::menu_count_text(0), "0 results");
    assert_eq!(query::menu_count_text(12_345), "12,345 results");
}

#[test]
fn ap_brw_the_menu_with_no_name_word_ranks_all_alike_so_shorter_names_lead() {
    let list = assets(&[("bbb", "t"), ("a", "t"), ("cc", "t")]);
    let (top, _) = query::menu_top(&[refs(&list)], "");
    assert_eq!(names(&top), ["a", "cc", "bbb"]);
}

#[test]
fn ap_brw_group_thousands() {
    assert_eq!(query::group_thousands(0), "0");
    assert_eq!(query::group_thousands(999), "999");
    assert_eq!(query::group_thousands(1000), "1,000");
    assert_eq!(query::group_thousands(1_234_567), "1,234,567");
}

#[test]
fn ap_brw_23_a_facet_narrows_the_list_and_the_count_but_not_the_facet_row() {
    use ap_model::query::{build_facets, effective_facet, rank_results, type_counts};
    let a = TestAsset::new("zm_gun", "weapon", "g.gdt");
    let b = TestAsset::new("zm_gun_camo", "weaponcamo", "g.gdt");
    let c = TestAsset::new("zm_gun_fx", "fx", "g.gdt");
    let d = TestAsset::new("zm_gun2", "weapon", "g.gdt");
    let hits = vec![vec![&a, &b], vec![&c, &d]];
    let counts = type_counts(&hits);
    assert_eq!(counts[0], ("weapon".to_owned(), 2));
    let labels: Vec<String> = build_facets(&counts, None).into_iter().map(|f| f.label).collect();
    assert_eq!(labels, ["All 4", "weapon 2", "fx 1", "weaponcamo 1"]);
    // Picking weapon: two rows, the shown count is the facet's, and the row keeps offering the others.
    let facet = effective_facet(&counts, Some("weapon"));
    assert_eq!(facet, Some("weapon"));
    let ranked = rank_results(&hits, facet, "gun");
    assert_eq!(ranked.shown, 2);
    assert_eq!(ranked.rows.iter().map(|r| r.name.as_str()).collect::<Vec<_>>(), ["zm_gun", "zm_gun2"]);
    assert!(build_facets(&counts, facet).iter().find(|f| f.active).is_some_and(|f| f.label == "weapon 2"));
    // A facet the query no longer finds clears itself.
    assert_eq!(effective_facet(&counts, Some("xmodel")), None);
}

#[test]
fn ap_brw_23_the_facet_row_keeps_all_and_the_picked_one_and_puts_the_rest_behind_a_count() {
    use ap_model::query::fit_facets;
    let counts: Vec<(String, usize)> = ["weapon", "fx", "xmodel", "xanim", "material", "image"]
        .iter()
        .enumerate()
        .map(|(i, t)| ((*t).to_owned(), 10 - i))
        .collect();
    let facets = build_facets(&counts, Some("image"));
    // Room for everything: nothing hidden.
    assert_eq!(fit_facets(&facets, 500), ((0..facets.len()).collect(), 0));
    // A narrow row: All, what fits in order, and the picked one even though it is last.
    let (shown, hidden) = fit_facets(&facets, 40);
    assert_eq!(shown.first(), Some(&0));
    assert_eq!(shown.last(), Some(&(facets.len() - 1)), "the picked facet stays");
    assert_eq!(hidden, facets.len() - shown.len());
    assert!(hidden > 0);
    // Even no room shows All and the picked one.
    let (shown, _) = fit_facets(&facets, 0);
    assert_eq!(shown, [0, facets.len() - 1]);
}
