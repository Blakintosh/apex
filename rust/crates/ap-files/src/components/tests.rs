//! Rows AP-DATA-38 and AP-DATA-39: the install hash and the component registry. Everything runs in temp folders;
//! nothing here touches `%LOCALAPPDATA%\BO3ModTools`.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, reason = "tests")]

use std::fs;
use std::time::{Duration, UNIX_EPOCH};

use serde_json::json;

use super::*;

const INSTALL: &str = r"X:\Games\No Such BO3";

struct Fixture {
    _root: tempfile::TempDir,
    registry: ComponentRegistry,
}

fn fixture() -> Fixture {
    let root = tempfile::tempdir().unwrap();
    let registry = ComponentRegistry::new(Some(&root.path().join("components")), None).unwrap();
    Fixture { _root: root, registry }
}

impl Fixture {
    fn put(&self, id: &str, text: &str) {
        let file = self.registry.entry_path(INSTALL, id);
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(file, text).unwrap();
    }

    /// An "exe" under the fixture, so entries can point at a file that exists.
    fn exe(&self, name: &str, bytes: usize) -> String {
        let path = self._root.path().join(name);
        fs::write(&path, vec![0_u8; bytes]).unwrap();
        path.to_string_lossy().into_owned()
    }
}

// ── AP-DATA-38 ──────────────────────────────────────────────────────────────────────────────────────────────────

#[test]
fn ap_data_38_the_install_hash_is_fnv_1a_64_of_the_lower_cased_path() {
    // Goldens shared with Blackbird's BB-COMP-01 and stocklib's db.rs.
    let bo3 = r"C:\Program Files (x86)\Steam\steamapps\common\Call of Duty Black Ops III";
    assert_eq!(hash_canonical(bo3), "db50f330ab079a74");
    assert_eq!(hash_canonical("D:\\Games\\BO3"), "5c6e47cba3f5e098");
    assert_eq!(hash_canonical(""), "cbf29ce484222325");
}

