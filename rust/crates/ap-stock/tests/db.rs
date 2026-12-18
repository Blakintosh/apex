//! AP-LIB-02 (the schema check), AP-LIB-06 (the search the Explorer merges in), the shipped-name checks and the
//! sound filters, over a temp `stock.db`.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod support;

use std::time::{Duration, Instant};

use ap_stock::{CancelToken, DbError, StockDb, StockQuery, escape_like};
use support::{TempDb, catalogue};

fn words(text: &str) -> Vec<String> {
    text.split_whitespace().map(str::to_owned).collect()
}

fn search(db: &StockDb, text: &str, kinds: &[&str]) -> ap_stock::StockResult {
    let query = StockQuery::new(words(text), kinds.iter().map(|k| (*k).to_owned()).collect());
    db.search(&query, &CancelToken::new()).unwrap()
}

fn names(result: &ap_stock::StockResult) -> Vec<String> {
    result.items.iter().map(|h| h.name.clone()).collect()
}

fn open(db: TempDb) -> (tempfile::TempDir, StockDb) {
    let (dir, path) = db.finish();
    (dir, StockDb::new(path))
}

// ── AP-LIB-02: the schema ───────────────────────────────────────────────

#[test]
fn ap_lib_02_schema_one_is_usable() {
    let (_dir, db) = open(catalogue());
    assert_eq!(db.schema_problem(), None);
}

#[test]
fn ap_lib_02_a_missing_file_is_no_problem_just_not_built_yet() {
    let dir = tempfile::tempdir().unwrap();
    let db = StockDb::new(dir.path().join("stock.db"));
    assert!(!db.exists());
    assert_eq!(db.schema_problem(), None);
    assert_eq!(db.meta(), None);
}

#[test]
fn ap_lib_02_a_newer_schema_says_update_apex() {
    let db = catalogue();
    db.meta("schema_version", "2");
    let (_dir, db) = open(db);
    assert_eq!(
        db.schema_problem().as_deref(),
        Some("The stock index was made by a newer Stock Library (schema 2); this Apex reads schema 1. Update Apex to use it.")
    );
}

#[test]
fn ap_lib_02_an_older_schema_says_rebuild() {
    let db = catalogue();
    db.meta("schema_version", "0");
    let (_dir, db) = open(db);
    assert_eq!(
        db.schema_problem().as_deref(),
        Some("The stock index is from an older Stock Library (schema 0). Rebuild it from Components.")
    );
}

#[test]
fn ap_lib_02_a_schema_that_is_not_a_number_says_rebuild() {
    let db = catalogue();
    db.meta("schema_version", "one");
    let (_dir, db) = open(db);
    assert_eq!(db.schema_problem().as_deref(), Some("The stock index doesn't say which schema it has. Rebuild it from Components."));
}

#[test]
fn ap_lib_02_an_index_without_the_asset_table_can_not_be_read() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("stock.db");
    let conn = rusqlite::Connection::open(&path).unwrap();
    conn.execute_batch("CREATE TABLE meta(key TEXT PRIMARY KEY, value TEXT); INSERT INTO meta VALUES('schema_version','1');").unwrap();
    drop(conn);
    assert_eq!(
        StockDb::new(path).schema_problem().as_deref(),
        Some("The stock index can't be read (SQLite Error 1: 'no such table: asset'). Rebuild it from Components.")
    );
}

#[test]
fn ap_lib_02_a_file_that_is_not_a_database_can_not_be_read() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("stock.db");
    std::fs::write(&path, "this is not sqlite, it is only text that is long enough to look like a header page ".repeat(80)).unwrap();
    let problem = StockDb::new(path).schema_problem().unwrap();
    assert_eq!(problem, "The stock index can't be read (SQLite Error 26: 'file is not a database'). Rebuild it from Components.");
}

#[test]
fn ap_lib_02_a_locked_index_fails_after_the_two_second_wait_not_thirty() {
    let db = catalogue();
    db.lock_exclusively();
    let reader = StockDb::new(db.path.clone());
    let started = Instant::now();
    let problem = reader.schema_problem().unwrap();
    let waited = started.elapsed();
    assert!(problem.starts_with("The stock index can't be read (SQLite Error 5: 'database is locked')"), "{problem}");
    assert!(waited >= Duration::from_millis(1500) && waited < Duration::from_secs(10), "waited {waited:?}");
}

