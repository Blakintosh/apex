//! Makes the stock library a harness run can use without the real helper or a real index (the Chase checks of the
//! stock UI): a small `stock.db`, the fake `stocklib.exe` with a script that answers the stock views, and a map to copy
//! into under the scratch install.
//!
//! ```text
//! cargo run -p ap-stock --example stock_fixture -- <scratch install> <out folder>
//! ```
//!
//! Then start Apex with `STOCKLIB_PATH=<out>\helper` and `BO3MODTOOLS_STOCK_DIR=<out>\stock`. Nothing is written
//! outside the two folders given, and the first must be a scratch copy: a map is made in it.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::print_stdout, clippy::print_stderr, clippy::disallowed_methods, clippy::panic)]

use std::path::PathBuf;

use ap_stock::{StockEnv, canonical};
use rusqlite::{Connection, params};
use serde_json::json;

fn main() {
    let mut args = std::env::args().skip(1);
    let install = PathBuf::from(args.next().expect("the scratch install folder"));
    let out = PathBuf::from(args.next().expect("the folder to make the fixture in"));
    let helper = out.join("helper");
    std::fs::create_dir_all(&helper).unwrap();
    std::fs::create_dir_all(out.join("stock")).unwrap();

    // The helper: a copy of the fake and its script.
    let here = std::env::current_exe().unwrap();
    let fake = here.parent().and_then(|p| p.parent()).unwrap().join("fake-stocklib.exe");
    std::fs::copy(&fake, helper.join("stocklib.exe")).unwrap_or_else(|e| panic!("build fake-stocklib first ({}): {e}", fake.display()));
    std::fs::write(helper.join("fake.json"), script().to_string()).unwrap();

    // The index, where the library looks for the install's.
    let env = StockEnv { stock_dir: Some(out.join("stock")), ..StockEnv::default() };
    let db_path = env.default_db_path(&canonical(&install)).expect("a stock folder");
    std::fs::create_dir_all(db_path.parent().unwrap()).unwrap();
    let _ = std::fs::remove_file(&db_path);
    make_db(&db_path);

    // A map and a mod to copy into.
    let zone = install.join("usermaps").join("zm_chase").join("zone_source");
    std::fs::create_dir_all(&zone).unwrap();
    std::fs::write(zone.join("zm_chase.zone"), "// zm_chase\r\nmap,zm_chase\r\n").unwrap();
    let mod_zone = install.join("mods").join("chase_mod").join("zone_source");
    std::fs::create_dir_all(&mod_zone).unwrap();
    std::fs::write(mod_zone.join("zm_mod.zone"), "// mod\n").unwrap();
    let aliases = install.join("share").join("raw").join("sound").join("aliases");
    std::fs::create_dir_all(&aliases).unwrap();
    std::fs::write(aliases.join("zm_chase.csv"), "Name,Storage,FileSpec,Looping,Bus\r\nexisting_alias,loaded,a.wav,No,bus_fx\r\n").unwrap();

    println!("STOCKLIB_PATH={}", helper.display());
    println!("BO3MODTOOLS_STOCK_DIR={}", out.join("stock").display());
}

