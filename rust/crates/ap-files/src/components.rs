//! The Mod Tools component registry (C# `Services/Components/ComponentRegistry.cs`, AP-DATA-38, AP-DATA-39): how every
//! BO3 Mod Tools product names an install, and the notes the products leave for each other,
//! `%LOCALAPPDATA%\BO3ModTools\components\<install hash>\<id>.json`, one file per component, written by the component
//! itself (stocklib docs/status.md). Apex reads it directly, so a Dragon feature never needs the Stock Library.
//!
//! The format is shared with Blackbird (`bb-updates`, BB-COMP-01/02), stocklib and Dragon, and is read here exactly as
//! 0.4.4 reads it. Apex 0.4.4 never writes an entry of its own (Blackbird writes `blackbird.json`), and neither does
//! this port.
//!
//! The install hash is the one stocklib (`src\db.rs`) and Dragon (`src\stock.rs`) use. It differs from Blackbird's
//! only for a UNC install: Blackbird drops Rust's `UNC\` form, Apex keeps it, as stocklib does.
//!
//! The environment is read once, in [`ComponentRegistry::from_system`]. `APEX_DATA_DIR` (new in the port) moves the
//! whole `BO3ModTools` folder into itself, so development runs read and write nothing real.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use serde_json::Value;

use crate::settings::DataEnv;
use crate::text::{cmp_ignore_case, full_path};

/// Replaces the `components` folder (checks).
pub const COMPONENTS_DIR_VARIABLE: &str = "BO3MODTOOLS_COMPONENTS_DIR";

/// Dragon's registry entry.
pub const DRAGON_ID: &str = "dragon";
/// Dragon's decimator capability.
pub const AUTO_LOD_CAPABILITY: &str = "auto-lod";

// ── The install's name ──────────────────────────────────────────────────────────────────────────────────────────────

/// FNV-1a 64 (16 hex digits) of an install path that is already canonical: lower-cased, `/` as `\`, without a
/// trailing `\`. Nothing here touches the disk.
#[must_use]
pub fn hash_canonical(canonical: &str) -> String {
    // `ToLowerInvariant` maps one character to one; a character whose lower case is several is left as it is.
    let lowered: String = canonical
        .chars()
        .map(|c| {
            let mut lower = c.to_lowercase();
            match (lower.next(), lower.next()) {
                (Some(l), None) => l,
                _ => c,
            }
        })
        .map(|c| if c == '/' { '\\' } else { c })
        .collect();
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in lowered.trim_end_matches('\\').bytes() {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(0x0100_0000_01b3);
    }
    format!("{hash:016x}")
}

/// The install path as stocklib and Dragon store and hash it (Rust `std::fs::canonicalize`): the final path Windows
/// resolves the folder to (junctions, symbolic links and `subst` drives followed, 8.3 names expanded, the real case),
/// without the `\\?\` prefix. A folder that can't be resolved (missing, no access) is used as given, made absolute.
#[must_use]
pub fn canonical(install_path: &str) -> String {
    let Some(full) = full_path(install_path) else { return install_path.to_owned() };
    let resolved = if full.is_dir() { fs::canonicalize(&full).unwrap_or_else(|_| full.clone()) } else { full };
    let text = resolved.to_string_lossy().into_owned();
    text.strip_prefix(r"\\?\").map_or(text.clone(), str::to_owned)
}

/// The hash that names an install's folders: [`hash_canonical`] of [`canonical`], so a junction, a `subst` drive or an
/// 8.3 name reaches the same folders as the real path.
#[must_use]
pub fn install_hash(install_path: &str) -> String {
    hash_canonical(&canonical(install_path))
}

// ── The registry ────────────────────────────────────────────────────────────────────────────────────────────────────

/// One registry entry as listed. `current`: the entry still describes the file on disk.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RegisteredComponent {
    pub id: String,
    pub version: String,
    pub path: String,
    /// `path` exists, and `exe_size` / `exe_mtime` match when the entry gives them.
    pub current: bool,
    pub capabilities: Vec<String>,
}

/// Dragon's `auto-lod` capability: the decimator its auto LODs use. `algo` is the name for
/// `ap_render_data::hashing::AutoLodAlgo::new`, already checked to be one it accepts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DragonAutoLod {
    pub exe: String,
    pub version: String,
    pub algo: String,
    /// Sources with fewer faces than this get the stock decimator from Dragon too; 0: every auto LOD is `algo`'s.
    pub gate_faces: u32,
}

/// Where the registry's `components` folder is, and what reads it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ComponentRegistry {
    root: PathBuf,
}

impl ComponentRegistry {
    /// A registry in `components_dir_override`, else in `<mod_tools_data>\components`. `None` when neither is known.
    #[must_use]
    pub fn new(components_dir_override: Option<&Path>, mod_tools_data: Option<&Path>) -> Option<Self> {
        let root = match (components_dir_override, mod_tools_data) {
            (Some(dir), _) => dir.to_owned(),
            (None, Some(data)) => data.join("components"),
            (None, None) => return None,
        };
        Some(Self { root })
    }

