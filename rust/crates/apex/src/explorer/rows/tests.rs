#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, reason = "tests")]

use std::sync::Arc;

use ap_gdt::index::index;
use ap_gdt::stamp::Stamp;
use ap_model::record::Timestamp;
use ap_model::store::{AssetStore, GdtLoad, MemorySource};

use super::*;
use crate::test_assets::{derived, enc, id, root, weapon_schema};

/// A store over GDTs held in memory: `(name relative to the install, asset blocks)`.
fn multi(files: &[(&str, Vec<String>)]) -> AssetStore {
    let mut source = MemorySource::new();
    let mut loads = Vec::new();
    for (name, blocks) in files {
        let path = format!(r"C:\bo3\{}", name.replace('/', "\\"));
        let bytes = format!("{{\r\n{}}}\r\n", blocks.concat()).into_bytes();
        source.insert(&path, bytes.clone());
        loads.push(GdtLoad {
            name: (*name).to_owned(),
            path: Some(path.into()),
            stamp: Some(Stamp::of(&bytes)),
            assets: index(&bytes, enc()),
            sidecar: None,
        });
    }
    let mut store = AssetStore::new(Arc::new(source), enc());
    store.add_gdts(loads);
    store.resolve_types();
    store.set_schema(weapon_schema());
    store
}

fn weapons() -> Vec<String> {
    vec![
        root("gun", "bulletweapon", &[("damage", "40")]),
        derived("gun_up", "gun", &[]),
        derived("gun_up2", "gun_up", &[]),
        root("other", "bulletweapon", &[]),
        derived("lost", "nowhere", &[]),
    ]
}

struct Setup {
    doc: Document,
    expanded: HashSet<String>,
    folded: HashSet<RecordId>,
}

impl Setup {
    fn new(files: &[(&str, Vec<String>)]) -> Self {
        Setup { doc: Document::new(multi(files)), expanded: HashSet::new(), folded: HashSet::new() }
    }

    fn open(mut self, keys: &[&str]) -> Self {
        self.expanded.extend(keys.iter().map(|k| (*k).to_owned()));
        self
    }

    fn build(&self, grouping: Grouping, hits: Option<&HashSet<RecordId>>) -> Vec<Row> {
        let tree = Tree {
            doc: &self.doc,
            hits,
            grouping,
            expanded: &self.expanded,
            folded: &self.folded,
            auto_limit: 2000,
            view: View::AS_0_4_4,
        };
        build(&tree, &mut HashSet::new())
    }

    fn shape(&self, rows: &[Row]) -> Vec<String> {
        rows.iter().map(|r| describe(&self.doc, r)).collect()
    }
}

/// A row as a line: indent by depth, `v`/`>` for a group, `-`/`+` after an asset holding derived ones.
fn describe(doc: &Document, row: &Row) -> String {
    match row {
        Row::Heading(h) => format!("# {h}"),
        Row::Group { label, depth, count, open, suffix, pinned, .. } => format!(
            "{}{} {label} ({count}){}{}",
            "  ".repeat(usize::from(*depth)),
            if *open { "v" } else { ">" },
            suffix.as_ref().map(|s| format!(" [{s}]")).unwrap_or_default(),
            if *pinned { " pinned" } else { "" },
        ),
        Row::Asset { id, depth, suffix, kids, pinned_entry, .. } => format!(
            "{}{}{}{}{}",
            "  ".repeat(usize::from(*depth)),
            doc.store.record(*id).name(),
            match kids {
                Some(true) => " +",
                Some(false) => " -",
                None => "",
            },
            suffix.as_ref().map(|s| format!(" [{s}]")).unwrap_or_default(),
            if *pinned_entry { " (pin)" } else { "" },
        ),
        Row::Stock { .. } => "stock".to_owned(),
    }
}

