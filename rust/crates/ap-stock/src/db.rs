//! `stock.db` (docs/schema.md of the stock helper) opened read-only. Nothing here holds a transaction: every call opens
//! its own connection, runs its statements to the end and closes it, so the helper's refresh (which waits for open
//! readers for up to 30 s before it commits) is never kept waiting by Apex.

mod search;

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use rusqlite::{Connection, OpenFlags, OptionalExtension, params_from_iter, types::Value};

pub use search::{LocalOverrides, StockHit, StockQuery, StockResult, StockSearchState, escape_like};

use crate::sync::lock;
use crate::types::{self, HIDDEN_ENGINE_TYPE};

/// The stock.db schema this Apex reads (docs/schema.md of the helper: version 1; minors only add tables).
pub const SCHEMA_VERSION: i64 = 1;

/// How long a read waits for a lock. Some reads run where a window is waiting (shipped-name checks, a stock tab's
/// header), and a refresh that cannot rename the new index into place copies it in under a write lock for as long as
/// the copy takes. Failing fast lets those reads answer "not known" instead of freezing for SQLite's default 30 s.
pub const BUSY_TIMEOUT: Duration = Duration::from_secs(2);

/// Why a database read did not return.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum DbError {
    /// SQLite could not read the file or a table; the text is Microsoft.Data.Sqlite's wording
    /// (`SQLite Error 26: 'file is not a database'.`).
    #[error("{0}")]
    Unreadable(String),
    /// The caller's cancel token fired and the running statement was interrupted.
    #[error("The operation was canceled.")]
    Cancelled,
}

impl From<rusqlite::Error> for DbError {
    fn from(e: rusqlite::Error) -> Self {
        DbError::Unreadable(sqlite_message(&e))
    }
}

/// `SQLite Error <code>: '<message>'.`, as 0.4.4's SQLite provider worded a failure (the stock views embed it).
pub(crate) fn sqlite_message(e: &rusqlite::Error) -> String {
    match e {
        rusqlite::Error::SqliteFailure(err, message) => {
            let code = err.extended_code & 0xff;
            let text = message.clone().unwrap_or_else(|| err.to_string());
            format!("SQLite Error {code}: '{text}'.")
        }
        other => other.to_string(),
    }
}

/// What the index says about itself.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StockMeta {
    pub install_path: String,
    /// Unix seconds of the last write.
    pub built_at: i64,
    pub zones: i32,
    pub assets: i64,
    pub reader_version: String,
}

/// The zones every map of their mode loads (those with an asset list: core_*, zm_levelcommon, mp_common, ...),
/// compared ignoring case.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AlwaysLoaded(HashSet<String>);

impl AlwaysLoaded {
    pub fn contains(&self, zone: &str) -> bool {
        self.0.contains(&zone.to_lowercase())
    }

