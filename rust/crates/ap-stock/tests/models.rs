//! The types and models: kinds, names, the header's words, the targets, the status, the install hash.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod support;

use ap_stock::types::{self, bare_name, dxgi_format_name, kind_of_apex, kind_of_engine};
use ap_stock::{
    CancelToken, CloneTarget, StockClass, StockDb, StockDeps, StockDescription, StockEnv, StockExtractResult, StockHeader, StockOrigin,
    StockStatus, StockVerdict, hash_canonical,
};
use serde_json::json;
use support::{TempDb, catalogue};

fn db_of(db: TempDb) -> (tempfile::TempDir, StockDb) {
    let (dir, path) = db.finish();
    (dir, StockDb::new(path))
}

// ── Types ───────────────────────────────────────────────────────────────

#[test]
fn ap_lib_06_kinds_compare_the_engine_and_the_gdt_spellings() {
    assert_eq!(kind_of_engine("ATTACHMENT_UNIQUE"), "attachmentunique");
    assert_eq!(kind_of_engine("XANIMPARTS"), "xanim");
    assert_eq!(kind_of_engine("XMODEL"), "xmodel");
    assert_eq!(kind_of_apex("bulletweapon"), "weapon");
    assert_eq!(kind_of_apex("melee_weapon"), "weapon");
    assert_eq!(kind_of_apex("xanim"), "xanim");
    assert_eq!(types::display_type("WEAPON_CAMO"), "weaponcamo");
}

#[test]
fn ap_lib_06_a_stock_material_loses_its_techset_folder_in_a_gdt() {
    assert_eq!(bare_name("MATERIAL", "mc/global_invisible"), "global_invisible");
    assert_eq!(bare_name("material", "mcs/x/y"), "x/y", "only the first folder");
    assert_eq!(bare_name("MATERIAL", "/odd"), "/odd");
    assert_eq!(bare_name("XMODEL", "a/b"), "a/b");
}

#[test]
fn ap_lib_fix_bc5_typeless_is_bc5() {
    // 0.4.4's table listed 81 and 82 together as BC4; 82 is BC5_TYPELESS.
    assert_eq!(dxgi_format_name(82), "BC5");
    assert_eq!(dxgi_format_name(83), "BC5");
    assert_eq!(dxgi_format_name(84), "BC5");
    assert_eq!(dxgi_format_name(79), "BC4");
    assert_eq!(dxgi_format_name(80), "BC4");
    assert_eq!(dxgi_format_name(81), "BC4");
}

#[test]
fn ap_lib_10_dxgi_formats_are_named_as_the_shipped_image_has_them() {
    let named: Vec<String> = [70, 73, 76, 94, 99, 28, 61, 0, 1234].iter().map(|f| dxgi_format_name(*f)).collect();
    assert_eq!(named, ["BC1", "BC2", "BC3", "BC6H", "BC7", "RGBA8", "R8", "", "DXGI 1234"]);
}

#[test]
fn ap_lib_10_a_sentence_names_each_kind() {
    let nouns: Vec<&str> = ["xmodel", "xanim", "fx", "attachmentunique", "weapon"].iter().map(|k| types::noun(k)).collect();
    assert_eq!(nouns, ["model", "animation", "effect", "attachment", "weapon"]);
}

#[test]
fn ap_lib_12_manifest_file_names_replace_what_windows_refuses() {
    assert_eq!(types::manifest_file_name("a<b>c:d\"e/f\\g|h?i*j\tk"), "a_b_c_d_e_f_g_h_i_j_k");
    assert_eq!(types::manifest_file_name("fine_name-1.0"), "fine_name-1.0");
}

// ── The install hash ────────────────────────────────────────────────────

#[test]
fn ap_lib_02_the_install_hash_is_fnv1a_64_of_the_lowercased_path() {
    assert_eq!(hash_canonical(""), "cbf29ce484222325", "the FNV offset basis");
    assert_eq!(hash_canonical("a"), "af63dc4c8601ec8c", "the published FNV-1a 64 vector for `a`");
    assert_eq!(hash_canonical("I:/SteamLibrary/Game\\"), hash_canonical("i:\\steamlibrary\\game"), "case, slashes and a trailing backslash do not count");
    assert_eq!(hash_canonical("C:\\a").len(), 16);
}

#[test]
fn ap_lib_02_a_folder_that_does_not_exist_is_hashed_as_given_made_absolute() {
    let path = std::path::Path::new("Z:\\no\\such\\install\\");
    assert_eq!(ap_stock::canonical(path), "Z:\\no\\such\\install\\");
    assert_eq!(ap_stock::install_hash(path), hash_canonical("Z:\\no\\such\\install"));
}