#[test]
fn ap_brw_12_derived_assets_nest_under_their_parent_down_a_whole_chain() {
    let unknown = format!("t:source_data/w.gdt:{}", ap_model::store::UNKNOWN_TYPE);
    let s = Setup::new(&[("source_data/w.gdt", weapons())]).open(&["g:source_data/w.gdt", "t:source_data/w.gdt:bulletweapon", &unknown]);
    let rows = s.build(Grouping::Gdt, None);
    let shape = s.shape(&rows);
    let at = |name: &str| shape.iter().position(|l| l.trim_start().starts_with(name)).unwrap_or_else(|| panic!("{name} in {shape:?}"));
    // gun (depth 2), then gun_up under it (3), gun_up2 under that (4), then the next root.
    assert_eq!(shape[at("gun")], "    gun -");
    assert_eq!(shape[at("gun_up ")], "      gun_up -");
    assert_eq!(shape[at("gun_up2")], "        gun_up2");
    assert!(at("gun") < at("gun_up ") && at("gun_up ") < at("gun_up2") && at("gun_up2") < at("other"));
    // The orphan sits flat at the base level, in its own type group (its parent is in no loaded GDT).
    assert!(shape.iter().any(|l| l == "    lost"), "{shape:?}");
}

#[test]
fn ap_brw_12_by_type_nests_too_and_matches_parent_names_ignoring_case() {
    let s = Setup::new(&[(
        "source_data/w.gdt",
        vec![root("Base_Gun", "bulletweapon", &[]), derived("child", "base_gun", &[]), derived("zz_orphan", "gone", &[])],
    )])
    .open(&["T:bulletweapon", &format!("T:{}", ap_model::store::UNKNOWN_TYPE)]);
    let shape = s.shape(&s.build(Grouping::Type, None));
    assert_eq!(
        shape,
        ["v bulletweapon (2)", "  Base_Gun - [w]", "    child [w]", "v unknown (1)", "  zz_orphan [w]"],
        "assets sort by name; the derived one is nested under its parent and carries the GDT as its suffix"
    );
}

#[test]
fn ap_brw_12_nesting_follows_the_result_set_not_the_install() {
    let s = Setup::new(&[("source_data/w.gdt", weapons())]).open(&["g:source_data/w.gdt", "t:source_data/w.gdt:bulletweapon"]);
    // Only the derived asset matched: its parent is not in the set, so it sits at the base level.
    let hits: HashSet<RecordId> = [id(&s.doc.store, "gun_up2")].into_iter().collect();
    let rows = s.build(Grouping::Gdt, Some(&hits));
    // One asset, one type: the GDT row names the type and its asset sits directly under it.
    assert_eq!(s.shape(&rows), ["v w (1) [bulletweapon]", "  gun_up2"]);
}

#[test]
fn ap_brw_12_a_folded_parent_hides_its_derived_assets_and_says_so() {
    let mut s = Setup::new(&[("source_data/w.gdt", weapons())]).open(&["g:source_data/w.gdt", "t:source_data/w.gdt:bulletweapon"]);
    let gun = id(&s.doc.store, "gun");
    s.folded.insert(gun);
    let shape = s.shape(&s.build(Grouping::Gdt, None));
    assert!(shape.contains(&"    gun +".to_owned()));
    assert!(!shape.iter().any(|l| l.contains("gun_up")), "{shape:?}");
    assert!(shape.iter().any(|l| l.trim() == "other"));
}

#[test]
fn ap_brw_fix_a_derivation_loop_still_lists_its_assets() {
    // 0.4.4 listed an asset only if a root led to it; two assets that name each other as parent were in the install
    // but nowhere in the Explorer.
    let s = Setup::new(&[("source_data/w.gdt", vec![derived("a_loop", "b_loop", &[]), derived("b_loop", "a_loop", &[])])])
        .open(&["g:source_data/w.gdt"]);
    let shape = s.shape(&s.build(Grouping::Gdt, None));
    assert!(shape.iter().any(|l| l.trim_start().starts_with("a_loop")), "{shape:?}");
    assert!(shape.iter().any(|l| l.trim_start().starts_with("b_loop")), "{shape:?}");
}

