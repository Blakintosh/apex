//! AP-LIB-01..04, 12: the library's lookup, its state machine, the background refresh, the requests it builds, the
//! status, and the preview caches, over a fake helper and a temp `stock.db`.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod support;

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use ap_stock::{
    CancelToken, DepsRequest, HelperSettings, StockBackend, StockClass, StockEnv, StockError, StockEvent, StockExtractRequest,
    StockLibrary, StockProgress, StockSoundQuery, StockState,
};
use serde_json::{Value, json};
use support::{FakeHelper, PATIENCE, TempDb, catalogue, eventually, path_str, wait_a_little};
use tempfile::TempDir;

fn settings() -> HelperSettings {
    HelperSettings { ready_timeout: Duration::from_secs(10), shutdown_grace: Duration::from_millis(300), max_line: 1024 * 1024 }
}

struct Rig {
    fake: FakeHelper,
    _bo3: TempDir,
    bo3: PathBuf,
    db_dir: TempDir,
    db_path: PathBuf,
    lib: StockLibrary,
}

/// A library over a fake helper (`script`) and, when `with_db`, the catalogue index; the db's folder is a temp one.
fn rig(script: &Value, with_db: bool) -> Rig {
    let fake = FakeHelper::new(script);
    let bo3_dir = tempfile::tempdir().unwrap();
    let bo3 = bo3_dir.path().to_path_buf();
    let (db_dir, db_path) = if with_db {
        catalogue().finish()
    } else {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("stock.db");
        (dir, path)
    };
    let lib = StockLibrary::open_with(Some(&bo3), Some(&path_str(&fake.exe)), Some(&db_path), &StockEnv::default(), settings());
    Rig { fake, _bo3: bo3_dir, bo3, db_dir, db_path, lib }
}

fn deps_answer() -> Value {
    json!({
        "root": 0, "resolves_by_name": false, "prefix": "zm_repl_",
        "target": { "name": "zm_repl", "mode": "zm" },
        "counts": { "copy": 1, "embedded": 1 },
        "renames": [ { "type": "WEAPON", "from": "a", "to": "zm_repl_a" } ],
        "nodes": [
            { "id": 0, "type": "XMODEL", "name": "p7_x", "class": "copy", "reason": "the asset being cloned", "zone": "zm_zod",
              "zones": ["zm_zod"], "naming": { "keep_allowed": true, "must_rename": false, "overrides_stock": false, "why": "w", "proposed": "p7_x" },
              "facts": { "lods": ["a"] }, "refs": [ { "id": 1, "how": "handle", "via": null } ] },
            { "id": 1, "type": "IMAGE", "name": "i", "class": "embedded" },
        ],
    })
}

// ── AP-LIB-01: finding the helper ───────────────────────────────────────

fn touch(path: &Path) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, "exe").unwrap();
}

#[test]
fn ap_lib_01_the_settings_path_wins_then_the_environment_then_the_install() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("bo3");
    let settings_exe = dir.path().join("settings").join("stocklib.exe");
    let env_exe = dir.path().join("env").join("stocklib.exe");
    let default_exe = root.join("bin").join("stocklib").join("stocklib.exe");
    for exe in [&settings_exe, &env_exe, &default_exe] {
        touch(exe);
    }
    let env = StockEnv { stocklib_path: Some(path_str(&env_exe)), ..StockEnv::default() };
    let locate = |configured: Option<&str>, env: &StockEnv| StockLibrary::locate(Some(&root), configured, env);
    assert_eq!(locate(Some(&path_str(&settings_exe)), &env), Some(settings_exe.clone()));
    assert_eq!(locate(None, &env), Some(env_exe.clone()));
    assert_eq!(locate(None, &StockEnv::default()), Some(default_exe.clone()));
    assert_eq!(StockLibrary::locate(None, None, &StockEnv::default()), None, "no install, nothing set");
}

#[test]
fn ap_lib_01_a_folder_means_the_stocklib_exe_inside_it() {
    let dir = tempfile::tempdir().unwrap();
    touch(&dir.path().join("tools").join("stocklib.exe"));
    let env = StockEnv { stocklib_path: Some(path_str(&dir.path().join("tools"))), ..StockEnv::default() };
    assert_eq!(StockLibrary::locate(None, None, &env), Some(dir.path().join("tools").join("stocklib.exe")));
    assert_eq!(
        StockLibrary::locate(None, Some(&path_str(&dir.path().join("tools"))), &StockEnv::default()),
        Some(dir.path().join("tools").join("stocklib.exe"))
    );
}

#[test]
fn ap_lib_01_quotes_and_spaces_around_the_path_are_trimmed() {
    let dir = tempfile::tempdir().unwrap();
    let exe = dir.path().join("stocklib.exe");
    touch(&exe);
    let quoted = format!("  \"{}\"  ", exe.display());
    assert_eq!(StockLibrary::locate(None, Some(&quoted), &StockEnv::default()), Some(exe));
    assert_eq!(StockLibrary::locate(None, Some("   "), &StockEnv::default()), None);
}

#[test]
fn ap_lib_01_a_path_that_does_not_exist_falls_through_to_the_next() {
    let dir = tempfile::tempdir().unwrap();
    let default_exe = dir.path().join("bin").join("stocklib").join("stocklib.exe");
    touch(&default_exe);
    let env = StockEnv { stocklib_path: Some("Z:\\nowhere\\stocklib.exe".to_owned()), ..StockEnv::default() };
    assert_eq!(StockLibrary::locate(Some(dir.path()), Some("Y:\\also\\missing.exe"), &env), Some(default_exe));
}

