//! What the install has and what each Stock Library feature may therefore do: the helper's `status` answer
//! (docs/status.md of the helper). Apex asks the helper (it knows the registry, the disk and Dragon's capabilities) and
//! only shows the verdicts.

use serde_json::Value;

use crate::json::{array, boolean, int, long, object, str, strings};

/// One feature's verdict: may it be offered, and if not why and what fixes it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StockVerdict {
    pub ok: bool,
    pub reason: String,
    pub fix: String,
    pub warnings: Vec<String>,
}

impl StockVerdict {
    pub fn off(reason: impl Into<String>, fix: impl Into<String>) -> Self {
        Self { ok: false, reason: reason.into(), fix: fix.into(), warnings: Vec::new() }
    }

    /// "Reason. Fix." as one line for a note; empty when the verdict is ok.
    pub fn note(&self) -> String {
        if self.ok {
            return String::new();
        }
        let reason = self.reason.trim_end();
        if self.fix.is_empty() { reason.to_owned() } else { format!("{reason} {}.", self.fix.trim_end_matches('.')) }
    }

    fn parse(e: &Value) -> Self {
        Self { ok: boolean(e, "ok"), reason: str(e, "reason"), fix: str(e, "fix"), warnings: strings(e, "warnings") }
    }
}

/// A component of the install that wrote a registry entry (Ultrasound, ...), passed through by the helper.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StockOtherComponent {
    pub id: String,
    pub version: String,
    pub path: String,
}

/// The helper's `status` answer, or what stands in for one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StockStatus {
    /// The helper answered (false: not asked yet, or it could not).
    pub known: bool,
    pub browse: StockVerdict,
    pub clone: StockVerdict,
    pub radiant: StockVerdict,
    pub use_directly: StockVerdict,
    pub install: String,

    // stock.db
    pub index_exists: bool,
    pub assets: i64,
    pub indexing: bool,

    // the helper itself
    pub stocklib_version: String,
    pub protocol: i32,

    // Dragon
    pub dragon_present: bool,
    pub dragon_version: String,
    pub dragon_path: String,
    pub dragon_capabilities: Vec<String>,

    // Blackbird
    /// "blackbird.json" when Blackbird reported itself, else "settings" (it has not written an entry).
    pub blackbird_source: String,
    pub blackbird_version: String,
    pub blackbird_settings_found: bool,

    // Radiant
    pub radiant_plugin_present: bool,
    pub radiant_plugin_path: String,

    pub others: Vec<StockOtherComponent>,
}

impl StockStatus {
    /// No answer: every feature is off for `reason`, with `fix` as the way out.
    pub fn unknown(reason: &str, fix: &str) -> Self {
        let off = StockVerdict::off(reason, fix);
        Self {
            known: false,
            browse: off.clone(),
            clone: off.clone(),
            radiant: off.clone(),
            use_directly: off,
            install: String::new(),
            index_exists: false,
            assets: 0,
            indexing: false,
            stocklib_version: String::new(),
            protocol: 0,
            dragon_present: false,
            dragon_version: String::new(),
            dragon_path: String::new(),
            dragon_capabilities: Vec::new(),
            blackbird_source: String::new(),
            blackbird_version: String::new(),
            blackbird_settings_found: false,
            radiant_plugin_present: false,
            radiant_plugin_path: String::new(),
            others: Vec::new(),
        }
    }

    /// Reads a `status` answer. Like 0.4.4 it never fails: a field that is missing is empty. Whether Blackbird's
    /// settings file exists is looked up on disk.
    pub fn parse(e: &Value) -> Self {
        Self::parse_with(e, |path| std::path::Path::new(path).is_file())
    }

    /// [`StockStatus::parse`] with the existence check of Blackbird's settings file given, so no disk is needed.
    pub fn parse_with(e: &Value, file_exists: impl Fn(&str) -> bool) -> Self {
        let verdicts = object(e, "verdicts");
        let components = object(e, "components");
        let stocklib = object(components, "stocklib");
        let dragon = object(components, "dragon");
        let blackbird = object(components, "blackbird");
        let entry = object(blackbird, "entry");
        let plugin = object(components, "radiant_plugin");
        let db = object(e, "stock_db");
        let settings_path = str(blackbird, "settings_path");
        let mut unknown = Self::unknown("", "");
        unknown.known = verdicts.is_object();
        unknown.browse = StockVerdict::parse(object(verdicts, "browse"));
        unknown.clone = StockVerdict::parse(object(verdicts, "clone"));
        unknown.radiant = StockVerdict::parse(object(verdicts, "radiant"));
        unknown.use_directly = StockVerdict::parse(object(verdicts, "use_directly"));
        unknown.install = str(e, "install");
        unknown.index_exists = boolean(db, "exists");
        unknown.assets = long(e, "assets");
        unknown.indexing = boolean(e, "indexing");
        unknown.stocklib_version = str(stocklib, "version");
        unknown.protocol = int(stocklib, "protocol");
        unknown.dragon_present = boolean(dragon, "present");
        unknown.dragon_version = str(dragon, "version");
        unknown.dragon_path = str(dragon, "path");
        unknown.dragon_capabilities = strings(dragon, "capabilities");
        unknown.blackbird_source = str(blackbird, "source");
        unknown.blackbird_version = str(entry, "version");
        unknown.blackbird_settings_found = !settings_path.is_empty() && file_exists(&settings_path);
        unknown.radiant_plugin_present = boolean(plugin, "present");
        unknown.radiant_plugin_path = str(plugin, "path");
        unknown.others = array(components, "others")
            .iter()
            .map(|x| StockOtherComponent { id: str(x, "id"), version: str(x, "version"), path: str(x, "path") })
            .filter(|x| !x.id.is_empty())
            .collect();
        unknown
    }
}
