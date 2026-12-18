//! Shared by the integration tests: a fake `stocklib.exe` in a temp folder, a temp `stock.db` with the schema-1 tables,
//! and waiting helpers. Nothing here touches `%LOCALAPPDATA%` or a real install.

#![allow(dead_code)]

use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, channel};
use std::time::{Duration, Instant};

use rusqlite::{Connection, params};
use serde_json::Value;
use tempfile::TempDir;

/// How long a test waits for something that should happen at once.
pub const PATIENCE: Duration = Duration::from_secs(20);

/// A folder holding a copy of the fake helper as `stocklib.exe` and its script.
pub struct FakeHelper {
    pub dir: TempDir,
    pub exe: PathBuf,
}

impl FakeHelper {
    pub fn new(script: &Value) -> Self {
        let dir = tempfile::tempdir().expect("temp dir");
        let exe = dir.path().join("stocklib.exe");
        std::fs::copy(env!("CARGO_BIN_EXE_fake-stocklib"), &exe).expect("copy the fake helper");
        let helper = Self { dir, exe };
        helper.script(script);
        helper
    }

    /// Replaces the script (read when the helper starts).
    pub fn script(&self, script: &Value) {
        let mut script = script.clone();
        if let Some(object) = script.as_object_mut() {
            object.entry("log").or_insert_with(|| Value::String("requests.log".to_owned()));
        }
        std::fs::write(self.dir.path().join("fake.json"), script.to_string()).expect("write the script");
    }

    /// The requests the helper has received, in order.
    pub fn requests(&self) -> Vec<Value> {
        let text = std::fs::read_to_string(self.dir.path().join("requests.log")).unwrap_or_default();
        text.lines().filter_map(|l| serde_json::from_str(l).ok()).collect()
    }

    /// The requests of one method.
    pub fn requests_of(&self, method: &str) -> Vec<Value> {
        self.requests().into_iter().filter(|r| r["method"] == method).collect()
    }

    /// Waits until the helper has logged a request of `method` (or panics after [`PATIENCE`]).
    pub fn wait_for_request(&self, method: &str) -> Value {
        let deadline = Instant::now() + PATIENCE;
        loop {
            if let Some(found) = self.requests_of(method).into_iter().next() {
                return found;
            }
            assert!(Instant::now() < deadline, "the helper never received {method}");
            wait_a_little();
        }
    }
}

/// Lets other threads run for a moment without sleeping the thread: waits on a channel nobody sends to.
pub fn wait_a_little() {
    let (_keep, never): (_, Receiver<()>) = channel();
    let _ = never.recv_timeout(Duration::from_millis(20));
}

/// Polls `condition` (cheap, local) until it holds or [`PATIENCE`] passes.
pub fn eventually(what: &str, mut condition: impl FnMut() -> bool) {
    let deadline = Instant::now() + PATIENCE;
    while !condition() {
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        wait_a_little();
    }
}

/// A temp `stock.db` in schema 1 (docs/schema.md of the helper), as much of it as the reads use.
pub struct TempDb {
    pub dir: TempDir,
    pub path: PathBuf,
    conn: Connection,
}

impl TempDb {
    /// An empty index with `schema_version = 1`.
    pub fn new() -> Self {
        let dir = tempfile::tempdir().expect("temp dir");
        let path = dir.path().join("stock.db");
        Self::create(dir, path)
    }

    /// An empty index at `path` (a folder that exists), owned by `dir`.
    pub fn at(dir: TempDir, path: PathBuf) -> Self {
        Self::create(dir, path)
    }

    fn create(dir: TempDir, path: PathBuf) -> Self {
        let conn = Connection::open(&path).expect("create the db");
        conn.execute_batch(
            "CREATE TABLE meta(key TEXT PRIMARY KEY, value TEXT);
             CREATE TABLE zone(id INTEGER PRIMARY KEY, name TEXT UNIQUE COLLATE NOCASE, lang TEXT, has_assetlist INTEGER NOT NULL DEFAULT 0);
             CREATE TABLE asset(id INTEGER PRIMARY KEY, type TEXT NOT NULL, name TEXT NOT NULL COLLATE NOCASE, UNIQUE(type, name));
             CREATE INDEX asset_name ON asset(name);
             CREATE TABLE def(asset_id INTEGER NOT NULL, zone_id INTEGER NOT NULL, size INTEGER NOT NULL DEFAULT 0,
                              nested INTEGER NOT NULL DEFAULT 0, PRIMARY KEY(asset_id, zone_id)) WITHOUT ROWID;
             CREATE TABLE sound_alias(id INTEGER PRIMARY KEY, zone_id INTEGER NOT NULL, bank TEXT, lang TEXT NOT NULL, name TEXT COLLATE NOCASE);
             INSERT INTO meta VALUES('schema_version','1'),('install_path','C:\\bo3'),('built_at','1791724285'),('reader_version','walk4+test');",
        )
        .expect("create the schema");
        Self { dir, path, conn }
    }