// ── AP-LIB-02 / AP-LIB-04: the state the library starts in ───────────────

#[test]
fn ap_lib_04_no_install_and_no_index_is_unavailable() {
    let lib = StockLibrary::none();
    assert_eq!(lib.state(), StockState::Unavailable);
    assert!(!lib.can_search() && !lib.can_ask());
    assert_eq!(lib.install(), None);
}

#[test]
fn ap_lib_04_an_install_without_the_helper_or_an_index_needs_the_helper() {
    let bo3 = tempfile::tempdir().unwrap();
    let lib = StockLibrary::open(Some(bo3.path()), None, Some(&bo3.path().join("stock.db")), &StockEnv::default());
    assert_eq!(lib.state(), StockState::HelperMissing);
    assert_eq!(lib.problem(), "");
    assert!(!lib.can_ask());
}

#[test]
fn ap_lib_04_the_helper_without_an_index_needs_one_and_does_not_start_it_unasked() {
    let r = rig(&json!({}), false);
    assert_eq!(r.lib.state(), StockState::NeedsIndex);
    r.lib.start_refresh(false);
    assert_eq!(r.lib.state(), StockState::NeedsIndex);
    assert!(!r.lib.is_refreshing());
    assert!(r.fake.requests().is_empty(), "building an index reads every fastfile: only when the user asks");
    assert!(r.lib.helper().is_none(), "not even the helper is started");
}

#[test]
fn ap_lib_04_an_index_makes_the_library_ready_without_a_helper() {
    let bo3 = tempfile::tempdir().unwrap();
    let (_dir, path) = catalogue().finish();
    let lib = StockLibrary::open(Some(bo3.path()), None, Some(&path), &StockEnv::default());
    assert_eq!(lib.state(), StockState::Ready);
    assert!(lib.can_search());
    assert!(lib.db().is_some());
}

#[test]
fn ap_lib_02_an_index_with_another_schema_is_not_used_and_says_why() {
    let db = catalogue();
    db.meta("schema_version", "2");
    let (_dir, path) = db.finish();
    let bo3 = tempfile::tempdir().unwrap();
    let lib = StockLibrary::open(Some(bo3.path()), None, Some(&path), &StockEnv::default());
    assert_eq!(lib.state(), StockState::Failed, "no helper to rebuild it with");
    assert!(lib.problem().starts_with("The stock index was made by a newer Stock Library (schema 2)"));
    assert!(!lib.can_search() && lib.db().is_none());

    let r = rig(&json!({}), false);
    let again = StockLibrary::open_with(Some(&r.bo3), Some(&path_str(&r.fake.exe)), Some(&path), &StockEnv::default(), settings());
    assert_eq!(again.state(), StockState::NeedsIndex, "with a helper, an index can be built");
    assert!(again.problem().contains("newer Stock Library"));
}

#[test]
fn ap_lib_02_the_default_database_is_under_the_install_hash() {
    let env = StockEnv { local_app_data: Some(PathBuf::from("C:\\Users\\x\\AppData\\Local")), ..StockEnv::default() };
    // A test build is a dev build: its default stock folder is Apex-dev's, never the shared BO3ModTools one.
    assert_eq!(env.default_stock_root(true), Some(PathBuf::from("C:\\Users\\x\\AppData\\Local\\Apex-dev\\stock")));
    let dev = env.default_db_path("C:\\Games\\BO3").unwrap();
    assert_eq!(dev.parent().unwrap().parent().unwrap(), env.default_stock_root(true).unwrap());
    let path = env.default_stock_root(false).unwrap().join(ap_stock::hash_canonical("C:\\Games\\BO3")).join("stock.db");
    assert_eq!(
        path,
        PathBuf::from(format!("C:\\Users\\x\\AppData\\Local\\BO3ModTools\\stock\\{}\\stock.db", ap_stock::hash_canonical("C:\\Games\\BO3")))
    );
    let over = StockEnv { stock_dir: Some(PathBuf::from("D:\\stock")), ..env };
    assert_eq!(over.default_db_path("C:\\Games\\BO3").unwrap().parent().unwrap().parent().unwrap(), Path::new("D:\\stock"));
    assert_eq!(StockEnv::default().default_db_path("C:\\x"), None);
}

// ── AP-LIB-04: the refresh ──────────────────────────────────────────────

#[test]
fn ap_lib_04_a_first_index_on_request_ends_ready_when_the_helper_has_made_the_database() {
    let r = rig(
        &json!({ "methods": { "index": {
            "events": [ { "event": "zone", "bytes_done": 50, "bytes_total": 100 } ], "event_delay_ms": 400, "delay_ms": 600, "result": {} } } }),
        false,
    );
    r.lib.start_refresh(true);
    assert!(r.lib.is_refreshing());
    eventually("the first index to be under way", || r.lib.state() == StockState::Indexing);
    assert_eq!(r.lib.progress(), "Indexing stock assets…");
    // the helper writes the index while it runs
    let table = TempDb::at(tempfile::tempdir().unwrap(), r.db_path.clone());
    table.zone("z", None, true);
    table.asset("WEAPON", "ar_new", &[("z", false)]);
    let (_keep, _) = table.finish();
    assert!(r.lib.wait_idle(PATIENCE));
    assert_eq!(r.lib.state(), StockState::Ready);
    assert_eq!(r.lib.progress(), "");
    assert_eq!(r.lib.problem(), "");
    assert!(r.lib.can_search());
    assert_eq!(r.fake.requests_of("index").len(), 1);
}