#[test]
fn ap_data_38_case_slashes_and_a_trailing_backslash_do_not_change_the_hash() {
    let bo3 = r"C:\Program Files (x86)\Steam\steamapps\common\Call of Duty Black Ops III";
    assert_eq!(
        hash_canonical("c:/program files (x86)/steam/steamapps/common/call of duty black ops iii\\"),
        hash_canonical(bo3)
    );
    assert_eq!(install_hash(r"C:\Missing\BO3\"), install_hash(r"c:/MISSING/bo3"));
    assert_eq!(hash_canonical(r"D:\Games\BO3\\"), hash_canonical(r"D:\Games\BO3"), "every trailing backslash goes");
}

#[test]
fn ap_data_38_a_folder_that_is_not_there_is_used_as_given_made_absolute() {
    assert_eq!(canonical(r"C:\nope\..\Missing\BO3"), r"C:\Missing\BO3");
    assert_eq!(install_hash(r"C:\Missing\BO3\"), hash_canonical(r"C:\Missing\BO3"));
}

#[test]
fn ap_data_38_the_canonical_path_of_a_real_folder_has_no_verbatim_prefix() {
    let dir = tempfile::tempdir().unwrap();
    let real = fs::canonicalize(dir.path()).unwrap().to_string_lossy().trim_start_matches(r"\\?\").to_owned();
    let found = canonical(&dir.path().to_string_lossy());
    assert_eq!(found, real);
    assert!(!found.starts_with(r"\\?\"));
}

#[cfg(windows)]
#[test]
fn ap_data_38_a_junction_reaches_the_same_folders_as_the_real_path() {
    let dir = tempfile::tempdir().unwrap();
    let real = dir.path().join("real");
    fs::create_dir(&real).unwrap();
    let link = dir.path().join("link");
    let made = std::process::Command::new("cmd").args(["/C", "mklink", "/J"]).arg(&link).arg(&real).output().unwrap();
    assert!(made.status.success(), "mklink /J failed: {}", String::from_utf8_lossy(&made.stdout));
    assert_eq!(install_hash(&link.to_string_lossy()), install_hash(&real.to_string_lossy()));
    assert_eq!(canonical(&link.to_string_lossy()), canonical(&real.to_string_lossy()));
}

// ── AP-DATA-39: where the registry is ────────────────────────────────────────────────────────────────────────────

#[test]
fn ap_data_39_the_registry_is_under_bo3modtools_components_or_where_the_override_says() {
    let under = ComponentRegistry::new(None, Some(Path::new(r"C:\Users\me\AppData\Local\BO3ModTools"))).unwrap();
    assert_eq!(under.root(), Path::new(r"C:\Users\me\AppData\Local\BO3ModTools\components"));
    assert_eq!(under.install_folder(r"C:\Missing\BO3"), under.root().join(install_hash(r"C:\Missing\BO3")));
    assert_eq!(
        under.entry_path(r"C:\Missing\BO3", "dragon"),
        under.install_folder(r"C:\Missing\BO3").join("dragon.json")
    );
    let moved = ComponentRegistry::new(Some(Path::new(r"D:\checks")), Some(Path::new(r"C:\x"))).unwrap();
    assert_eq!(moved.root(), Path::new(r"D:\checks"));
    assert_eq!(ComponentRegistry::new(None, None), None);
}

#[test]
fn ap_data_39_the_apex_data_dir_keeps_the_whole_registry_inside_it() {
    let env = DataEnv {
        data_dir: Some(PathBuf::from(r"D:\dev")),
        local_app_data: Some(PathBuf::from(r"C:\L")),
        ..DataEnv::default()
    };
    let registry = ComponentRegistry::new(None, env.mod_tools_data().as_deref()).unwrap();
    assert_eq!(registry.root(), Path::new(r"D:\dev\BO3ModTools\components"));
}

// ── AP-DATA-39: reading it ───────────────────────────────────────────────────────────────────────────────────────

#[test]
fn ap_data_39_no_install_or_no_folder_lists_nothing() {
    let f = fixture();
    assert!(f.registry.list(None).is_empty());
    assert!(f.registry.list(Some("  ")).is_empty());
    assert!(f.registry.list(Some(INSTALL)).is_empty(), "the install has no entries yet");
}

#[test]
fn ap_data_39_entries_list_by_file_name_with_id_version_path_and_capabilities() {
    let f = fixture();
    let exe = f.exe("stocklib.exe", 10);
    f.put(
        "stocklib",
        &json!({ "id": "stocklib", "version": "1.2.0", "path": exe, "capabilities": ["clone", "index"] }).to_string(),
    );
    f.put("Dragon", &json!({ "version": "0.3.0", "path": "X:\\nowhere\\dragon.exe", "capabilities": { "auto-lod": {}, "link": {} } }).to_string());
    f.put(
        "blackbird",
        &json!({ "id": "blackbird", "capabilities": [{ "id": "build" }, { "name": "link" }, {}, "x"] }).to_string(),
    );
    let list = f.registry.list(Some(INSTALL));
    let ids: Vec<&str> = list.iter().map(|c| c.id.as_str()).collect();
    assert_eq!(
        ids,
        ["blackbird", "Dragon", "stocklib"],
        "ordinal by file name ignoring case; a missing id is the file's name"
    );
    assert_eq!(list[0].capabilities, ["build", "link", "x"]);
    assert_eq!(
        (list[1].version.as_str(), list[1].capabilities.clone()),
        ("0.3.0", vec!["auto-lod".to_owned(), "link".to_owned()])
    );
    assert!(!list[1].current, "its exe isn't there");
    assert_eq!((list[2].version.as_str(), list[2].path.as_str()), ("1.2.0", exe.as_str()));
    assert!(list[2].current);
    assert!(!list[0].current, "no path, not current");
}

#[test]
fn ap_data_39_an_objects_capabilities_come_in_the_order_the_file_gives_them() {
    let f = fixture();
    f.put("dragon", r#"{"id": "dragon", "capabilities": {"link": {}, "auto-lod": {"algo": "x"}, "build": 1}}"#);
    assert_eq!(f.registry.list(Some(INSTALL))[0].capabilities, ["link", "auto-lod", "build"]);
}

#[test]
fn ap_data_39_entries_that_do_not_read_are_skipped() {
    let f = fixture();
    f.put("good", r#"{"id": "good"}"#);
    f.put("garbage", "{ not json");
    f.put("array", "[1, 2]");
    f.put("empty", "");
    f.put("null", "null");
    let folder = f.registry.install_folder(INSTALL);
    fs::write(folder.join("notes.txt"), r#"{"id": "text"}"#).unwrap();
    fs::create_dir(folder.join("folder.json")).unwrap();
    let ids: Vec<String> = f.registry.list(Some(INSTALL)).into_iter().map(|c| c.id).collect();
    assert_eq!(ids, ["good"]);
}

#[test]
fn ap_data_39_a_byte_order_mark_does_not_hide_an_entry() {
    let f = fixture();
    f.put("bom", "\u{feff}{\"id\": \"bom\", \"version\": \"1\"}");
    assert_eq!(f.registry.list(Some(INSTALL))[0].version, "1");
    assert!(f.registry.read(INSTALL, "bom").is_some());
}

#[test]
fn ap_data_39_an_entry_is_current_while_its_exe_matches_the_size_and_time_it_gave() {
    let f = fixture();
    let exe = f.exe("tool.exe", 128);
    let at = 1_700_000_000_u64;
    fs::OpenOptions::new().write(true).open(&exe).unwrap().set_modified(UNIX_EPOCH + Duration::from_secs(at)).unwrap();
    let entry = |extra: serde_json::Value| {
        let mut e = json!({ "path": exe });
        e.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
        e
    };
    assert!(is_current(&entry(json!({})), &exe), "no size or time given: the file existing is enough");
    assert!(is_current(&entry(json!({ "exe_size": 128, "exe_mtime": at })), &exe));
    assert!(!is_current(&entry(json!({ "exe_size": 129 })), &exe));
    assert!(!is_current(&entry(json!({ "exe_mtime": at + 1 })), &exe));
    assert!(is_current(&entry(json!({ "exe_size": "big", "exe_mtime": 1.5 })), &exe), "not whole numbers: not checked");
    assert!(!is_current(&entry(json!({})), &format!("{exe}.gone")));
    assert!(!is_current(&entry(json!({})), &f._root.path().to_string_lossy()), "a folder is not an exe");
}

#[test]
fn ap_data_39_read_returns_the_entry_or_nothing() {
    let f = fixture();
    f.put("dragon", r#"{"id": "dragon", "version": "9"}"#);
    f.put("broken", "{");
    assert_eq!(f.registry.read(INSTALL, "dragon").unwrap()["version"], "9");
    assert!(f.registry.read(INSTALL, "broken").is_none());
    assert!(f.registry.read(INSTALL, "missing").is_none());
    assert!(f.registry.read(r"X:\Another\Install", "dragon").is_none());
    for id in ["", "..\\dragon", "../dragon", "a/b"] {
        assert!(f.registry.read(INSTALL, id).is_none(), "{id:?} must not leave the install's folder");
    }
}

// ── Dragon's auto-lod ────────────────────────────────────────────────────────────────────────────────────────────

fn dragon_entry(f: &Fixture, extra: serde_json::Value) -> serde_json::Value {
    let exe = f.exe("dragon.exe", 64);
    let mut e = json!({ "id": "dragon", "version": "0.2.0", "path": exe, "capabilities": { "auto-lod": { "algo": "hybrid-1", "gate_faces": 200 } } });
    e.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
    e
}

#[test]
fn ap_data_39_dragons_auto_lod_comes_from_its_entry() {
    let f = fixture();
    let entry = dragon_entry(&f, json!({}));
    f.put("dragon", &entry.to_string());
    let lod = f.registry.dragon_auto_lod(Some(INSTALL)).unwrap();
    assert_eq!((lod.version.as_str(), lod.algo.as_str(), lod.gate_faces), ("0.2.0", "hybrid-1", 200));
    assert_eq!(lod.exe, entry["path"].as_str().unwrap());
    assert!(f.registry.dragon_auto_lod(None).is_none());
    assert!(f.registry.dragon_auto_lod(Some(r"X:\Other")).is_none());
}

#[test]
fn ap_data_39_the_capability_may_be_listed_three_ways() {
    let f = fixture();
    let by_name = dragon_entry(&f, json!({ "capabilities": ["auto-lod"], "auto_lod": { "algo": "quad" } }));
    assert_eq!(parse_auto_lod(&by_name).unwrap().algo, "quad");
    let by_dash =
        dragon_entry(&f, json!({ "capabilities": ["auto-lod"], "auto-lod": { "algo": "tri", "gate_faces": 5 } }));
    assert_eq!(
        (parse_auto_lod(&by_dash).unwrap().algo, parse_auto_lod(&by_dash).unwrap().gate_faces),
        ("tri".to_owned(), 5)
    );
    let by_object =
        dragon_entry(&f, json!({ "capabilities": [{ "id": "link" }, { "name": "auto-lod", "algo": "hybrid-2" }] }));
    assert_eq!(parse_auto_lod(&by_object).unwrap().algo, "hybrid-2");
    let named_without_details = dragon_entry(&f, json!({ "capabilities": ["auto-lod"] }));
    assert!(parse_auto_lod(&named_without_details).is_none());
}

#[test]
fn ap_data_39_no_auto_lod_for_a_stock_decimator_a_stale_entry_or_a_bad_name() {
    let f = fixture();
    let with_algo =
        |algo: serde_json::Value| dragon_entry(&f, json!({ "capabilities": { "auto-lod": { "algo": algo } } }));
    assert!(parse_auto_lod(&with_algo(json!("stock"))).is_none(), "APE's own caches already show those LODs");
    assert!(parse_auto_lod(&with_algo(json!(""))).is_none());
    assert!(parse_auto_lod(&with_algo(json!(7))).is_none());
    for bad in ["a/b", "a\\b", "..:x", "has space", "caf\u{e9}", "a*b", "q?", "x|y"] {
        assert!(parse_auto_lod(&with_algo(json!(bad))).is_none(), "{bad}");
    }
    assert!(
        parse_auto_lod(&with_algo(json!("Stock"))).is_some(),
        "only the exact word `stock` means the stock decimator"
    );
    assert!(parse_auto_lod(&dragon_entry(&f, json!({ "capabilities": { "link": {} } }))).is_none());
    assert!(parse_auto_lod(&dragon_entry(&f, json!({ "capabilities": 3 }))).is_none());
    assert!(parse_auto_lod(&dragon_entry(&f, json!({ "exe_size": 1 }))).is_none(), "the exe is not the size it gave");
    assert!(parse_auto_lod(&dragon_entry(&f, json!({ "path": "X:\\gone\\dragon.exe" }))).is_none());
    assert!(parse_auto_lod(&dragon_entry(&f, json!({ "path": "" }))).is_none());
    assert!(parse_auto_lod(&json!([1])).is_none());
}

#[test]
fn ap_data_39_gate_faces_is_a_positive_whole_number_else_zero() {
    let f = fixture();
    let gate = |value: serde_json::Value| {
        parse_auto_lod(&dragon_entry(
            &f,
            json!({ "capabilities": { "auto-lod": { "algo": "x", "gate_faces": value } } }),
        ))
        .unwrap()
        .gate_faces
    };
    assert_eq!(gate(json!(120)), 120);
    assert_eq!(gate(json!(-3)), 0);
    assert_eq!(gate(json!(0)), 0);
    assert_eq!(gate(json!(1.5)), 0);
    assert_eq!(gate(json!("9")), 0);
    assert_eq!(gate(json!(3_000_000_000_u64)), 0, "past Int32");
}