    /// Takes the write lock and keeps it until the db is dropped: readers wait, then fail with "database is locked".
    pub fn lock_exclusively(&self) {
        self.conn.execute_batch("BEGIN EXCLUSIVE").expect("lock");
    }

    /// Sets a meta row.
    pub fn meta(&self, key: &str, value: &str) -> &Self {
        self.conn.execute("INSERT OR REPLACE INTO meta VALUES(?, ?)", params![key, value]).expect("meta");
        self
    }

    /// Adds a zone; its id.
    pub fn zone(&self, name: &str, lang: Option<&str>, has_assetlist: bool) -> i64 {
        self.conn
            .execute("INSERT INTO zone(name, lang, has_assetlist) VALUES(?, ?, ?)", params![name, lang, i64::from(has_assetlist)])
            .expect("zone");
        self.conn.last_insert_rowid()
    }

    /// Adds an asset defined by the given zones (`(zone name, nested)`).
    pub fn asset(&self, engine_type: &str, name: &str, defined_in: &[(&str, bool)]) -> i64 {
        self.conn.execute("INSERT INTO asset(type, name) VALUES(?, ?)", params![engine_type, name]).expect("asset");
        let id = self.conn.last_insert_rowid();
        for (zone, nested) in defined_in {
            let zone_id: i64 = self.conn.query_row("SELECT id FROM zone WHERE name = ?", [zone], |r| r.get(0)).expect("known zone");
            self.conn.execute("INSERT INTO def(asset_id, zone_id, nested) VALUES(?, ?, ?)", params![id, zone_id, i64::from(*nested)]).expect("def");
        }
        id
    }

    /// Adds a sound alias row in a zone's bank.
    pub fn sound(&self, zone: &str, lang: &str, name: &str) {
        let zone_id: i64 = self.conn.query_row("SELECT id FROM zone WHERE name = ?", [zone], |r| r.get(0)).expect("known zone");
        self.conn
            .execute("INSERT INTO sound_alias(zone_id, bank, lang, name) VALUES(?, ?, ?, ?)", params![zone_id, format!("{zone}.{lang}"), lang, name])
            .expect("sound");
    }

    /// Closes the writer so readers see everything (rollback journal, no WAL).
    pub fn finish(self) -> (TempDir, PathBuf) {
        drop(self.conn);
        (self.dir, self.path)
    }
}

/// An index with a small, varied catalogue: names with underscores, a nested definition, a language zone, an
/// always-loaded zone, a hidden mesh, materials under a techset folder.
pub fn catalogue() -> TempDb {
    let db = TempDb::new();
    db.zone("zm_levelcommon", None, true);
    db.zone("core_common", None, true);
    db.zone("zm_zod", None, false);
    db.zone("en_zm_zod", Some("english"), false);
    db.asset("XMODEL", "p7_zm_zod_master_switch", &[("zm_zod", false), ("zm_levelcommon", true)]);
    db.asset("XMODEL", "p7zmzodmasterswitch", &[("zm_zod", false)]);
    db.asset("XMODELMESH", "p7_zm_zod_master_switch_lod0", &[("zm_zod", true)]);
    db.asset("MATERIAL", "mc/mtl_p7_zm_zod_switch", &[("zm_zod", false)]);
    db.asset("MATERIAL", "mc/global_invisible", &[("core_common", false)]);
    db.asset("WEAPON", "ar_standard_zm", &[("zm_levelcommon", false)]);
    db.asset("WEAPON", "ar_standard_upgraded_zm", &[("zm_levelcommon", false), ("zm_zod", false)]);
    db.asset("ATTACHMENT_UNIQUE", "ar_standard_attach", &[("zm_levelcommon", true)]);
    db.asset("XANIMPARTS", "pb_zod_switch_pull", &[("zm_zod", false), ("en_zm_zod", false)]);
    db
}

/// A path as the library wants it.
pub fn path_str(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}