/// The progress lines a refresh shows, in order, until it ends.
fn watch_progress(lib: &StockLibrary) -> Vec<String> {
    let mut seen: Vec<String> = Vec::new();
    while lib.is_refreshing() {
        let now = lib.progress();
        if !now.is_empty() && seen.last() != Some(&now) {
            seen.push(now);
        }
        wait_a_little();
    }
    seen
}

fn zone_events(percents: &[i64]) -> Vec<Value> {
    percents.iter().map(|p| json!({ "event": "zone", "bytes_done": p, "bytes_total": 100 })).collect()
}

#[test]
fn ap_lib_04_progress_reads_refreshing_with_a_percent_for_an_existing_index() {
    let r = rig(&json!({ "methods": { "index": { "events": zone_events(&[10, 50, 90]), "event_delay_ms": 320, "result": {} } } }), true);
    r.lib.start_refresh(false);
    let seen = watch_progress(&r.lib);
    assert!(seen.contains(&"Refreshing stock assets… 50%".to_owned()), "{seen:?}");
    assert!(seen.contains(&"Refreshing stock assets… 90%".to_owned()), "{seen:?}");
    assert!(seen.iter().all(|line| !line.starts_with("Indexing")));
    assert_eq!(r.lib.progress_fraction(), 0.0, "and it is cleared when the refresh ends");
}

#[test]
fn ap_lib_04_a_burst_of_progress_events_is_reported_at_most_once_per_250_ms() {
    let burst: Vec<i64> = (1..=40).collect();
    let r = rig(&json!({ "methods": { "index": { "events": zone_events(&burst), "result": {} } } }), true);
    r.lib.start_refresh(false);
    let seen = watch_progress(&r.lib);
    assert!(seen.len() <= 1, "forty events in a few milliseconds reached the display {} times: {seen:?}", seen.len());
}

#[test]
fn ap_lib_04_a_first_index_shows_indexing_with_a_percent() {
    let r = rig(&json!({ "methods": { "index": { "events": zone_events(&[10, 60]), "event_delay_ms": 320, "result": {} } } }), false);
    r.lib.start_refresh(true);
    let seen = watch_progress(&r.lib);
    assert!(seen.contains(&"Indexing stock assets… 60%".to_owned()), "{seen:?}");
}

#[test]
fn ap_lib_04_a_refresh_with_an_index_runs_at_startup_and_the_old_index_answers_meanwhile() {
    let r = rig(&json!({ "methods": { "index": { "delay_ms": 700, "result": {} } } }), true);
    let before = r.lib.db().unwrap();
    r.lib.start_refresh(false);
    assert!(r.lib.is_refreshing());
    assert_eq!(r.lib.state(), StockState::Ready, "a refresh is not a first index");
    assert!(r.lib.can_search());
    assert!(before.search(&ap_stock::StockQuery::new(vec!["zod".into()], vec![]), &CancelToken::new()).is_ok());
    assert!(r.lib.wait_idle(PATIENCE));
    assert_eq!(r.lib.state(), StockState::Ready);
    let after = r.lib.db().unwrap();
    assert!(!Arc::ptr_eq(&before, &after), "a refreshed index is a new reader, which forgets what the old one cached");
}

#[test]
fn ap_lib_04_two_refreshes_at_once_are_one() {
    let r = rig(&json!({ "methods": { "index": { "delay_ms": 600, "result": {} } } }), true);
    r.lib.start_refresh(false);
    r.lib.start_refresh(true);
    r.lib.start_refresh(false);
    assert!(r.lib.wait_idle(PATIENCE));
    assert_eq!(r.fake.requests_of("index").len(), 1);
}

#[test]
fn ap_lib_04_a_failed_refresh_keeps_the_index_and_says_why() {
    let r = rig(&json!({ "methods": { "index": { "error": { "message": "another index is running" } } } }), true);
    r.lib.start_refresh(false);
    assert!(r.lib.wait_idle(PATIENCE));
    assert_eq!(r.lib.state(), StockState::Ready, "the old index still answers");
    assert_eq!(r.lib.problem(), "another index is running");
}

#[test]
fn ap_lib_04_a_failed_first_index_is_failed_with_the_reason() {
    let r = rig(&json!({ "methods": { "index": { "error": { "message": "not enough memory" } } } }), false);
    r.lib.start_refresh(true);
    assert!(r.lib.wait_idle(PATIENCE));
    assert_eq!(r.lib.state(), StockState::Failed);
    assert_eq!(r.lib.problem(), "not enough memory");
}

#[test]
fn ap_lib_04_cancelling_the_index_tells_the_helper_and_is_not_a_problem() {
    let r = rig(&json!({ "methods": { "index": { "delay_ms": 3000, "result": {} } } }), false);
    r.lib.start_refresh(true);
    r.fake.wait_for_request("index");
    r.lib.cancel_index();
    assert!(r.lib.wait_idle(PATIENCE));
    assert_eq!(r.lib.problem(), "");
    assert_eq!(r.lib.state(), StockState::NeedsIndex, "back to asking for the index, nothing failed");
    r.fake.wait_for_request("cancel");
}