fn make_db(path: &std::path::Path) {
    let db = Connection::open(path).unwrap();
    db.execute_batch(
        "CREATE TABLE meta(key TEXT PRIMARY KEY, value TEXT);
         CREATE TABLE zone(id INTEGER PRIMARY KEY, name TEXT UNIQUE COLLATE NOCASE, lang TEXT, has_assetlist INTEGER NOT NULL DEFAULT 0);
         CREATE TABLE asset(id INTEGER PRIMARY KEY, type TEXT NOT NULL, name TEXT NOT NULL COLLATE NOCASE, UNIQUE(type, name));
         CREATE INDEX asset_name ON asset(name);
         CREATE TABLE def(asset_id INTEGER NOT NULL, zone_id INTEGER NOT NULL, size INTEGER NOT NULL DEFAULT 0,
                          nested INTEGER NOT NULL DEFAULT 0, PRIMARY KEY(asset_id, zone_id)) WITHOUT ROWID;
         CREATE TABLE sound_alias(id INTEGER PRIMARY KEY, zone_id INTEGER NOT NULL, bank TEXT, lang TEXT NOT NULL, name TEXT COLLATE NOCASE);
         INSERT INTO meta VALUES('schema_version','1'),('install_path','C:\\bo3'),('built_at','1791724285'),('reader_version','fixture');",
    )
    .unwrap();
    let zone = |name: &str, lang: Option<&str>, list: bool| {
        db.execute("INSERT INTO zone(name, lang, has_assetlist) VALUES(?, ?, ?)", params![name, lang, i64::from(list)]).unwrap();
    };
    zone("zm_levelcommon", None, true);
    zone("core_common", None, true);
    zone("zm_zod", None, false);
    zone("zm_castle", None, false);
    zone("en_zm_zod", Some("english"), false);
    let asset = |ty: &str, name: &str, zones: &[&str]| {
        db.execute("INSERT INTO asset(type, name) VALUES(?, ?)", params![ty, name]).unwrap();
        let id = db.last_insert_rowid();
        for z in zones {
            let zid: i64 = db.query_row("SELECT id FROM zone WHERE name = ?", [z], |r| r.get(0)).unwrap();
            db.execute("INSERT INTO def(asset_id, zone_id, nested) VALUES(?, ?, 0)", params![id, zid]).unwrap();
        }
    };
    asset("WEAPON", "ar_standard_zm", &["zm_levelcommon"]);
    asset("WEAPON", "ar_standard_upgraded_zm", &["zm_levelcommon", "zm_zod"]);
    asset("WEAPON", "smg_standard_zm", &["zm_zod"]);
    asset("XMODEL", "p7_zm_zod_master_switch", &["zm_zod", "zm_levelcommon"]);
    asset("XMODEL", "wpn_t7_ar_standard_world", &["zm_levelcommon"]);
    asset("MATERIAL", "mc/mtl_p7_zm_zod_switch", &["zm_zod"]);
    asset("MATERIAL", "mc/global_invisible", &["core_common"]);
    asset("IMAGE", "p7_zm_zod_switch_c", &["zm_zod"]);
    asset("ATTACHMENT_UNIQUE", "ar_standard_attach", &["zm_levelcommon"]);
    asset("XANIMPARTS", "pb_zod_switch_pull", &["zm_zod", "en_zm_zod"]);
    asset("FX", "zm_zod_switch_glow", &["zm_zod"]);
    for (zone, lang, name) in [
        ("zm_zod", "all", "zmb_switch_pull"),
        ("zm_castle", "all", "wpn_ar_fire"),
        ("en_zm_zod", "english", "vox_zod_intro"),
    ] {
        let zid: i64 = db.query_row("SELECT id FROM zone WHERE name = ?", [zone], |r| r.get(0)).unwrap();
        db.execute("INSERT INTO sound_alias(zone_id, bank, lang, name) VALUES(?, ?, ?, ?)", params![zid, format!("{zone}.{lang}"), lang, name]).unwrap();
    }
}