    pub fn len(&self) -> usize {
        self.0.len()
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

/// `stock.db`, read-only. One per index: a refreshed index is a new `StockDb`, so what this one cached (engine types,
/// material folders, shipped-name answers, the asset count) is forgotten with it.
#[derive(Debug)]
pub struct StockDb {
    path: PathBuf,
    engine_types: Mutex<Option<Arc<Vec<String>>>>,
    material_folders: Mutex<Option<Arc<Vec<String>>>>,
    always_loaded: Mutex<Option<AlwaysLoaded>>,
    asset_count: Mutex<Option<usize>>,
    shipped: Mutex<HashMap<String, bool>>,
}

impl StockDb {
    pub fn new(path: impl Into<PathBuf>) -> Self {
        Self {
            path: path.into(),
            engine_types: Mutex::default(),
            material_folders: Mutex::default(),
            always_loaded: Mutex::default(),
            asset_count: Mutex::default(),
            shipped: Mutex::default(),
        }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn exists(&self) -> bool {
        self.path.is_file()
    }

    /// A new connection: read-only, no pooling, a short busy wait.
    pub(crate) fn open(&self) -> Result<Connection, DbError> {
        let connection = Connection::open_with_flags(&self.path, OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX)?;
        connection.busy_timeout(BUSY_TIMEOUT)?;
        Ok(connection)
    }

    /// Why this index can't be used, in a sentence for the stock views, or None when it can: a `meta.schema_version`
    /// other than [`SCHEMA_VERSION`] (an index from a newer or older Stock Library), or a file SQLite can't read
    /// (damaged, not a database). A missing file is no problem here: it just isn't built yet. Only stock features are
    /// turned off by it; local assets never read stock.db.
    pub fn schema_problem(&self) -> Option<String> {
        if !self.exists() {
            return None;
        }
        match self.schema_problem_inner() {
            Ok(problem) => problem,
            Err(e) => Some(format!("The stock index can't be read ({}). Rebuild it from Components.", e.to_string().trim_end_matches('.'))),
        }
    }

    fn schema_problem_inner(&self) -> Result<Option<String>, DbError> {
        let db = self.open()?;
        let value: Option<String> = db
            .query_row("SELECT value FROM meta WHERE key = 'schema_version'", [], |r| r.get::<_, Option<String>>(0))
            .optional()?
            .flatten();
        let Some(version) = value.as_deref().and_then(|v| v.trim().parse::<i64>().ok()) else {
            return Ok(Some("The stock index doesn't say which schema it has. Rebuild it from Components.".to_owned()));
        };
        if version > SCHEMA_VERSION {
            return Ok(Some(format!(
                "The stock index was made by a newer Stock Library (schema {version}); this Apex reads schema {SCHEMA_VERSION}. Update Apex to use it."
            )));
        }
        if version < SCHEMA_VERSION {
            return Ok(Some(format!("The stock index is from an older Stock Library (schema {version}). Rebuild it from Components.")));
        }
        db.query_row("SELECT 1 FROM asset LIMIT 1", [], |_| Ok(())).optional()?;
        Ok(None)
    }

    /// The index's meta rows and zone count; None when there is no usable database yet.
    pub fn meta(&self) -> Option<StockMeta> {
        if !self.exists() {
            return None;
        }
        self.meta_inner().ok()
    }

    fn meta_inner(&self) -> Result<StockMeta, DbError> {
        let db = self.open()?;
        let mut meta: HashMap<String, String> = HashMap::new();
        let mut statement = db.prepare("SELECT key, value FROM meta")?;
        let rows = statement.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, Option<String>>(1)?.unwrap_or_default())))?;
        for row in rows {
            let (key, value) = row?;
            meta.insert(key.to_lowercase(), value);
        }
        let zones: i64 = db.query_row("SELECT COUNT(*) FROM zone", [], |r| r.get(0))?;
        let assets: i64 = db.query_row("SELECT COUNT(*) FROM asset", [], |r| r.get(0))?;
        let get = |key: &str| meta.get(key).cloned().unwrap_or_default();
        Ok(StockMeta {
            install_path: get("install_path"),
            built_at: get("built_at").trim().parse().unwrap_or(0),
            zones: i32::try_from(zones).unwrap_or(i32::MAX),
            assets,
            reader_version: get("reader_version"),
        })
    }

    /// Every engine type the index holds.
    pub fn engine_types(&self) -> Result<Arc<Vec<String>>, DbError> {
        if let Some(known) = lock(&self.engine_types).clone() {
            return Ok(known);
        }
        let db = self.open()?;
        let list = Arc::new(strings(&db, "SELECT DISTINCT type FROM asset", &[])?);
        *lock(&self.engine_types) = Some(Arc::clone(&list));
        Ok(list)
    }

    /// The zones every map of their mode loads (the ones with an asset list: core_*, zm_levelcommon, mp_common, ...).
    pub fn always_loaded_zones(&self) -> Result<AlwaysLoaded, DbError> {
        if let Some(known) = lock(&self.always_loaded).clone() {
            return Ok(known);
        }
        let db = self.open()?;
        let set = strings(&db, "SELECT name FROM zone WHERE has_assetlist = 1 AND lang IS NULL", &[])?;
        let loaded = AlwaysLoaded(set.into_iter().map(|z| z.to_lowercase()).collect());
        *lock(&self.always_loaded) = Some(loaded.clone());
        Ok(loaded)
    }