#[test]
fn ap_lib_04_changed_fires_when_the_state_moves() {
    let r = rig(&json!({ "methods": { "index": { "result": {} }, "status": { "result": {} } } }), true);
    let count = Arc::new(AtomicUsize::new(0));
    let counter = Arc::clone(&count);
    let id = r.lib.subscribe(move |event| {
        if event == StockEvent::Changed {
            counter.fetch_add(1, Ordering::SeqCst);
        }
    });
    r.lib.start_refresh(false);
    assert!(r.lib.wait_idle(PATIENCE));
    eventually("changes to be announced", || count.load(Ordering::SeqCst) >= 2);
    let seen = count.load(Ordering::SeqCst);
    r.lib.unsubscribe(id);
    r.lib.use_helper(None);
    assert_eq!(count.load(Ordering::SeqCst), seen, "an unsubscribed listener hears nothing more");
}

#[test]
fn ap_lib_04_a_finished_refresh_asks_for_the_status_again() {
    let r = rig(&json!({ "methods": { "index": { "result": {} }, "status": { "result": { "verdicts": { "use_directly": { "ok": true } } } } } }), true);
    r.lib.start_refresh(false);
    assert!(r.lib.wait_idle(PATIENCE));
    eventually("the status to land", || r.lib.status().use_directly.ok);
}

#[test]
fn ap_lib_04_pointing_at_another_helper_rereads_where_things_stand() {
    let r = rig(&json!({}), false);
    let other = FakeHelper::new(&json!({}));
    r.lib.use_helper(Some("Z:\\missing\\stocklib.exe"));
    assert_eq!(r.lib.state(), StockState::HelperMissing);
    assert_eq!(r.lib.exe_path(), None);
    r.lib.use_helper(Some(&path_str(&other.exe)));
    assert_eq!(r.lib.state(), StockState::NeedsIndex);
    assert_eq!(r.lib.exe_path(), Some(other.exe.clone()));
    assert!(other.requests().is_empty(), "no index unasked");
}

// ── AP-LIB-03: the requests ─────────────────────────────────────────────

#[test]
fn ap_lib_03_deps_builds_the_helpers_request_and_reads_the_closure() {
    let r = rig(&json!({ "methods": { "deps": { "result": deps_answer() } } }), true);
    let request = DepsRequest {
        asset_type: "xmodel".into(),
        name: "p7_x".into(),
        map: "zm_repl".into(),
        zone: Some("zm_zod".into()),
        prefix: Some(String::new()),
        rename_all: true,
        carry: true,
    };
    let deps = r.lib.deps(&request, &CancelToken::new()).unwrap();
    assert_eq!(
        r.fake.requests_of("deps")[0]["params"],
        json!({ "type": "xmodel", "name": "p7_x", "map": "zm_repl", "zone": "zm_zod", "rename_all": true, "carry": true }),
        "an empty prefix is left out"
    );
    assert_eq!(deps.root_node().unwrap().name, "p7_x");
    assert_eq!(deps.count(StockClass::Embedded), 1);
    assert_eq!(deps.target_name, "zm_repl");
    assert_eq!(deps.renames[0].to, "zm_repl_a");
    assert_eq!(deps.counts["copy"], 1);
}

#[test]
fn ap_lib_03_a_reply_missing_a_field_fails_the_request_visibly() {
    let r = rig(&json!({ "methods": { "deps": { "result": { "root": 0 } }, "undo": { "result": null } } }), true);
    let cancel = CancelToken::new();
    let request = DepsRequest { asset_type: "xmodel".into(), name: "x".into(), map: "m".into(), ..DepsRequest::default() };
    let error = r.lib.deps(&request, &cancel).unwrap_err();
    assert_eq!(
        error.to_string(),
        "The stock helper's answer to deps isn't one this Apex reads (it has no nodes). Check that stocklib.exe matches Apex."
    );
    let undo = r.lib.undo("m.json", &cancel).unwrap_err();
    assert!(undo.to_string().starts_with("The stock helper's answer to undo isn't one this Apex reads"), "{undo}");
    let described = r.lib.describe("weapon", "x", None, &cancel).unwrap_err();
    assert!(described.is_unknown_method(), "an unscripted method is an error answer, not a bad shape: {described}");
}

#[test]
fn ap_lib_03_extract_sends_only_what_was_asked_and_reports_progress() {
    let result = json!({
        "root": "XMODEL p7_x", "name": "p7_x", "dry_run": true, "gdt": "C:\\g.gdt", "entries": [ {}, {} ],
        "files": [ { "path": "a", "kind": "gdt", "bytes": 5 } ], "zone": ["xmodel,p7_x"],
        "skipped": [ { "type": "FX", "name": "f", "why": "no" } ], "notes": ["n"], "manifest": null,
    });
    let events = json!([
        { "event": "asset", "name": "p7_x", "done": 1, "total": 3 },
        { "event": "convert", "what": "export2rust" },
        { "event": "done" },
    ]);
    let r = rig(&json!({ "methods": { "extract": { "events": events, "result": result } } }), true);
    let steps = Arc::new(Mutex::new(Vec::new()));
    let sink = Arc::clone(&steps);
    let progress: ap_stock::ProgressHandler = Arc::new(move |p: StockProgress| sink.lock().unwrap().push(p));
    let request = StockExtractRequest {
        asset_type: "xmodel".into(),
        name: "p7_x".into(),
        map: "mods/m".into(),
        keep_name: true,
        dry_run: true,
        ..StockExtractRequest::default()
    };
    let done = r.lib.extract(&request, Some(progress), &CancelToken::new()).unwrap();
    assert_eq!(
        r.fake.requests_of("extract")[0]["params"],
        json!({ "type": "xmodel", "name": "p7_x", "map": "mods/m", "keep_name": true, "dry_run": true })
    );
    assert_eq!((done.entries, done.dry_run, done.manifest.clone()), (2, true, None));
    assert_eq!(done.skipped[0].why, "no");
    let steps = steps.lock().unwrap();
    assert_eq!(steps.len(), 2, "the done event is not a step");
    assert_eq!((steps[0].what.as_str(), steps[0].done, steps[0].total), ("p7_x", 1, 3));
    assert_eq!(steps[1].what, "Converting export2rust");
}