#[test]
fn ap_lib_02_meta_reads_the_rows_and_counts() {
    let (_dir, db) = open(catalogue());
    let meta = db.meta().unwrap();
    assert_eq!(meta.install_path, "C:\\bo3");
    assert_eq!(meta.built_at, 1_791_724_285);
    assert_eq!(meta.zones, 4);
    assert_eq!(meta.assets, 9);
    assert_eq!(meta.reader_version, "walk4+test");
}

// ── AP-LIB-06: search ───────────────────────────────────────────────────

#[test]
fn ap_lib_06_xmodelmesh_is_hidden_from_every_search_and_the_count() {
    let (_dir, db) = open(catalogue());
    let result = search(&db, "lod0", &[]);
    assert!(result.items.is_empty());
    assert_eq!(result.total, 0);
    assert_eq!(db.asset_count().unwrap(), 8, "nine rows, one of them a hidden mesh");
}

#[test]
fn ap_lib_06_underscore_and_percent_are_name_characters_not_wildcards() {
    let (_dir, db) = open(catalogue());
    // as a wildcard `p7_mzod` would match `p7zmzodmasterswitch` (any one character between `7` and `m`)
    assert!(search(&db, "p7_mzod", &[]).items.is_empty());
    let result = search(&db, "p7zmzod", &[]);
    assert_eq!(names(&result), ["p7zmzodmasterswitch"]);
    assert_eq!(escape_like("a_b%c\\d"), "a\\_b\\%c\\\\d");
}

#[test]
fn ap_lib_06_every_word_must_be_in_the_name() {
    let (_dir, db) = open(catalogue());
    assert_eq!(names(&search(&db, "standard upgraded", &[])), ["ar_standard_upgraded_zm"]);
    assert!(search(&db, "standard nothing", &[]).items.is_empty());
}

#[test]
fn ap_lib_06_ranking_is_exact_then_prefix_then_shorter_then_by_name() {
    let db = TempDb::new();
    db.zone("z", None, false);
    for name in ["xx_bow", "bow_long_name", "bow", "bow_b", "bow_a", "a_bow_a"] {
        db.asset("FX", name, &[("z", false)]);
    }
    let (_dir, db) = open(db);
    assert_eq!(names(&search(&db, "bow", &[])), ["bow", "bow_a", "bow_b", "bow_long_name", "xx_bow", "a_bow_a"]);
}

#[test]
fn ap_lib_06_ranking_ignores_case_in_the_exact_and_prefix_tests() {
    let db = TempDb::new();
    db.zone("z", None, false);
    for name in ["Bow_Two", "BOW", "x_bow"] {
        db.asset("FX", name, &[("z", false)]);
    }
    let (_dir, db) = open(db);
    assert_eq!(names(&search(&db, "bow", &[])), ["BOW", "Bow_Two", "x_bow"]);
}

#[test]
fn ap_lib_06_pages_of_two_hundred_and_the_total_counts_all_of_them() {
    let db = TempDb::new();
    db.zone("z", None, false);
    for i in 0..450 {
        db.asset("FX", &format!("fx_{i:03}"), &[("z", false)]);
    }
    let (_dir, db) = open(db);
    let first = search(&db, "fx_", &[]);
    assert_eq!((first.items.len(), first.total), (200, 450));
    assert_eq!(first.items[0].name, "fx_000");
    let mut second = StockQuery::new(words("fx_"), vec![]);
    second.offset = 200;
    let page = db.search(&second, &CancelToken::new()).unwrap();
    assert_eq!(page.items.len(), 200);
    assert_eq!(page.items[0].name, "fx_200");
    second.offset = 400;
    assert_eq!(db.search(&second, &CancelToken::new()).unwrap().items.len(), 50);
    second.limit = 0;
    let none = db.search(&second, &CancelToken::new()).unwrap();
    assert!(none.items.is_empty());
    assert_eq!(none.total, 450);
}