#[test]
fn ap_lib_02_an_existing_folder_is_hashed_by_its_real_path_without_the_verbatim_prefix() {
    let dir = tempfile::tempdir().unwrap();
    let canonical = ap_stock::canonical(dir.path());
    assert!(!canonical.starts_with(r"\\?\"), "{canonical}");
    assert_eq!(canonical.to_lowercase(), std::fs::canonicalize(dir.path()).unwrap().to_string_lossy().trim_start_matches(r"\\?\").to_lowercase());
    let shouting = dir.path().to_string_lossy().to_uppercase();
    assert_eq!(ap_stock::install_hash(std::path::Path::new(&shouting)), ap_stock::install_hash(dir.path()), "case does not matter");
}

#[test]
fn ap_lib_02_the_environment_is_read_into_plain_values() {
    let env = StockEnv::from_system();
    assert_eq!(env.local_app_data.is_some(), std::env::var_os("LOCALAPPDATA").is_some());
}

// ── Deps, extract, describe ─────────────────────────────────────────────

#[test]
fn ap_lib_11_classes_read_by_their_helper_words_and_unknown_ones_are_missing() {
    let words = ["copy", "use_shipped", "rebuilt", "local", "embedded", "carried", "unsupported", "???"];
    let classes: Vec<StockClass> = words.iter().map(|w| StockClass::parse(Some(w))).collect();
    assert_eq!(
        classes,
        [
            StockClass::Copy,
            StockClass::UseShipped,
            StockClass::Rebuilt,
            StockClass::Local,
            StockClass::Embedded,
            StockClass::Carried,
            StockClass::Unsupported,
            StockClass::Missing
        ]
    );
    assert_eq!(StockClass::parse(None), StockClass::Missing);
}

#[test]
fn ap_lib_11_a_node_keeps_naming_refs_and_facts() {
    let deps = StockDeps::parse(&json!({
        "root": 0, "nodes": [
            { "id": 0, "type": "XMODEL", "name": "m", "class": "copy", "refs": [ { "id": 3, "how": "name", "via": "viewModel" }, { "id": 4, "how": "handle" } ],
              "naming": { "keep_allowed": true, "must_rename": true, "overrides_stock": false, "why": "y", "proposed": "p_m" },
              "facts": { "width": 4 }, "warnings": ["w"], "options": ["copy", "clear"], "zones": ["a", 7, "b"] },
            { "id": 1, "type": "IMAGE", "name": "i", "naming": 5 },
        ] })).unwrap();
    let node = &deps.nodes[0];
    assert_eq!(node.kind(), "xmodel");
    assert_eq!((node.refs[0].id, node.refs[0].how.as_str(), node.refs[0].via.as_deref()), (3, "name", Some("viewModel")));
    assert_eq!(node.refs[1].via, None);
    assert!(node.naming.as_ref().unwrap().must_rename);
    assert_eq!(node.naming.as_ref().unwrap().proposed, "p_m");
    assert_eq!(node.facts, Some(json!({ "width": 4 })));
    assert_eq!(node.zones, ["a", "b"], "a non-string among them is skipped");
    assert_eq!(node.options, ["copy", "clear"]);
    assert_eq!(deps.nodes[1].naming, None);
    assert_eq!(deps.nodes[1].facts, None);
    assert_eq!(deps.nodes[1].class, StockClass::Missing);
}

#[test]
fn ap_lib_03_an_answer_of_the_wrong_shape_is_refused_in_words_the_user_can_act_on() {
    for (answer, detail) in [
        (json!(null), "it is not an object"),
        (json!({ "root": 1 }), "it has no nodes"),
        (json!({ "nodes": [], "counts": { "copy": "many" } }), "a count is not a number"),
    ] {
        assert_eq!(
            StockDeps::parse(&answer).unwrap_err().to_string(),
            format!("The stock helper's answer to deps isn't one this Apex reads ({detail}). Check that stocklib.exe matches Apex.")
        );
    }
    assert!(StockExtractResult::parse(&json!(5)).is_err());
    assert!(StockDescription::parse(&json!([])).is_err());
}

#[test]
fn ap_lib_11_an_extract_answer_reads_files_renames_and_the_unresolved() {
    let r = StockExtractResult::parse(&json!({
        "root": "XMODEL x", "name": "x", "dry_run": false, "gdt": "g.gdt", "entries": [1, 2, 3],
        "files": [ { "path": "a.gdt", "kind": "gdt", "bytes": 12 } ],
        "renames": [ { "type": "IMAGE", "from": "i", "to": "m_i" } ],
        "zone": ["xmodel,x"], "unresolved": [ { "type": "FX", "name": "f", "why": "not here" } ], "manifest": "m.json",
    }))
    .unwrap();
    assert_eq!((r.entries, r.files[0].bytes, r.renames[0].to.as_str()), (3, 12, "m_i"));
    assert_eq!((r.unresolved[0].why.as_str(), r.manifest.as_deref()), ("not here", Some("m.json")));
}

#[test]
fn ap_lib_09_an_unsupported_asset_describes_with_a_note_and_no_fields() {
    let d = StockDescription::parse(&json!({ "type": "XANIMPARTS", "name": "a", "supported": false, "note": "no writer for animations", "gdf": null })).unwrap();
    assert!(!d.supported);
    assert_eq!(d.note.as_deref(), Some("no writer for animations"));
    assert!(d.fields.is_empty() && d.gdf.is_empty());
    assert!(StockDescription::parse(&json!({})).unwrap().supported, "supported unless it says false");
}

// ── Status ──────────────────────────────────────────────────────────────

#[test]
fn ap_lib_10_a_verdict_reads_as_one_line_with_its_fix() {
    let off = StockVerdict::off("Dragon is not installed. ", "Install Dragon.");
    assert_eq!(off.note(), "Dragon is not installed. Install Dragon.");
    assert_eq!(StockVerdict::off("Just this", "").note(), "Just this");
    let on = StockVerdict { ok: true, reason: "x".into(), fix: "y".into(), warnings: vec![] };
    assert_eq!(on.note(), "");
}

#[test]
fn ap_lib_10_the_status_answer_is_read_into_verdicts_and_components() {
    let status = StockStatus::parse_with(
        &json!({
            "install": "I:\\bo3", "assets": 464_294, "indexing": true,
            "stock_db": { "exists": true },
            "verdicts": {
                "browse": { "ok": true }, "clone": { "ok": true },
                "radiant": { "ok": false, "reason": "no plugin", "fix": "Install it" },
                "use_directly": { "ok": false, "reason": "Dragon is old", "fix": "Update Dragon", "warnings": ["w1"] },
            },
            "components": {
                "stocklib": { "version": "0.4.0", "protocol": 1 },
                "dragon": { "present": true, "version": "1.2", "path": "C:\\d.exe", "capabilities": ["stock-carry"] },
                "blackbird": { "source": "blackbird.json", "entry": { "version": "0.9" }, "settings_path": "C:\\bb.json" },
                "radiant_plugin": { "present": true, "path": "C:\\p.dll" },
                "others": [ { "id": "ultrasound", "version": "2", "path": "C:\\u" }, { "version": "no id" } ],
            },
        }),
        |path| path == "C:\\bb.json",
    );
    assert!(status.known && status.browse.ok && status.clone.ok);
    assert!(!status.use_directly.ok);
    assert_eq!(status.use_directly.note(), "Dragon is old Update Dragon.");
    assert_eq!(status.use_directly.warnings, ["w1"]);
    assert_eq!((status.install.as_str(), status.assets, status.indexing, status.index_exists), ("I:\\bo3", 464_294, true, true));
    assert_eq!((status.stocklib_version.as_str(), status.protocol), ("0.4.0", 1));
    assert!(status.dragon_present && status.radiant_plugin_present && status.blackbird_settings_found);
    assert_eq!(status.dragon_capabilities, ["stock-carry"]);
    assert_eq!((status.blackbird_source.as_str(), status.blackbird_version.as_str()), ("blackbird.json", "0.9"));
    assert_eq!(status.others.len(), 1, "an entry with no id is dropped");
    assert_eq!(status.others[0].id, "ultrasound");
}

#[test]
fn ap_lib_10_an_answer_with_no_verdicts_is_not_known() {
    assert!(!StockStatus::parse(&json!({ "db": "x", "exists": false })).known);
    assert!(!StockStatus::parse(&json!(null)).known);
    let none = StockStatus::unknown("why", "how");
    assert!(!none.known && !none.browse.ok && !none.clone.ok && !none.radiant.ok && !none.use_directly.ok);
    assert_eq!(none.use_directly.note(), "why how.");
}

// ── The header ──────────────────────────────────────────────────────────

fn origin(engine_type: &str, name: &str, zones: &[&str]) -> StockOrigin {
    StockOrigin::new(engine_type, name, zones.iter().map(|z| (*z).to_owned()).collect())
}

const KEEP_BANNER: &str = "You can use this model in your map without copying it. To change it, create a local copy. Your copy goes in one of your GDTs and takes precedence over the stock one.";

#[test]
fn ap_lib_10_an_asset_in_an_always_loaded_zone_can_be_used_without_copying() {
    let (_dir, db) = db_of(catalogue());
    let header = StockHeader::build(&origin("XMODEL", "p7_zm_zod_master_switch", &["zm_zod", "zm_levelcommon"]), Some(&db), false);
    assert_eq!(header.info, "Shipped in 2 zones · always loaded in zombies maps (zm_levelcommon)");
    assert_eq!(header.banner, KEEP_BANNER);
    assert!(header.always_loaded);
    assert_eq!((header.zone.as_str(), header.kind.as_str(), header.zone_file().as_str()), ("zm_zod", "xmodel", "zm_zod.ff"));
}

#[test]
fn ap_lib_10_an_asset_in_one_zone_a_map_does_not_load_needs_its_own_copy() {
    let (_dir, db) = db_of(catalogue());
    let header = StockHeader::build(&origin("XMODEL", "p7zmzodmasterswitch", &["zm_zod"]), Some(&db), false);
    assert_eq!(header.info, "Only shipped in zm_zod.ff");
    assert_eq!(
        header.banner,
        "This model ships only in zm_zod.ff, which maps don't load on their own, so a map that uses it needs its own copy. Create a local copy to put it in one of your GDTs."
    );
    assert!(!header.always_loaded);
}

#[test]
fn ap_lib_10_dragons_use_directly_verdict_offers_any_stock_asset_by_name() {
    let (_dir, db) = db_of(catalogue());
    let header = StockHeader::build(&origin("WEAPON", "zodgun", &["zm_zod"]), Some(&db), true);
    assert_eq!(
        header.banner,
        "Use this weapon in your map by name: Dragon takes it from the game's files when you build, with everything it needs. To change it, create a local copy. Your copy goes in one of your GDTs and takes precedence over the stock one."
    );
    assert!(header.always_loaded, "usable by name, so treated like an always-loaded one");
    assert_eq!(header.info, "Only shipped in zm_zod.ff");
}

#[test]
fn ap_lib_10_language_zones_are_not_counted_unless_they_are_all_there_is() {
    let (_dir, db) = db_of(catalogue());
    let both = StockHeader::build(&origin("XANIMPARTS", "pb_zod_switch_pull", &["zm_zod", "en_zm_zod", "EN_other"]), Some(&db), false);
    assert_eq!(both.info, "Only shipped in zm_zod.ff");
    assert!(both.banner.starts_with("This animation ships only in zm_zod.ff"));
    let only = StockHeader::build(&origin("XANIMPARTS", "pb", &["en_zm_zod"]), Some(&db), false);
    assert_eq!(only.info, "Only shipped in en_zm_zod.ff");
}

#[test]
fn ap_lib_10_core_zones_come_first_and_every_map_swallows_the_modes() {
    let (_dir, db) = db_of(catalogue());
    let header = StockHeader::build(&origin("MATERIAL", "mc/global_invisible", &["zm_levelcommon", "core_common", "zm_zod"]), Some(&db), false);
    assert_eq!(header.info, "Shipped in 3 zones · always loaded in every map (core_common, zm_levelcommon)");
}

#[test]
fn ap_lib_10_more_than_two_always_loaded_zones_show_a_count_and_modes_join_with_and() {
    let db = catalogue();
    db.zone("mp_common", None, true);
    db.zone("cp_common", None, true);
    let (_dir, db) = db_of(db);
    let header = StockHeader::build(&origin("WEAPON", "w", &["mp_common", "zm_levelcommon", "cp_common"]), Some(&db), false);
    assert_eq!(header.info, "Shipped in 3 zones · always loaded in campaign and multiplayer and zombies maps (cp_common, mp_common +1)");
}

#[test]
fn ap_lib_10_the_dependency_count_leaves_out_the_root_and_embedded_nodes() {
    let (_dir, db) = db_of(catalogue());
    let mut o = origin("XMODEL", "p7zmzodmasterswitch", &["zm_zod"]);
    let node = |id: i32, class: &str| json!({ "id": id, "type": "IMAGE", "name": format!("i{id}"), "class": class });
    o.deps = Some(StockDeps::parse(&json!({ "root": 0, "nodes": [node(0, "copy"), node(1, "copy"), node(2, "embedded")] })).unwrap());
    assert_eq!(StockHeader::build(&o, Some(&db), false).info, "Only shipped in zm_zod.ff · 1 dependency");
    o.deps = Some(StockDeps::parse(&json!({ "root": 0, "nodes": [node(0, "copy"), node(1, "copy"), node(2, "local")] })).unwrap());
    assert_eq!(StockHeader::build(&o, Some(&db), false).info, "Only shipped in zm_zod.ff · 2 dependencies");
    let many: Vec<_> = (0..1203).map(|i| node(i, "copy")).collect();
    o.deps = Some(StockDeps::parse(&json!({ "root": 0, "nodes": many })).unwrap());
    assert_eq!(StockHeader::build(&o, Some(&db), false).info, "Only shipped in zm_zod.ff · 1,202 dependencies");
}

#[test]
fn ap_lib_10_without_a_readable_index_no_zone_is_known_to_be_always_loaded() {
    let header = StockHeader::build(&origin("XMODEL", "x", &["zm_levelcommon"]), None, false);
    assert_eq!(header.info, "Only shipped in zm_levelcommon.ff");
    let dir = tempfile::tempdir().unwrap();
    let broken = dir.path().join("stock.db");
    std::fs::write(&broken, "x".repeat(4096)).unwrap();
    assert!(!StockHeader::build(&origin("XMODEL", "x", &["zm_levelcommon"]), Some(&StockDb::new(broken)), false).always_loaded);
}

// ── Targets ─────────────────────────────────────────────────────────────

fn make_dir(path: &std::path::Path) {
    std::fs::create_dir_all(path).unwrap();
}

#[test]
fn ap_lib_11_targets_are_usermaps_and_mods_with_a_zone_file_maps_first() {
    let root = tempfile::tempdir().unwrap();
    let r = root.path();
    for map in ["zm_beta", "zm_alpha", "zm_nozone"] {
        make_dir(&r.join("usermaps").join(map).join("zone_source"));
    }
    std::fs::write(r.join("usermaps").join("zm_beta").join("zone_source").join("zm_beta.zone"), "").unwrap();
    std::fs::write(r.join("usermaps").join("zm_alpha").join("zone_source").join("zm_alpha.zone"), "").unwrap();
    std::fs::write(r.join("usermaps").join("zm_nozone").join("zone_source").join("other.zone"), "").unwrap();
    for m in ["mod_b", "Mod_A", "mod_empty"] {
        make_dir(&r.join("mods").join(m).join("zone_source"));
    }
    std::fs::write(r.join("mods").join("mod_b").join("zone_source").join("any.zone"), "").unwrap();
    std::fs::write(r.join("mods").join("Mod_A").join("zone_source").join("zm_mod.zone"), "").unwrap();
    let targets = ap_stock::targets::enumerate(Some(r), None);
    let labels: Vec<String> = targets.iter().map(CloneTarget::label).collect();
    assert_eq!(labels, ["zm_alpha  ·  map", "zm_beta  ·  map", "Mod_A  ·  mod", "mod_b  ·  mod"]);
    assert_eq!(targets[2].argument, "mods/Mod_A");
    assert_eq!(targets[0].argument, "zm_alpha");
    assert_eq!(targets[3].key(), "mod:mod_b");
}

#[test]
fn ap_lib_11_the_target_used_last_time_is_offered_first() {
    let root = tempfile::tempdir().unwrap();
    make_dir(&root.path().join("usermaps").join("zm_a").join("zone_source"));
    std::fs::write(root.path().join("usermaps").join("zm_a").join("zone_source").join("zm_a.zone"), "").unwrap();
    make_dir(&root.path().join("mods").join("mod_z").join("zone_source"));
    std::fs::write(root.path().join("mods").join("mod_z").join("zone_source").join("z.zone"), "").unwrap();
    let targets = ap_stock::targets::enumerate(Some(root.path()), Some("MOD:MOD_Z"));
    assert_eq!(targets[0].name, "mod_z");
    assert!(ap_stock::targets::enumerate(None, None).is_empty());
    assert!(ap_stock::targets::enumerate(Some(&root.path().join("missing")), None).is_empty());
}

// ── A search is cancelled through the same token the helper calls use ───

#[test]
fn ap_lib_06_one_token_cancels_every_holder() {
    let token = CancelToken::new();
    let other = token.clone();
    assert!(!other.is_cancelled());
    token.cancel();
    assert!(other.is_cancelled());
    token.cancel();
}