#[test]
fn ap_lib_03_a_failed_extract_hands_back_the_manifest_to_undo() {
    let r = rig(
        &json!({ "methods": {
            "extract": { "error": { "message": "disk full", "data": { "manifest": "C:\\x.json" } } },
            "undo": { "result": { "deleted": ["a", "b"], "restored": ["c"], "kept_changed": ["d"], "missing": [] } },
        } }),
        true,
    );
    let cancel = CancelToken::new();
    let error = r.lib.extract(&StockExtractRequest::default(), None, &cancel).unwrap_err();
    let manifest = error.manifest().unwrap().to_owned();
    let undone = r.lib.undo(&manifest, &cancel).unwrap();
    assert_eq!((undone.deleted, undone.restored, undone.kept_changed.clone()), (2, 1, vec!["d".to_owned()]));
    assert_eq!(r.fake.requests_of("undo")[0]["params"], json!({ "manifest": "C:\\x.json" }));
}

#[test]
fn ap_lib_03_describe_reads_the_fields() {
    let r = rig(
        &json!({ "methods": { "describe": { "result": {
            "type": "WEAPON", "name": "ar", "zone": "zm", "zones": ["zm"], "gdf": "bulletweapon.gdf", "parent": null,
            "fields": [ { "key": "damage", "value": "50" }, { "key": "flag", "value": true }, { "key": "n", "value": 3 } ],
            "unrecoverable": [ { "key": "beam", "why": "x" } ], "supported": true, "note": null,
        } } } }),
        true,
    );
    let d = r.lib.describe("weapon", "ar", Some("zm"), &CancelToken::new()).unwrap();
    assert_eq!(r.fake.requests_of("describe")[0]["params"], json!({ "type": "weapon", "name": "ar", "zone": "zm" }));
    assert_eq!(d.gdf, "bulletweapon.gdf");
    assert_eq!(d.fields, [("damage".to_owned(), "50".to_owned()), ("flag".to_owned(), "True".to_owned()), ("n".to_owned(), "3".to_owned())]);
    assert_eq!(d.unrecoverable, ["beam"]);
    assert!(d.supported);
}

#[test]
fn ap_lib_03_no_helper_installed_says_so() {
    let bo3 = tempfile::tempdir().unwrap();
    let lib = StockLibrary::open(Some(bo3.path()), None, None, &StockEnv::default());
    let error = lib.undo("m.json", &CancelToken::new()).unwrap_err();
    assert_eq!(error.to_string(), "The stock helper is not installed.");
}

#[test]
fn ap_lib_03_a_helper_that_can_not_start_says_why_and_the_library_fails() {
    let dir = tempfile::tempdir().unwrap();
    let exe = dir.path().join("stocklib.exe");
    std::fs::write(&exe, "this is not a program").unwrap();
    let lib = StockLibrary::open(Some(dir.path()), Some(&path_str(&exe)), Some(&dir.path().join("stock.db")), &StockEnv::default());
    let error = lib.undo("m.json", &CancelToken::new()).unwrap_err().to_string();
    assert!(error.starts_with("The stock helper could not start: "), "{error}");
    assert_eq!(lib.state(), StockState::Failed);
    assert!(!lib.problem().is_empty());
}

#[test]
fn ap_lib_03_a_helper_that_is_not_ready_in_time_times_out() {
    let fake = FakeHelper::new(&json!({ "ready": false }));
    let bo3 = tempfile::tempdir().unwrap();
    let quick = HelperSettings { ready_timeout: Duration::from_millis(300), ..settings() };
    let lib = StockLibrary::open_with(Some(bo3.path()), Some(&path_str(&fake.exe)), None, &StockEnv::default(), quick);
    assert_eq!(lib.undo("m.json", &CancelToken::new()), Err(StockError::Timeout));
}

#[test]
fn ap_lib_03_closing_the_library_closes_the_helper() {
    let r = rig(&json!({ "methods": { "undo": { "result": {} } } }), true);
    r.lib.undo("m.json", &CancelToken::new()).unwrap();
    let helper = r.lib.helper().unwrap();
    assert!(helper.is_running());
    r.lib.close();
    assert!(helper.wait_exit(PATIENCE));
    assert!(r.lib.helper().is_none());
    r.fake.wait_for_request("shutdown");
}

#[test]
fn ap_lib_fix_a_helper_whose_output_ended_is_replaced_for_the_next_request() {
    let r = rig(&json!({ "methods": { "deps": { "die": "crash" }, "undo": { "result": {} } } }), true);
    let cancel = CancelToken::new();
    let request = DepsRequest { asset_type: "xmodel".into(), name: "x".into(), map: "m".into(), ..DepsRequest::default() };
    assert!(r.lib.deps(&request, &cancel).unwrap_err().to_string().starts_with("The stock helper stopped"));
    let first = r.lib.helper().unwrap();
    r.lib.undo("m.json", &cancel).unwrap();
    assert!(!Arc::ptr_eq(&first, &r.lib.helper().unwrap()), "a new process answered");
}