#[test]
fn ap_lib_06_kind_counts_are_over_the_words_alone_whatever_kind_is_picked() {
    let (_dir, db) = open(catalogue());
    let all = search(&db, "zod", &[]);
    let weapons = search(&db, "zod", &["xmodel"]);
    assert_eq!(all.kind_counts, weapons.kind_counts);
    assert_eq!(all.kind_counts.get("xmodel"), Some(&2));
    assert_eq!(all.kind_counts.get("material"), Some(&1));
    assert_eq!(all.kind_counts.get("xanim"), Some(&1), "XANIMPARTS counts as xanim");
    assert_eq!(all.total, 4);
    assert_eq!(weapons.total, 2);
    assert!(weapons.items.iter().all(|h| h.kind() == "xmodel"));
}

#[test]
fn ap_lib_06_a_kind_the_index_lacks_finds_nothing_but_still_counts_the_facets() {
    let (_dir, db) = open(catalogue());
    let result = search(&db, "zod", &["sound"]);
    assert!(result.items.is_empty());
    assert_eq!(result.total, 0);
    assert!(!result.kind_counts.is_empty());
}

#[test]
fn ap_lib_06_a_weapon_deffile_kind_matches_every_weapon_engine_type() {
    let (_dir, db) = open(catalogue());
    assert_eq!(names(&search(&db, "ar_standard", &["weapon"])), ["ar_standard_zm", "ar_standard_upgraded_zm"]);
    assert_eq!(ap_stock::types::kind_of_apex("bulletweapon"), "weapon");
}

#[test]
fn ap_lib_06_zones_list_own_definitions_first_then_nested_then_language_zones() {
    let (_dir, db) = open(catalogue());
    let switch = &search(&db, "p7_zm_zod_master_switch", &[]).items[0];
    assert_eq!(switch.zones, ["zm_zod", "zm_levelcommon"], "zm_zod defines it itself, zm_levelcommon only holds it nested");
    assert_eq!(switch.zone(), "zm_zod");
    let anim = &search(&db, "pb_zod", &[]).items[0];
    assert_eq!(anim.zones, ["zm_zod", "en_zm_zod"], "a language zone sorts last");
    assert_eq!(db.zones_of("XMODEL", "p7_zm_zod_master_switch").unwrap(), ["zm_zod", "zm_levelcommon"]);
    assert!(db.zones_of("XMODEL", "nothing").unwrap().is_empty());
}

#[test]
fn ap_lib_06_a_cancelled_token_ends_the_search_before_it_starts() {
    let (_dir, db) = open(catalogue());
    let token = CancelToken::new();
    token.cancel();
    assert_eq!(db.search(&StockQuery::new(words("zod"), vec![]), &token), Err(DbError::Cancelled));
}

#[test]
fn ap_lib_06_the_query_key_names_words_and_kinds_not_the_page() {
    let mut a = StockQuery::new(words("zod switch"), vec!["xmodel".into(), "fx".into()]);
    let b = a.clone();
    a.offset = 200;
    assert_eq!(a.key(), "zod switch|xmodel,fx");
    assert_eq!(a.key(), b.key());
}

// ── AP-LIB-06: a local asset hides its stock twin ───────────────────────

#[test]
fn ap_lib_06_names_of_kind_finds_the_stock_twins_ignoring_case_and_techset_folder() {
    let (_dir, db) = open(catalogue());
    let found = db.names_of_kind("material", &["Global_Invisible".to_owned(), "mine".to_owned()]).unwrap();
    assert_eq!(found.into_iter().collect::<Vec<_>>(), ["global_invisible"]);
    let weapons = db.names_of_kind("weapon", &["AR_STANDARD_ZM".to_owned()]).unwrap();
    assert!(weapons.contains("ar_standard_zm"));
    assert!(db.names_of_kind("nokind", &["x".to_owned()]).unwrap().is_empty());
}

#[test]
fn ap_lib_fix_every_local_name_is_checked() {
    // 0.4.4 looked at the first 300 local assets shown; a local asset further down never hid its stock twin, so the
    // stock row was listed beside it. The twin here is the 450th of 500.
    let db = TempDb::new();
    db.zone("z", None, false);
    db.asset("WEAPON", "twin_weapon", &[("z", false)]);
    db.asset("WEAPON", "other_weapon", &[("z", false)]);
    let (_dir, db) = open(db);
    let mut locals: Vec<(String, String)> = (0..500).map(|i| ("weapon".to_owned(), format!("local_{i:03}"))).collect();
    locals[449] = ("weapon".to_owned(), "TWIN_WEAPON".to_owned());
    let state = db.search_with_locals(&StockQuery::new(words("weapon"), vec![]), &locals, &[], &CancelToken::new()).unwrap();
    assert!(state.overrides.contains("weapon", "twin_weapon"), "the 450th local asset hides its stock twin");
    assert!(!state.overrides.contains("weapon", "other_weapon"));
    assert_eq!(state.overrides.len(), 1);
    assert_eq!(state.asset_count, 2);
    assert_eq!(state.result.items.len(), 2);
}