    /// The zones that define sound aliases and the bank languages there are (the sound view's filters); empty when the
    /// index has no sound tables yet. A failure part way keeps what was read before it, as 0.4.4 did.
    pub fn sound_filters(&self) -> (Vec<String>, Vec<String>) {
        let mut zones = Vec::new();
        let mut langs = Vec::new();
        let Ok(db) = self.open() else {
            return (zones, langs);
        };
        match strings(&db, "SELECT DISTINCT z.name FROM sound_alias s JOIN zone z ON z.id = s.zone_id ORDER BY z.name COLLATE NOCASE", &[]) {
            Ok(found) => zones = found,
            Err(_) => return (zones, langs),
        }
        if let Ok(found) = strings(&db, "SELECT DISTINCT lang FROM sound_alias ORDER BY lang", &[]) {
            langs = found;
        }
        (zones, langs)
    }

    /// How many assets of every kind the index holds (without the hidden LOD meshes). Counted once: a full scan
    /// (~30 ms on the 460k-row index) that every search used to ask again.
    pub fn asset_count(&self) -> Result<usize, DbError> {
        if let Some(known) = *lock(&self.asset_count) {
            return Ok(known);
        }
        let db = self.open()?;
        let count: i64 = db.query_row(&format!("SELECT COUNT(*) FROM asset WHERE type <> '{HIDDEN_ENGINE_TYPE}'"), [], |r| r.get(0))?;
        let count = usize::try_from(count).unwrap_or(0);
        *lock(&self.asset_count) = Some(count);
        Ok(count)
    }

    /// The techset folders materials are listed under ("mc/", "mcs/", ...), read once.
    fn material_folders(&self, db: &Connection) -> Result<Arc<Vec<String>>, DbError> {
        if let Some(known) = lock(&self.material_folders).clone() {
            return Ok(known);
        }
        let list = Arc::new(strings(
            db,
            "SELECT DISTINCT substr(name, 1, instr(name, '/')) FROM asset WHERE type = 'MATERIAL' AND instr(name, '/') > 0",
            &[],
        )?);
        *lock(&self.material_folders) = Some(Arc::clone(&list));
        Ok(list)
    }

    /// The names among `names` that the index also holds as an asset of `kind` (a local asset hiding a stock one),
    /// lower-cased. Every name is checked: there is no cap on how many (`ap_lib_fix_every_local_name_is_checked`).
    pub fn names_of_kind(&self, kind: &str, names: &[String]) -> Result<HashSet<String>, DbError> {
        let mut found = HashSet::new();
        let engine = self.engine_types()?;
        let types = types::engine_types_of_kind(kind, &engine);
        if types.is_empty() || names.is_empty() {
            return Ok(found);
        }
        let db = self.open()?;
        let is_material = types.contains(&"MATERIAL");
        let folders = if is_material { self.material_folders(&db)? } else { Arc::default() };
        for chunk in names.chunks(150) {
            let mut candidates: Vec<&str> = Vec::new();
            let mut owned: Vec<String> = Vec::new();
            for n in chunk {
                candidates.push(n);
                for f in folders.iter() {
                    owned.push(format!("{f}{n}"));
                }
            }
            candidates.extend(owned.iter().map(String::as_str));
            let sql = format!(
                "SELECT name FROM asset WHERE type IN ({}) AND name IN ({})",
                placeholders(types.len()),
                placeholders(candidates.len())
            );
            let params = types.iter().map(|t| Value::Text((*t).to_owned())).chain(candidates.iter().map(|c| Value::Text((*c).to_owned())));
            let mut statement = db.prepare(&sql)?;
            let rows = statement.query_map(params_from_iter(params), |r| r.get::<_, String>(0))?;
            for row in rows {
                let name = row?;
                found.insert(types::bare_name(if is_material { "MATERIAL" } else { "" }, &name).to_lowercase());
            }
        }
        Ok(found)
    }