/// What the fake helper answers.
fn script() -> serde_json::Value {
    let status = json!({
        "install": "scratch",
        "assets": 11,
        "stock_db": {"exists": true},
        "verdicts": {
            "browse": {"ok": true},
            "clone": {"ok": true},
            "radiant": {"ok": false, "reason": "The StockLibrary Radiant plugin isn't installed.", "fix": "Install it from the Stock Library release"},
            "use_directly": {"ok": true, "warnings": ["The last build of zm_chase fell back to the stock linker."]}
        },
        "components": {
            "stocklib": {"version": "fixture-1", "protocol": 1},
            "dragon": {"present": true, "version": "0.9.0", "capabilities": ["stock-carry", "auto-lod"]},
            "blackbird": {"entry": {"version": "0.5.2"}},
            "radiant_plugin": {"present": false},
            "others": [{"id": "ultrasound", "version": "1.0"}]
        }
    });
    let describe = json!({
        "type": "WEAPON", "name": "ar_standard_zm", "zone": "zm_levelcommon", "zones": ["zm_levelcommon"],
        "gdf": "bulletweapon.gdf", "supported": true,
        "fields": [
            {"key": "displayName", "value": "AR Standard"},
            {"key": "fireType", "value": "Full Auto"},
            {"key": "damage", "value": 40},
            {"key": "clipSize", "value": 30},
            {"key": "reloadTime", "value": "2.1"},
            {"key": "worldModel", "value": "wpn_t7_ar_standard_world"}
        ],
        "unrecoverable": [{"key": "accuracyGraph"}]
    });
    let deps = json!({
        "root": 1, "resolves_by_name": false, "prefix": "zm_chase_",
        "target": {"name": "zm_chase", "mode": "zm"},
        "counts": {"copy": 6},
        "nodes": [
            {"id": 1, "type": "WEAPON", "name": "ar_standard_zm", "class": "copy", "zone": "zm_levelcommon", "zones": ["zm_levelcommon"],
             "naming": {"keep_allowed": true, "must_rename": false, "overrides_stock": true, "why": "no weapon of that name in zm_chase", "proposed": "ar_standard_zm"},
             "refs": [{"id": 2, "how": "worldModel"}, {"id": 3, "how": "viewModel"}, {"id": 5, "how": "attachment"}],
             "options": ["clear"]},
            {"id": 2, "type": "XMODEL", "name": "wpn_t7_ar_standard_world", "class": "copy", "zone": "zm_levelcommon", "zones": ["zm_levelcommon"],
             "facts": {"lods": ["lod0", "lod1"]}, "refs": [{"id": 4, "how": "material"}]},
            {"id": 3, "type": "XMODEL", "name": "p7_zm_zod_master_switch", "class": "copy", "zone": "zm_zod", "zones": ["zm_zod", "zm_levelcommon"]},
            {"id": 4, "type": "MATERIAL", "name": "mc/mtl_p7_zm_zod_switch", "class": "copy", "zone": "zm_zod", "zones": ["zm_zod"], "refs": [{"id": 6, "how": "colorMap"}]},
            {"id": 5, "type": "ATTACHMENT_UNIQUE", "name": "ar_standard_attach", "class": "copy", "zone": "zm_levelcommon", "zones": ["zm_levelcommon"]},
            {"id": 6, "type": "IMAGE", "name": "p7_zm_zod_switch_c", "class": "copy", "zone": "zm_zod", "zones": ["zm_zod"], "facts": {"width": 512, "height": 512, "format": 98}},
            {"id": 7, "type": "MATERIAL", "name": "mc/global_invisible", "class": "use_shipped", "zone": "core_common", "zones": ["core_common"]},
            {"id": 8, "type": "XMODELMESH", "name": "wpn_t7_ar_standard_world_lod0", "class": "embedded", "zone": "zm_levelcommon"},
            {"id": 9, "type": "SOUND_ALIAS", "name": "wpn_ar_fire", "class": "unsupported", "reason": "Sound aliases aren't copied in v1"}
        ]
    });
    let extract = json!({
        "root": "ar_standard_zm", "name": "ar_standard_zm", "dry_run": false,
        "gdt": "source_data\\stock_ar_standard_zm.gdt",
        "entries": [{}, {}, {}, {}, {}, {}],
        "files": [
            {"path": "source_data\\stock_ar_standard_zm.gdt", "kind": "gdt", "bytes": 4096},
            {"path": "model_export\\a.xmodel_bin", "kind": "export", "bytes": 2048},
            {"path": "texture_assets\\a.png", "kind": "image", "bytes": 2048}
        ],
        "renames": [{"type": "WEAPON", "from": "ar_standard_zm", "to": "zm_chase_ar_standard_zm"}],
        "zone": ["weapon,ar_standard_zm", "xmodel,wpn_t7_ar_standard_world"],
        "skipped": [{"type": "SOUND_ALIAS", "name": "wpn_ar_fire", "why": "sounds aren't copied in v1"}],
        "unresolved": [], "notes": ["Add the weapon file to your map's weapon list."],
        "manifest": "manifests\\ar_standard_zm.json"
    });
    json!({
        "version": "fixture-1",
        "methods": {
            "status": {"result": status},
            "describe": {"result": describe, "delay_ms": 150},
            "deps": {"result": deps, "delay_ms": 250},
            "cache": {"result": {"warm": true, "seconds": 0.0, "bytes": 0, "files": []}},
            "index": {"result": {"ok": true}, "events": [{"event": "zone", "bytes_done": 50, "bytes_total": 100}], "event_delay_ms": 300},
            "extract": {"result": extract, "delay_ms": 900, "events": [
                {"event": "asset", "name": "wpn_t7_ar_standard_world", "done": 1, "total": 6},
                {"event": "asset", "name": "p7_zm_zod_switch_c", "done": 4, "total": 6}], "event_delay_ms": 300},
            "undo": {"result": {"deleted": ["a", "b", "c"], "restored": [], "kept_changed": [], "missing": []}, "delay_ms": 300},
            "sounds": {"result": {"total": 3, "items": [
                {"name": "wpn_ar_fire", "lang": "all", "zones": ["zm_castle"], "variants": 8, "looping": false, "storage": "streamed", "duration_ms": 1250, "has_audio": true, "definitions": 1},
                {"name": "zmb_switch_pull", "lang": "all", "zones": ["zm_zod", "zm_castle"], "variants": 1, "looping": true, "storage": "loaded", "duration_ms": 500, "has_audio": true, "definitions": 2},
                {"name": "vox_zod_intro", "lang": "english", "zones": ["en_zm_zod"], "variants": 2, "looping": false, "storage": "streamed", "duration_ms": 0, "has_audio": false, "definitions": 1}]}},
            "sound": {"result": {"name": "wpn_ar_fire", "definitions": [
                {"name": "wpn_ar_fire", "zone": "zm_castle", "bank": "zm_castle.all", "lang": "all", "hash": "0xa1b2c3", "variants": 8, "storage": "streamed",
                 "looping": false, "file": "wpn_ar_fire_01.wav", "status": "ok", "bank_file": "zm_castle.all.sabs", "duration_ms": 1250, "channels": 2, "rate": 48000,
                 "format": "flac", "size": 98765}]}},
            "sound_export": {"result": {"path": "", "format": "wav", "variants": 8, "bytes": 44144, "duration_ms": 500, "channels": 1, "rate": 44100}, "write_out": true, "delay_ms": 200}
        }
    })
}