#[test]
fn ap_lib_06_a_search_narrowed_by_type_tokens_counts_only_those_kinds() {
    let (_dir, db) = open(catalogue());
    let state = db
        .search_with_locals(&StockQuery::new(words("zod"), vec![]), &[], &["xmodel".to_owned()], &CancelToken::new())
        .unwrap();
    assert_eq!(state.result.kind_counts.keys().collect::<Vec<_>>(), ["xmodel"]);
    assert_eq!(state.key, "zod|");
    assert_eq!(state.limit, 200);
}

#[test]
fn ap_lib_06_an_index_that_can_not_be_read_answers_with_no_stock_rows() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("stock.db");
    std::fs::write(&path, "x".repeat(4096)).unwrap();
    let db = StockDb::new(path);
    let state = db.search_with_locals(&StockQuery::new(words("a"), vec![]), &[], &[], &CancelToken::new()).unwrap();
    assert!(state.result.items.is_empty());
    assert_eq!((state.result.total, state.asset_count), (0, 0));
}

// ── Shipped-name checks, find, filters ──────────────────────────────────

#[test]
fn ap_lib_06_ships_means_defined_in_a_zone_every_map_loads() {
    let (_dir, db) = open(catalogue());
    assert!(db.ships("bulletweapon", "ar_standard_zm"), "zm_levelcommon has an asset list");
    assert!(db.ships("material", "global_invisible"), "found under its mc/ techset folder");
    assert!(!db.ships("xmodel", "p7zmzodmasterswitch"), "only zm_zod defines it, which no map loads on its own");
    assert!(!db.ships("weapon", ""));
    assert!(!db.ships("sound", "ar_standard_zm"), "no such kind in the index");
}

#[test]
fn ap_lib_06_find_takes_the_first_kind_that_has_the_name() {
    let (_dir, db) = open(catalogue());
    let hit = db.find("material", "global_invisible", &[]).unwrap().unwrap();
    assert_eq!((hit.engine_type.as_str(), hit.name.as_str()), ("MATERIAL", "mc/global_invisible"));
    assert_eq!(hit.zones, ["core_common"]);
    let any = db.find("", "ar_standard_zm", &["xmodel".to_owned(), "weapon".to_owned()]).unwrap().unwrap();
    assert_eq!(any.engine_type, "WEAPON");
    assert!(db.find("xmodel", "ar_standard_zm", &[]).unwrap().is_none());
    assert!(db.find("xmodel", "", &[]).unwrap().is_none());
}

#[test]
fn ap_lib_10_always_loaded_zones_are_those_with_an_asset_list_and_no_language() {
    let (_dir, db) = open(catalogue());
    let loaded = db.always_loaded_zones().unwrap();
    assert!(loaded.contains("ZM_LevelCommon") && loaded.contains("core_common"));
    assert!(!loaded.contains("zm_zod") && !loaded.contains("en_zm_zod"));
    assert_eq!(loaded.len(), 2);
}

#[test]
fn ap_snd_15_sound_filters_list_zones_and_languages_and_are_empty_without_the_tables() {
    let db = catalogue();
    db.sound("zm_zod", "all", "wpn_a");
    db.sound("zm_levelcommon", "en", "wpn_b");
    db.sound("zm_zod", "all", "wpn_c");
    let (_dir, db) = open(db);
    let (zones, langs) = db.sound_filters();
    assert_eq!(zones, ["zm_levelcommon", "zm_zod"]);
    assert_eq!(langs, ["all", "en"]);

    let plain = tempfile::tempdir().unwrap();
    let path = plain.path().join("stock.db");
    rusqlite::Connection::open(&path).unwrap().execute_batch("CREATE TABLE meta(key TEXT, value TEXT);").unwrap();
    let (zones, langs) = StockDb::new(path).sound_filters();
    assert!(zones.is_empty() && langs.is_empty());
}