    /// From the process environment, the only place in this module that reads it: `BO3MODTOOLS_COMPONENTS_DIR`, else
    /// `<APEX_DATA_DIR>\BO3ModTools\components`, else `%LOCALAPPDATA%\BO3ModTools\components`. The `LOCALAPPDATA`
    /// variable wins over the shell folder, as it does for the Rust tools, so a process pointed at a temp
    /// `LOCALAPPDATA` reads and writes nothing real.
    #[must_use]
    pub fn from_system() -> Option<Self> {
        let components = std::env::var_os(COMPONENTS_DIR_VARIABLE).filter(|v| !v.is_empty()).map(PathBuf::from);
        Self::new(components.as_deref(), DataEnv::from_system().mod_tools_data().as_deref())
    }

    /// The `components` folder (all installs).
    #[must_use]
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// The folder of one install's entries.
    #[must_use]
    pub fn install_folder(&self, install_path: &str) -> PathBuf {
        self.root.join(install_hash(install_path))
    }

    /// The file of the entry `id` of an install.
    #[must_use]
    pub fn entry_path(&self, install_path: &str, id: &str) -> PathBuf {
        self.install_folder(install_path).join(format!("{id}.json"))
    }

    /// Every entry of the install, read as it stands, ordinal by file name ignoring case. Unreadable entries are
    /// skipped. Empty for no install.
    #[must_use]
    pub fn list(&self, install_path: Option<&str>) -> Vec<RegisteredComponent> {
        let Some(install) = install_path.filter(|p| !p.trim().is_empty()) else { return Vec::new() };
        let Ok(entries) = fs::read_dir(self.install_folder(install)) else { return Vec::new() };
        let mut files: Vec<PathBuf> = entries
            .filter_map(Result::ok)
            .map(|e| e.path())
            .filter(|p| p.extension().is_some_and(|x| x.eq_ignore_ascii_case("json")) && p.is_file())
            .collect();
        files.sort_by(|a, b| cmp_ignore_case(&a.to_string_lossy(), &b.to_string_lossy()));
        files
            .iter()
            .filter_map(|file| {
                let source = read_text(file)?;
                let entry: Value = serde_json::from_str(&source).ok()?;
                entry.is_object().then_some(())?;
                let id = match text(&entry, "id") {
                    "" => file.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default(),
                    named => named.to_owned(),
                };
                let path = text(&entry, "path");
                Some(RegisteredComponent {
                    id,
                    version: text(&entry, "version").to_owned(),
                    path: path.to_owned(),
                    current: !path.is_empty() && is_current(&entry, path),
                    capabilities: capabilities(&entry, &source),
                })
            })
            .collect()
    }

    /// The entry `<id>.json` of an install, parsed; `None` when it is missing, unreadable, or `id` would leave the
    /// install's folder.
    #[must_use]
    pub fn read(&self, install_path: &str, id: &str) -> Option<Value> {
        if id.is_empty() || id.contains(['/', '\\']) || id.contains("..") {
            return None;
        }
        read_json(&self.entry_path(install_path, id))
    }

    /// Dragon's auto LOD when the install has a Dragon that offers it (see [`parse_auto_lod`]).
    #[must_use]
    pub fn dragon_auto_lod(&self, install_path: Option<&str>) -> Option<DragonAutoLod> {
        let install = install_path.filter(|p| !p.trim().is_empty())?;
        parse_auto_lod(&self.read(install, DRAGON_ID)?)
    }
}

/// Reads a file as `File.ReadAllText` does: a byte order mark skipped, bad UTF-8 replaced.
fn read_text(path: &Path) -> Option<String> {
    let bytes = fs::read(path).ok()?;
    let text = String::from_utf8_lossy(&bytes);
    Some(text.strip_prefix('\u{feff}').unwrap_or(&text).to_owned())
}

/// A file parsed as JSON.
fn read_json(path: &Path) -> Option<Value> {
    serde_json::from_str(&read_text(path)?).ok()
}

/// A string property of an object; empty when it is missing, not a string, or `entry` is not an object.
fn text<'a>(entry: &'a Value, key: &str) -> &'a str {
    entry.get(key).and_then(Value::as_str).unwrap_or("")
}

/// The capability names, whichever shape the entry gives them: an object keyed by capability, or a list of names or
/// of `{"id": ...}` / `{"name": ...}` objects. `source` is the entry's text: an object's keys come back in file
/// order, as `EnumerateObject` gives them (a parsed `Value` would sort them).
fn capabilities(entry: &Value, source: &str) -> Vec<String> {
    match entry.get("capabilities") {
        Some(Value::Object(_)) => {
            serde_json::from_str::<CapabilityKeys>(source).map(|c| c.capabilities.0).unwrap_or_default()
        }
        Some(Value::Array(list)) => list
            .iter()
            .map(|c| match c {
                Value::String(name) => name.as_str(),
                other => match text(other, "id") {
                    "" => text(other, "name"),
                    id => id,
                },
            })
            .filter(|name| !name.is_empty())
            .map(str::to_owned)
            .collect(),
        _ => Vec::new(),
    }
}