#[test]
fn ap_lib_03_a_backend_set_on_the_library_answers_instead_of_the_helper() {
    struct Fake;
    impl StockBackend for Fake {
        fn deps(&self, request: &DepsRequest, _: &CancelToken) -> Result<ap_stock::StockDeps, StockError> {
            Err(StockError::helper(format!("fake deps for {}", request.name)))
        }
        fn extract(&self, _: &StockExtractRequest, _: Option<ap_stock::ProgressHandler>, _: &CancelToken) -> Result<ap_stock::StockExtractResult, StockError> {
            Ok(ap_stock::StockExtractResult::default())
        }
        fn undo(&self, _: &str, _: &CancelToken) -> Result<ap_stock::StockUndoResult, StockError> {
            Err(StockError::helper("fake undo"))
        }
        fn describe(&self, _: &str, _: &str, _: Option<&str>, _: &CancelToken) -> Result<ap_stock::StockDescription, StockError> {
            Err(StockError::helper("fake describe"))
        }
    }
    let r = rig(&json!({ "methods": { "index": { "result": {} } } }), true);
    r.lib.set_backend(Some(Arc::new(Fake)));
    let cancel = CancelToken::new();
    let request = DepsRequest { name: "p7".into(), ..DepsRequest::default() };
    assert_eq!(r.lib.deps(&request, &cancel).unwrap_err().to_string(), "fake deps for p7");
    assert!(r.lib.can_ask());
    r.lib.start_refresh(false);
    assert!(!r.lib.is_refreshing(), "with a backend set there is no helper to refresh");
    assert!(r.fake.requests().is_empty());
    let sounds = r.lib.sounds(&StockSoundQuery::default(), &cancel).unwrap_err();
    assert_eq!(sounds.to_string(), "This backend has no sounds.");
    assert_eq!(r.lib.status(), ap_stock::StockStatus::unknown("", ""));
    assert!(!r.lib.refresh_status(None, &cancel).known, "a backend that does not know says it can't be used directly");
}

// ── Status ──────────────────────────────────────────────────────────────

fn status_answer(use_directly: bool, reason: &str) -> Value {
    json!({
        "install": "C:\\bo3", "assets": 464_294, "indexing": false,
        "verdicts": { "use_directly": { "ok": use_directly, "reason": reason, "fix": "Install Dragon" } },
    })
}

#[test]
fn ap_lib_fix_a_project_status_does_not_replace_the_library_status() {
    // 0.4.4's "Use in map" asked status for the map it had picked and kept the answer as the library-wide Status, so
    // every other view read that map's verdict and warnings.
    let r = rig(
        &json!({ "methods": { "status": {
            "result": status_answer(true, ""),
            "result_by": { "param": "project", "values": { "zm_repl": {
                "verdicts": { "use_directly": { "ok": false, "reason": "zm_repl last built with the stock linker", "warnings": ["fell back"] } } } } },
        } } }),
        true,
    );
    let cancel = CancelToken::new();
    let general = r.lib.refresh_status(None, &cancel);
    assert!(general.use_directly.ok);
    assert!(r.lib.status().use_directly.ok);

    let for_map = r.lib.refresh_status(Some("zm_repl"), &cancel);
    assert!(!for_map.use_directly.ok);
    assert_eq!(for_map.use_directly.warnings, ["fell back"]);
    assert!(r.lib.status().use_directly.ok, "the library-wide status is still the general one");
    assert_eq!(r.fake.requests_of("status")[1]["params"], json!({ "project": "zm_repl" }));
    assert!(r.fake.requests_of("status")[0].get("params").is_none());
}

#[test]
fn ap_lib_fix_a_project_status_fires_no_change_for_the_library() {
    let r = rig(&json!({ "methods": { "status": { "result": status_answer(true, "") } } }), true);
    let count = Arc::new(AtomicUsize::new(0));
    let counter = Arc::clone(&count);
    r.lib.subscribe(move |_| {
        counter.fetch_add(1, Ordering::SeqCst);
    });
    r.lib.refresh_status(Some("zm_repl"), &CancelToken::new());
    assert_eq!(count.load(Ordering::SeqCst), 0);
    r.lib.refresh_status(None, &CancelToken::new());
    assert_eq!(count.load(Ordering::SeqCst), 1);
}

#[test]
fn ap_lib_03_a_status_the_helper_can_not_give_is_unknown_with_the_reason() {
    let r = rig(&json!({ "methods": { "status": { "error": { "message": "no registry" } } } }), true);
    let status = r.lib.refresh_status(None, &CancelToken::new());
    assert!(!status.known);
    assert_eq!(status.use_directly.reason, "The Stock Library helper did not answer: no registry");
    assert_eq!(status.use_directly.fix, "Check that stocklib.exe is the version that matches Apex");
    assert_eq!(status.use_directly.note(), "The Stock Library helper did not answer: no registry Check that stocklib.exe is the version that matches Apex.");
    assert_eq!(r.lib.status(), status, "the failure is the library's status too");
}

#[test]
fn ap_lib_03_without_the_helper_the_status_says_to_install_it() {
    let bo3 = tempfile::tempdir().unwrap();
    let lib = StockLibrary::open(Some(bo3.path()), None, None, &StockEnv::default());
    let status = lib.refresh_status(None, &CancelToken::new());
    assert_eq!(status.use_directly.reason, "The Stock Library helper (stocklib.exe) is not installed.");
    assert_eq!(status.use_directly.fix, "Install it from Components");
}

// ── AP-SND-18: sounds ───────────────────────────────────────────────────