#[test]
fn ap_brw_10_a_single_type_gdt_names_its_type_and_skips_the_type_level() {
    let s = Setup::new(&[
        ("source_data/zm/mixed.gdt", vec![root("gun", "bulletweapon", &[]), root("spray", "weaponcamo", &[])]),
        ("source_data/zm/guns.gdt", vec![root("rifle", "bulletweapon", &[])]),
    ])
    .open(&["g:source_data/zm/mixed.gdt", "t:source_data/zm/mixed.gdt:bulletweapon", "g:source_data/zm/guns.gdt"]);
    let shape = s.shape(&s.build(Grouping::Gdt, None));
    assert_eq!(
        shape,
        ["v mixed (2)", "  v bulletweapon (1)", "    gun", "  > weaponcamo (1)", "v guns (1) [bulletweapon]", "  rifle"]
    );
}

#[test]
fn ap_brw_13_the_pinned_section_lists_pinned_assets_by_name_with_their_gdt() {
    let mut s = Setup::new(&[("source_data/w.gdt", weapons())]);
    s.doc.nav.pinned = vec!["gun".into(), "other".into()];
    let shape = s.shape(&s.build(Grouping::Gdt, None));
    assert_eq!(&shape[..4], ["# Pinned", "gun [w] (pin)", "other [w] (pin)", "# All assets"]);
    // Not while anything filters, and not with nothing pinned.
    let hits: HashSet<RecordId> = [id(&s.doc.store, "gun")].into_iter().collect();
    assert!(!s.shape(&s.build(Grouping::Gdt, Some(&hits))).iter().any(|l| l.starts_with('#')));
    s.doc.nav.pinned.clear();
    assert!(!s.shape(&s.build(Grouping::Gdt, None)).iter().any(|l| l.starts_with('#')));
}

#[test]
fn ap_brw_13_pinned_gdts_lead() {
    let mut s = Setup::new(&[
        ("source_data/a.gdt", vec![root("x", "bulletweapon", &[])]),
        ("source_data/b.gdt", vec![root("y", "bulletweapon", &[])]),
    ]);
    s.doc.nav.pinned_gdts = vec!["source_data/b.gdt".into()];
    let shape = s.shape(&s.build(Grouping::Gdt, None));
    assert!(shape[0].contains("b (1)") && shape[0].contains("pinned"), "{shape:?}");
    assert!(shape[1].contains("a (1)"));
}

#[test]
fn ap_brw_26_a_group_rolls_up_the_marks_of_what_is_under_it_even_folded() {
    let mut s = Setup::new(&[("source_data/w.gdt", weapons())]);
    let rows = s.build(Grouping::Gdt, None);
    let Row::Group { members, .. } = &rows[0] else { panic!("a GDT row") };
    assert_eq!(group_marks(&s.doc, members), (false, false));
    // An edit anywhere in the GDT lights the changed mark on its folded row.
    let gun = id(&s.doc.store, "gun");
    s.doc.store.set_value(gun, "damage", Some("99"), false, Timestamp(1));
    assert_eq!(group_marks(&s.doc, members), (true, false));
    // Problems are lazy (counted as assets are opened) and roll up the same way.
    let other = id(&s.doc.store, "other");
    assert!(s.doc.set_problem_count(other, 2));
    assert_eq!(group_marks(&s.doc, members), (true, true));
    assert_eq!(s.doc.problem_total, 2);
    assert!(s.doc.set_problem_count(other, 0));
    assert!(!group_marks(&s.doc, members).1);
    assert_eq!(s.doc.problem_total, 0);
}

#[test]
fn ap_brw_27_problems_are_counted_per_asset_and_summed_for_the_status_bar() {
    let mut s = Setup::new(&[("source_data/w.gdt", weapons())]);
    let (a, b) = (id(&s.doc.store, "gun"), id(&s.doc.store, "other"));
    assert!(s.doc.problems.is_empty(), "nothing is validated up front");
    s.doc.set_problem_count(a, 3);
    s.doc.set_problem_count(b, 1);
    assert_eq!(s.doc.problem_total, 4);
    s.doc.set_problem_count(a, 1);
    assert_eq!(s.doc.problem_total, 2);
    assert!(!s.doc.set_problem_count(a, 1), "the same count is no change");
    assert_eq!(s.doc.problems.len(), 2);
}