    // ── Shipped-name checks ─────────────────────────────────────────────────

    /// True when the game ships a `type` (a GDT type) named `name` in a zone that every map loads (a zone with an
    /// asset list: core_*, the common zones): a reference to it links without any GDT. A database that can't answer
    /// says false and is not remembered.
    pub fn ships(&self, type_: &str, name: &str) -> bool {
        if name.is_empty() {
            return false;
        }
        let kind = types::kind_of_apex(type_);
        let key = format!("{kind}\0{name}").to_lowercase();
        if let Some(known) = lock(&self.shipped).get(&key) {
            return *known;
        }
        let Ok(result) = self.ships_uncached(&kind, name) else {
            return false;
        };
        lock(&self.shipped).insert(key, result);
        result
    }

    fn ships_uncached(&self, kind: &str, name: &str) -> Result<bool, DbError> {
        let engine = self.engine_types()?;
        let types = types::engine_types_of_kind(kind, &engine);
        if types.is_empty() {
            return Ok(false);
        }
        let db = self.open()?;
        let mut candidates = vec![name.to_owned()];
        if types.contains(&"MATERIAL") {
            candidates.extend(self.material_folders(&db)?.iter().map(|f| format!("{f}{name}")));
        }
        let sql = format!(
            "SELECT 1 FROM asset a JOIN def d ON d.asset_id = a.id JOIN zone z ON z.id = d.zone_id WHERE a.type IN ({}) AND a.name IN ({}) AND z.has_assetlist = 1 LIMIT 1",
            placeholders(types.len()),
            placeholders(candidates.len())
        );
        let params = types.iter().map(|t| Value::Text((*t).to_owned())).chain(candidates.into_iter().map(Value::Text));
        Ok(db.query_row(&sql, params_from_iter(params), |_| Ok(())).optional()?.is_some())
    }

    /// The stock asset of a GDT type (or any of `kinds` when the type is empty) and a name as a GDT writes it (a
    /// material without its techset folder); None when the index holds none. The first kind that has it wins.
    pub fn find(&self, type_: &str, name: &str, kinds: &[String]) -> Result<Option<StockHit>, DbError> {
        if name.is_empty() {
            return Ok(None);
        }
        let wanted: Vec<String> = if type_.is_empty() { kinds.to_vec() } else { vec![types::kind_of_apex(type_)] };
        let engine = self.engine_types()?;
        let db = self.open()?;
        for kind in &wanted {
            for engine_type in types::engine_types_of_kind(kind, &engine) {
                let mut candidates = vec![name.to_owned()];
                if engine_type == "MATERIAL" {
                    candidates.extend(self.material_folders(&db)?.iter().map(|f| format!("{f}{name}")));
                }
                for candidate in candidates {
                    let zones = search::zones_of(&db, engine_type, &candidate)?;
                    if !zones.is_empty() {
                        return Ok(Some(StockHit { engine_type: engine_type.to_owned(), name: candidate, zones }));
                    }
                }
            }
        }
        Ok(None)
    }

    /// The zones that define one asset (the same order as in a search).
    pub fn zones_of(&self, engine_type: &str, name: &str) -> Result<Vec<String>, DbError> {
        let db = self.open()?;
        search::zones_of(&db, engine_type, name)
    }
}

/// `?,?,?` for `n` parameters.
pub(crate) fn placeholders(n: usize) -> String {
    vec!["?"; n].join(",")
}

fn strings(db: &Connection, sql: &str, params: &[Value]) -> Result<Vec<String>, DbError> {
    let mut statement = db.prepare(sql)?;
    let rows = statement.query_map(params_from_iter(params.iter()), |r| r.get::<_, String>(0))?;
    let mut list = Vec::new();
    for row in rows {
        list.push(row?);
    }
    Ok(list)
}