#[test]
fn ap_snd_18_an_old_helper_without_sounds_answers_unknown_method() {
    let r = rig(&json!({}), true);
    let error = r.lib.sounds(&StockSoundQuery::default(), &CancelToken::new()).unwrap_err();
    assert!(error.is_unknown_method());
    assert!(StockError::helper("Unknown Method: sounds").is_unknown_method());
    assert!(!StockError::helper("cancelled").is_unknown_method());
}

#[test]
fn ap_snd_16_a_sound_list_is_asked_for_a_page_at_a_time() {
    let items = json!({ "total": 8, "items": [
        { "name": "wpn_a", "lang": "all", "definitions": 2, "zones": ["zm_zod", "zm_castle"], "variants": 3, "looping": true,
          "storage": "streamed", "duration_ms": 512, "channels": 2, "rate": 48000, "has_audio": true, "hash": "c29bfcd4" },
        { "name": "wpn_b", "zone": "zm_zod", "status": "ok" },
    ] });
    let r = rig(&json!({ "methods": { "sounds": { "result": items } } }), true);
    let query = StockSoundQuery { query: "bow".into(), zone: Some("zm_zod".into()), lang: Some("en".into()), status: Some("ok".into()), limit: 120, offset: 240, ..StockSoundQuery::default() };
    let page = r.lib.sounds(&query, &CancelToken::new()).unwrap();
    assert_eq!(
        r.fake.requests_of("sounds")[0]["params"],
        json!({ "group": true, "limit": 120, "offset": 240, "q": "bow", "zone": "zm_zod", "lang": "en", "status": "ok" })
    );
    assert_eq!(page.total, 8);
    assert_eq!(page.items[0].zones, ["zm_zod", "zm_castle"]);
    assert!(page.items[0].looping && page.items[0].has_audio);
    assert_eq!(page.items[1].zone(), "zm_zod", "a single `zone` stands for the list");
    assert!(page.items[1].has_audio, "or the status says whether there is audio");
    assert_eq!((page.items[1].lang.as_str(), page.items[1].storage.as_str(), page.items[1].definitions), ("all", "unknown", 1));
    let plain = StockSoundQuery::default();
    assert!(plain.group && plain.limit == 200 && plain.offset == 0);
}

#[test]
fn ap_snd_20_every_definition_of_an_alias_and_one_export() {
    let defs = json!({ "name": "wpn_a", "definitions": [
        { "name": "wpn_a", "zone": "zm_zod", "bank": "zm_zod.all", "lang": "", "status": "ok", "bank_file": "zm_zod.all.sabl",
          "duration_ms": 477, "channels": 2, "rate": 48000, "format": "flac", "size": 38130, "secondary": true, "facial": true },
        { "name": "wpn_a", "zone": "zm_castle", "status": "no_file" },
    ] });
    let export = json!({ "path": "C:\\x\\bow.flac", "format": "flac", "zone": "zm_zod", "bank": "zm_zod.all", "file": "f.snd", "variant": 1, "variants": 8, "bytes": 38130, "duration_ms": 477, "channels": 2, "rate": 48000 });
    let r = rig(&json!({ "methods": { "sound": { "result": defs }, "sound_export": { "result": export } } }), true);
    let cancel = CancelToken::new();
    let found = r.lib.sound("wpn_a", &cancel).unwrap();
    assert_eq!(r.fake.requests_of("sound")[0]["params"], json!({ "name": "wpn_a" }));
    assert_eq!(found.definitions.len(), 2);
    assert!(found.definitions[0].has_audio() && !found.definitions[1].has_audio());
    assert_eq!(found.definitions[0].lang, "all", "an empty language reads as neutral");
    assert!(found.definitions[0].secondary && found.definitions[0].facial && !found.definitions[0].stop);

    let request = ap_stock::SoundExportRequest { name: "wpn_a".into(), zone: Some("zm_zod".into()), variant: 1, format: "flac".into(), out_path: "C:\\x\\bow.flac".into() };
    let written = r.lib.sound_export(&request, &cancel).unwrap();
    assert_eq!(
        r.fake.requests_of("sound_export")[0]["params"],
        json!({ "name": "wpn_a", "variant": 1, "format": "flac", "out": "C:\\x\\bow.flac", "zone": "zm_zod" })
    );
    assert_eq!((written.variant, written.variants, written.bytes), (1, 8, 38130));
}

// ── AP-LIB-12: preview caches ───────────────────────────────────────────

fn write_manifest(lib: &StockLibrary, engine_type: &str, name: &str, body: &Value) -> PathBuf {
    let path = lib.manifest_path(engine_type, name).unwrap();
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(&path, body.to_string()).unwrap();
    path
}

#[test]
fn ap_lib_12_caches_live_in_toolsgfx_beside_the_database() {
    let r = rig(&json!({}), true);
    assert_eq!(r.lib.cache_root(), Some(r.db_dir.path().join("toolsgfx")));
    assert_eq!(
        r.lib.manifest_path("MATERIAL", "mc/mtl:odd*name").unwrap(),
        r.db_dir.path().join("toolsgfx").join("manifest").join("material").join("mtl_odd_name.json"),
        "the techset folder is dropped and characters Windows file names can't hold become `_`"
    );
    assert!(!r.lib.is_cached("XMODEL", "p7_x"));
    assert!(StockLibrary::has_preview_cache("image") && !StockLibrary::has_preview_cache("fx"));
}