/// Just the `capabilities` object's keys, in file order.
#[derive(serde::Deserialize)]
struct CapabilityKeys {
    capabilities: KeyOrder,
}

struct KeyOrder(Vec<String>);

impl<'de> serde::Deserialize<'de> for KeyOrder {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct Keys;
        impl<'de> serde::de::Visitor<'de> for Keys {
            type Value = KeyOrder;

            fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str("an object")
            }

            fn visit_map<A: serde::de::MapAccess<'de>>(self, mut map: A) -> Result<KeyOrder, A::Error> {
                let mut keys = Vec::new();
                while let Some((key, _)) = map.next_entry::<String, serde::de::IgnoredAny>()? {
                    keys.push(key);
                }
                Ok(KeyOrder(keys))
            }
        }
        deserializer.deserialize_map(Keys)
    }
}

/// Whether the entry still describes the file at `exe`: it exists, and `exe_size` / `exe_mtime` (unix seconds) match
/// when the entry gives them as whole numbers. An entry left by a Dragon that was replaced or removed since its last
/// link is not current.
#[must_use]
pub fn is_current(entry: &Value, exe: &str) -> bool {
    let Ok(meta) = fs::metadata(exe) else { return false };
    if !meta.is_file() {
        return false;
    }
    if entry.get("exe_size").and_then(Value::as_i64).is_some_and(|size| u64::try_from(size).ok() != Some(meta.len())) {
        return false;
    }
    if let Some(seconds) = entry.get("exe_mtime").and_then(Value::as_i64) {
        let modified = meta.modified().ok().map(|t| match t.duration_since(UNIX_EPOCH) {
            Ok(after) => i64::try_from(after.as_secs()).unwrap_or(i64::MAX),
            Err(before) => {
                let before = before.duration();
                -i64::try_from(before.as_secs()).unwrap_or(i64::MAX) - i64::from(before.subsec_nanos() > 0)
            }
        });
        if modified != Some(seconds) {
            return false;
        }
    }
    true
}

/// Dragon's auto LOD from its entry `dragon.json`, trusted only when its `path` exists and, when the entry gives
/// them, `exe_size` / `exe_mtime` match the file ([`is_current`]). `None` for no Dragon, a stale entry, no `auto-lod`
/// capability, `"stock"` (Dragon decimates as the stock tools do, so APE's own caches already show its LODs), or an
/// algorithm name that could escape a path.
#[must_use]
pub fn parse_auto_lod(entry: &Value) -> Option<DragonAutoLod> {
    if !entry.is_object() {
        return None;
    }
    let exe = text(entry, "path");
    if exe.is_empty() || !is_current(entry, exe) {
        return None;
    }
    let capability = find_auto_lod(entry)?;
    let algo = text(capability, "algo");
    if algo.is_empty() || algo == "stock" || !valid_algo_name(algo) {
        return None;
    }
    let gate_faces = capability
        .get("gate_faces")
        .and_then(Value::as_i64)
        .and_then(|n| i32::try_from(n).ok())
        .and_then(|n| u32::try_from(n).ok())
        .unwrap_or(0);
    Some(DragonAutoLod {
        exe: exe.to_owned(),
        version: text(entry, "version").to_owned(),
        algo: algo.to_owned(),
        gate_faces,
    })
}

/// Printable ASCII with none of `\ / : * ? " < > |` (`AutoLodAlgo`'s rule), and not blank.
fn valid_algo_name(name: &str) -> bool {
    !name.trim().is_empty()
        && !name.chars().any(|c| {
            u32::from(c) > 0x7e || c <= ' ' || matches!(c, '\\' | '/' | ':' | '*' | '?' | '"' | '<' | '>' | '|')
        })
}

/// The `auto-lod` capability's details, wherever the entry puts them: `capabilities` as a list of names with the
/// details in a top-level `auto_lod` / `auto-lod` object, a list holding `{"id": "auto-lod", ...}`, or an object keyed
/// by capability. `None` when Dragon does not list it.
fn find_auto_lod(entry: &Value) -> Option<&Value> {
    match entry.get("capabilities")? {
        Value::Object(map) => map.get(AUTO_LOD_CAPABILITY),
        Value::Array(list) => {
            for c in list {
                if c.as_str() == Some(AUTO_LOD_CAPABILITY) {
                    return ["auto_lod", AUTO_LOD_CAPABILITY]
                        .iter()
                        .find_map(|key| entry.get(*key).filter(|v| v.is_object()));
                }
                if c.is_object() && (text(c, "id") == AUTO_LOD_CAPABILITY || text(c, "name") == AUTO_LOD_CAPABILITY) {
                    return Some(c);
                }
            }
            None
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests;