#[test]
fn ap_brw_15_splicing_one_gdt_equals_building_everything_and_leaves_the_others_alone() {
    let mut s = Setup::new(&[
        ("source_data/a.gdt", vec![root("x", "bulletweapon", &[]), root("x2", "bulletweapon", &[])]),
        ("source_data/b.gdt", vec![root("y", "bulletweapon", &[])]),
        ("source_data/c.gdt", vec![root("z", "bulletweapon", &[])]),
    ])
    .open(&["g:source_data/a.gdt", "g:source_data/c.gdt"]);
    let mut auto = HashSet::new();
    
    let mut rows = build(&tree_of(&s), &mut auto);
    let before = s.shape(&rows);
    // A copy of x appears in a.gdt.
    let x = id(&s.doc.store, "x");
    s.doc.store.duplicate(x).unwrap();
    let gdt_a = s.doc.store.record(x).gdt();
    splice_gdts(&mut rows, &tree_of(&s), &mut auto, &[gdt_a]);
    let after = s.shape(&rows);
    assert_eq!(after, s.shape(&build(&tree_of(&s), &mut HashSet::new())), "the same rows a full build makes");
    assert_eq!(after.len(), before.len() + 1);
    // The other GDTs' rows, and what was open in them, are as they were.
    assert_eq!(after[after.len() - 2..], before[before.len() - 2..]);
    assert!(after[0].starts_with("v a (3)"));
}

#[test]
fn ap_brw_15_a_gdt_created_for_the_asset_comes_last() {
    let mut s = Setup::new(&[("source_data/a.gdt", vec![root("x", "bulletweapon", &[])])]);
    let mut auto = HashSet::new();
    
    let mut rows = build(&tree_of(&s), &mut auto);
    let gdt = s.doc.store.create_gdt("fresh", true).unwrap();
    s.doc.store.create_asset("brand_new", "bulletweapon", gdt).unwrap();
    splice_gdts(&mut rows, &tree_of(&s), &mut auto, &[gdt]);
    let shape = s.shape(&rows);
    assert_eq!(shape.len(), 2);
    assert!(shape[1].contains("fresh (1)"), "{shape:?}");
}

#[test]
fn ap_brw_14_a_filtered_result_of_few_assets_opens_its_groups_and_many_do_not() {
    let s = Setup::new(&[("source_data/w.gdt", weapons())]);
    let few: HashSet<RecordId> = [id(&s.doc.store, "gun"), id(&s.doc.store, "other")].into_iter().collect();
    let tree = Tree { doc: &s.doc, hits: Some(&few), grouping: Grouping::Gdt, expanded: &s.expanded, folded: &s.folded, auto_limit: 2000, view: View::AS_0_4_4 };
    let mut auto = HashSet::new();
    let rows = build(&tree, &mut auto);
    assert!(s.shape(&rows)[0].starts_with("v w (2)"), "few hits open the GDT");
    assert!(auto.contains("g:source_data/w.gdt"));
    let tree = Tree { auto_limit: 1, ..tree };
    let rows = build(&tree, &mut HashSet::new());
    assert!(s.shape(&rows)[0].starts_with("> w (2)"), "many hits stay folded behind their count");
}

use super::super::filters::{self, Line};

fn options_of_files(files: &[(&str, Vec<String>)]) -> filters::Options {
    filters::options_of(&multi(files))
}

fn option_lines(lines: &[Line]) -> Vec<(String, bool)> {
    lines
        .iter()
        .filter_map(|l| if let Line::Option { item, on, .. } = l { Some((item.clone(), *on)) } else { None })
        .collect()
}

#[test]
fn ap_brw_25_the_filter_lists_are_by_name_and_tick_what_is_in_the_box() {
    let o = options_of_files(&[
        ("source_data/b.gdt", vec![root("camo1", "weaponcamo", &[])]),
        ("source_data/a.gdt", vec![root("x", "bulletweapon", &[]), root("x2", "bulletweapon", &[]), root("x3", "bulletweapon", &[])]),
    ]);
    // By name, as APE lists them, each with how many assets it holds.
    assert_eq!(o.types.iter().map(|t| (t.label.as_str(), t.count)).collect::<Vec<_>>(), [("bulletweapon", 3), ("weaponcamo", 1)]);
    assert_eq!(o.gdts.iter().map(|g| g.item.as_str()).collect::<Vec<_>>(), ["a", "b"]);
    assert_eq!(
        option_lines(&filters::type_lines(&o, "", "bulletweapon")),
        [("bulletweapon".to_owned(), true), ("weaponcamo".to_owned(), false)]
    );
    // Ticked GDTs come first.
    assert_eq!(option_lines(&filters::gdt_lines(&o, "", "b")), [("b".to_owned(), true), ("a".to_owned(), false)]);
}