#[test]
fn ap_lib_12_an_asset_with_its_manifest_needs_no_helper() {
    let r = rig(&json!({}), true);
    write_manifest(&r.lib, "XMODEL", "p7_x", &json!({}));
    assert!(r.lib.is_cached("XMODEL", "p7_x"));
    let result = r.lib.cache("XMODEL", "p7_x", &CancelToken::new()).unwrap();
    assert!(result.warm);
    assert!(r.fake.requests().is_empty() && r.lib.helper().is_none());
}

#[test]
fn ap_lib_12_a_kind_without_previews_is_refused_in_words() {
    let r = rig(&json!({}), true);
    let error = r.lib.cache("FX", "fx_x", &CancelToken::new()).unwrap_err();
    assert_eq!(error.to_string(), "There is no preview for effect assets.");
    let weapon = r.lib.cache("WEAPON", "ar", &CancelToken::new()).unwrap_err();
    assert_eq!(weapon.to_string(), "There is no preview for weapon assets.");
}

#[test]
fn ap_lib_12_the_first_view_asks_the_helper_and_announces_the_new_caches() {
    let answer = json!({ "warm": false, "seconds": 8.9, "bytes": 6_613_000, "skipped": [ { "type": "xmodel", "name": "lod9", "why": "no mesh" } ],
                         "files": [ { "path": "a", "new": true }, { "path": "b", "new": false }, { "path": "c", "new": true } ] });
    let r = rig(&json!({ "methods": { "cache": { "result": answer } } }), true);
    let announced = Arc::new(AtomicUsize::new(0));
    let counter = Arc::clone(&announced);
    r.lib.subscribe(move |event| {
        if event == StockEvent::CachesChanged {
            counter.fetch_add(1, Ordering::SeqCst);
        }
    });
    let result = r.lib.cache("XMODEL", "p7_x", &CancelToken::new()).unwrap();
    assert_eq!(r.fake.requests_of("cache")[0]["params"], json!({ "type": "xmodel", "name": "p7_x" }));
    assert_eq!((result.warm, result.new_files, result.bytes), (false, 2, 6_613_000));
    assert!((result.seconds - 8.9).abs() < 1e-9);
    assert_eq!(result.skipped, ["xmodel lod9: no mesh"]);
    assert_eq!(announced.load(Ordering::SeqCst), 1);
}

#[test]
fn ap_lib_12_concurrent_previews_of_one_asset_share_one_request() {
    let r = rig(&json!({ "methods": { "cache": { "delay_ms": 800, "result": { "warm": false } } } }), true);
    let lib = r.lib.clone();
    let askers: Vec<_> = (0..3)
        .map(|_| {
            let lib = lib.clone();
            thread::spawn(move || lib.cache("IMAGE", "i_x", &CancelToken::new()))
        })
        .collect();
    for asker in askers {
        assert!(asker.join().unwrap().is_ok());
    }
    assert_eq!(r.fake.requests_of("cache").len(), 1);
}

#[test]
fn ap_lib_12_one_preview_leaving_does_not_cancel_the_request_the_others_wait_for() {
    let r = rig(&json!({ "methods": { "cache": { "delay_ms": 900, "result": { "warm": false } } } }), true);
    let leaving = CancelToken::new();
    let first = {
        let (lib, cancel) = (r.lib.clone(), leaving.clone());
        thread::spawn(move || lib.cache("XMODEL", "m", &cancel))
    };
    let staying = {
        let lib = r.lib.clone();
        thread::spawn(move || lib.cache("XMODEL", "m", &CancelToken::new()))
    };
    r.fake.wait_for_request("cache");
    wait_a_little();
    leaving.cancel();
    assert_eq!(first.join().unwrap(), Err(StockError::Cancelled));
    assert!(staying.join().unwrap().is_ok());
    assert!(r.fake.requests_of("cancel").is_empty());
}

#[test]
fn ap_lib_12_when_no_preview_waits_any_more_the_helper_is_told_to_drop_the_request() {
    let r = rig(&json!({ "methods": { "cache": { "delay_ms": 3000, "result": { "warm": false } } } }), true);
    let cancel = CancelToken::new();
    let only = {
        let (lib, cancel) = (r.lib.clone(), cancel.clone());
        thread::spawn(move || lib.cache("XMODEL", "m", &cancel))
    };
    r.fake.wait_for_request("cache");
    cancel.cancel();
    assert_eq!(only.join().unwrap(), Err(StockError::Cancelled));
    let sent = r.fake.wait_for_request("cancel");
    assert_eq!(sent["params"]["id"], 1);
}

#[test]
fn ap_lib_12_a_check_backend_writes_no_caches() {
    struct Nothing;
    impl StockBackend for Nothing {
        fn deps(&self, _: &DepsRequest, _: &CancelToken) -> Result<ap_stock::StockDeps, StockError> {
            Err(StockError::helper("-"))
        }
        fn extract(&self, _: &StockExtractRequest, _: Option<ap_stock::ProgressHandler>, _: &CancelToken) -> Result<ap_stock::StockExtractResult, StockError> {
            Err(StockError::helper("-"))
        }
        fn undo(&self, _: &str, _: &CancelToken) -> Result<ap_stock::StockUndoResult, StockError> {
            Err(StockError::helper("-"))
        }
        fn describe(&self, _: &str, _: &str, _: Option<&str>, _: &CancelToken) -> Result<ap_stock::StockDescription, StockError> {
            Err(StockError::helper("-"))
        }
    }
    let r = rig(&json!({}), true);
    r.lib.set_backend(Some(Arc::new(Nothing)));
    assert_eq!(r.lib.cache("XMODEL", "m", &CancelToken::new()).unwrap_err().to_string(), "The check backend writes no preview caches.");
}