#[test]
fn ap_brw_25_typing_narrows_types_and_gdts_by_name_only() {
    let o = options_of_files(&[
        ("source_data/zm/castle.gdt", vec![root("x", "bulletweapon", &[])]),
        ("source_data/mp/arena.gdt", vec![root("camo1", "weaponcamo", &[])]),
        ("source_data/wpn_t8/t8_spoon.gdt", vec![root("s", "bulletweapon", &[])]),
        ("source_data/weapons/wpn_ar_an94.gdt", vec![root("a", "bulletweapon", &[])]),
    ]);
    assert_eq!(option_lines(&filters::type_lines(&o, "cam", "")), [("weaponcamo".to_owned(), false)]);
    assert_eq!(option_lines(&filters::gdt_lines(&o, "cas", "")), [("castle".to_owned(), false)]);
    assert_eq!(option_lines(&filters::gdt_lines(&o, "wpn_", "")), [("wpn_ar_an94".to_owned(), false)]);
    assert_eq!(filters::gdt_lines(&o, "zm/", ""), [Line::Note("No GDT has 'zm/' in its name.".to_owned())]);
    assert_eq!(filters::gdt_lines(&o, "source_data", ""), [Line::Note("No GDT has 'source_data' in its name.".to_owned())]);
    assert_eq!(filters::gdt_lines(&o, ".gdt", ""), [Line::Note("No GDT has '.gdt' in its name.".to_owned())]);
    assert_eq!(filters::type_lines(&o, "zzz", ""), [Line::Note("No type has 'zzz' in its name.".to_owned())]);
    assert_eq!(filters::gdt_lines(&o, "zzz", ""), [Line::Note("No GDT has 'zzz' in its name.".to_owned())]);
}

#[test]
fn ap_brw_25_at_most_forty_gdts_show_with_a_line_saying_so() {
    let files: Vec<(String, Vec<String>)> = (0..45).map(|i| (format!("source_data/g{i:02}.gdt"), vec![root(&format!("a{i}"), "bulletweapon", &[])])).collect();
    let refs: Vec<(&str, Vec<String>)> = files.iter().map(|(n, b)| (n.as_str(), b.clone())).collect();
    let o = options_of_files(&refs);
    let lines = filters::gdt_lines(&o, "", "");
    assert_eq!(option_lines(&lines).len(), filters::GDT_LIMIT);
    assert_eq!(lines.last(), Some(&Line::Note("40 of 45 GDTs. Type more of a name to find the rest.".to_owned())));
}

#[test]
fn ap_brw_25_a_short_name_two_gdts_share_is_told_apart_by_its_path() {
    let o = options_of_files(&[
        ("source_data/zm/weapons.gdt", vec![root("x", "bulletweapon", &[])]),
        ("source_data/mp/weapons.gdt", vec![root("y", "bulletweapon", &[])]),
        ("source_data/my gdt.gdt", vec![root("z", "bulletweapon", &[])]),
    ]);
    let items: Vec<&str> = o.gdts.iter().map(|g| g.item.as_str()).collect();
    assert!(items.contains(&"source_data/zm/weapons.gdt"), "{items:?}");
    assert!(items.contains(&"source_data/mp/weapons.gdt"));
    assert!(items.contains(&"my gdt"));
    // Ticked, a name with a space goes into the box quoted, reads back as one GDT, and ticks its line.
    let text = filters::toggle_item("", "my gdt");
    assert_eq!(text, "\"my gdt\"");
    assert_eq!(filters::compose(&filters::Fields { gdts: text.clone(), ..Default::default() }, [true; 4]), "gdt:\"my gdt\"");
    assert!(option_lines(&filters::gdt_lines(&o, "", &text)).contains(&("my gdt".to_owned(), true)));
}

fn tree_of(s: &Setup) -> Tree<'_> {
    Tree { doc: &s.doc, hits: None, grouping: Grouping::Gdt, expanded: &s.expanded, folded: &s.folded, auto_limit: 2000, view: View::AS_0_4_4 }
}

#[test]
fn ap_brw_11_by_type_sorts_types_ordinally_and_assets_by_name_ignoring_case_with_the_gdt_as_suffix() {
    let s = Setup::new(&[
        (
            "source_data/zm/guns.gdt",
            vec![root("zeta", "bulletweapon", &[]), root("Alpha", "bulletweapon", &[]), root("mid", "bulletweapon", &[])],
        ),
        ("source_data/mp/camos.gdt", vec![root("spray", "weaponcamo", &[]), root("Zed", "Weird", &[])]),
    ])
    .open(&["T:bulletweapon", "T:weaponcamo", "T:Weird"]);
    let shape = s.shape(&s.build(Grouping::Type, None));
    assert_eq!(
        shape,
        [
            // Ordinal: a capital sorts before every lower-case letter.
            "v Weird (1)",
            "  Zed [camos]",
            "v bulletweapon (3)",
            "  Alpha [guns]",
            "  mid [guns]",
            "  zeta [guns]",
            "v weaponcamo (1)",
            "  spray [camos]",
        ]
    );
}

#[test]
fn ap_brw_08_the_loading_line_shows_only_once_the_delay_has_passed() {
    use super::super::loading_line;
    assert_eq!(loading_line(true, false), None, "a quick load never flashes it");
    assert_eq!(loading_line(true, true), Some("Loading GDTs…"));
    assert_eq!(loading_line(false, true), None, "loaded: the rows");
    assert_eq!(super::super::LOADING_DELAY, std::time::Duration::from_millis(150));
}

#[test]
fn ap_pal_05_every_type_family_the_glyphs_tell_apart_gets_an_icon_or_keeps_its_glyph_on_purpose() {
    use crate::explorer::{code_of, glyph_of, icon_of};
    use titanium::prelude::Icon;
    // One type of every family `glyph_of` gives its own glyph, with the unique icon T-027 assigns it.
    let families: [(&str, Option<Icon>); 13] = [
        ("BulletWeapon", Some(Icon::Weapon)),
        ("attachmentunique", Some(Icon::AttachmentUnique)),
        ("weaponcamo", Some(Icon::Camo)),
        ("XModel", Some(Icon::Model)),
        ("material", Some(Icon::Layers)),
        ("image", Some(Icon::Image)),
        ("xanim", Some(Icon::Anim)),
        ("fx", Some(Icon::Fx)),
        ("sound", Some(Icon::Sound)),
        ("character", Some(Icon::Character)),
        ("vehicle", Some(Icon::Vehicle)),
        ("zbarrier", Some(Icon::Barrier)),
        ("aitype", Some(Icon::AiType)),
    ];
    let glyphs: HashSet<&str> = families.iter().map(|(t, _)| glyph_of(t)).collect();
    assert_eq!(glyphs.len(), families.len(), "each family above has a glyph of its own");
    for (type_name, icon) in families {
        assert_eq!(icon_of(type_name), icon, "{type_name}");
    }
    // Every weapon class and model alias gets its own mark (geometric icon or 2-char outlier code).
    assert_eq!(icon_of("weapon"), Some(Icon::Weapon));
    assert_eq!(icon_of("projectileweapon"), Some(Icon::Projectile));
    assert_eq!(icon_of("grenadeweapon"), Some(Icon::Grenade));
    assert_eq!(icon_of("gasweapon"), Some(Icon::Gas));
    assert_eq!(icon_of("meleeweapon"), Some(Icon::Melee));
    assert_eq!(code_of("riotshieldweapon"), Some("RS"));
    assert_eq!(icon_of("xmodelalias"), Some(Icon::ModelAlias));
}
