//! A read-only cache root of stock assets (Stock Library, C# `StockCache`): ToolsGfx cache files that the stock helper
//! (`stocklib cache`) writes from data extracted out of shipped fastfiles, plus one manifest per asset naming it, for
//! assets that have no source files on disk. Laid out like `share\assetconvert\ToolsGfx` so the same folders can be
//! merged into an install for APE / Radiant (the contract is the helper's `docs/cache-contract.md`):
//!
//! ```text
//! <root>\xmeshes\v39\<xmodel_bin stem>\pct100_<hash>.lz4
//! <root>\xbins\v1\<xmodel_bin stem>\<hash>.lz4
//! <root>\images\v20\<settings>\<source file name>_<face>_<hash>.lz4
//! <root>\manifest\<xmodel|material|image>\<name>.json   (GDT-shaped records; their source paths do not exist)
//! ```
//!
//! Lookups reach it only by name, after the install's caches and GDTs: an asset with real sources always wins.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::SystemTime;

use ap_gdt::parse::fold_key;

use super::gdt::{GdtEntry, GdtLookup};
use super::{IMAGE_CACHE_VERSION, XBIN_CACHE_VERSION, XMESH_CACHE_VERSION};

pub struct StockCache {
    root: PathBuf,
    xmesh_cache_dir: PathBuf,
    xbin_cache_dir: PathBuf,
    image_cache_dir: PathBuf,
    manifest_dir: PathBuf,
    manifests: StockManifestLookup,
}

impl StockCache {
    pub fn new(root: &Path) -> StockCache {
        let root = std::path::absolute(root).unwrap_or_else(|_| root.to_path_buf());
        let manifest_dir = root.join("manifest");
        StockCache {
            xmesh_cache_dir: root.join("xmeshes").join(format!("v{XMESH_CACHE_VERSION}")),
            xbin_cache_dir: root.join("xbins").join(format!("v{XBIN_CACHE_VERSION}")),
            image_cache_dir: root.join("images").join(format!("v{IMAGE_CACHE_VERSION}")),
            manifests: StockManifestLookup::new(manifest_dir.clone()),
            manifest_dir,
            root,
        }
    }

    /// `APEX_STOCK_ROOT` when set and present; `None` otherwise.
    pub fn locate() -> Option<StockCache> {
        let root = std::env::var("APEX_STOCK_ROOT").ok()?;
        (!root.trim().is_empty() && Path::new(&root).is_dir()).then(|| StockCache::new(Path::new(&root)))
    }

    /// The `toolsgfx` folder.
    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn xmesh_cache_dir(&self) -> &Path {
        &self.xmesh_cache_dir
    }

    pub fn xbin_cache_dir(&self) -> &Path {
        &self.xbin_cache_dir
    }

    pub fn image_cache_dir(&self) -> &Path {
        &self.image_cache_dir
    }

    pub fn manifest_dir(&self) -> &Path {
        &self.manifest_dir
    }

    /// The manifests as a GDT lookup (the last layer behind the install's GDTs).
    pub fn manifests(&self) -> &StockManifestLookup {
        &self.manifests
    }

    /// The path of an asset's manifest (the file may not exist).
    pub fn manifest_path(&self, type_: &str, name: &str) -> PathBuf {
        self.manifest_dir.join(type_).join(format!("{}.json", StockManifestLookup::file_name(name)))
    }
}

type Parsed = HashMap<String, (SystemTime, Option<GdtEntry>)>;

/// `manifest\<type>\<name>.json` files as GDT entries: `{"type","name","gdf","fields":{...}}`. Looked up on demand (the
/// files appear while the app runs), parsed once per file version.
pub struct StockManifestLookup {
    dir: PathBuf,
    parsed: Mutex<Parsed>,
}

const TYPES: [&str; 3] = ["xmodel", "material", "image"];

impl StockManifestLookup {
    pub fn new(dir: PathBuf) -> StockManifestLookup {
        StockManifestLookup { dir, parsed: Mutex::new(HashMap::new()) }
    }

    /// The file name the helper gives a manifest: characters Windows file names can't hold become `_`.
    pub fn file_name(name: &str) -> String {
        name.chars().map(|c| if matches!(c, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*') || c.is_control() { '_' } else { c }).collect()
    }

    fn lookup(&self, name: &str, type_: &str) -> Option<GdtEntry> {
        let type_ = type_.to_lowercase();
        if !TYPES.contains(&type_.as_str()) || name.is_empty() {
            return None;
        }
        // A material is listed under its techset folder in the fastfiles ("mc/global_invisible"); its record is not.
        let mut name = name;
        if type_ == "material"
            && let Some(slash) = name.find('/')
            && (1..=3).contains(&slash)
        {
            name = &name[slash + 1..];
        }
        let path = self.dir.join(&type_).join(format!("{}.json", Self::file_name(name)));
        let modified = std::fs::metadata(&path).ok().filter(|m| m.is_file())?.modified().ok()?;
        let key = fold_key(&path.to_string_lossy()).into_owned();
        if let Ok(g) = self.parsed.lock()
            && let Some((t, entry)) = g.get(&key)
            && *t == modified
        {
            return entry.clone();
        }
        let entry = read_manifest(&path, name);
        if let Ok(mut g) = self.parsed.lock() {
            g.insert(key, (modified, entry.clone()));
        }
        entry
    }
}

impl GdtLookup for StockManifestLookup {
    fn find(&self, name: &str) -> Option<GdtEntry> {
        TYPES.iter().find_map(|t| self.lookup(name, t))
    }

    fn find_typed(&self, name: &str, type_: &str) -> Option<GdtEntry> {
        self.lookup(name, type_)
    }
}

fn read_manifest(path: &Path, name: &str) -> Option<GdtEntry> {
    // A manifest is written atomically; one that can't be read is not there as far as a preview goes.
    let bytes = std::fs::read(path).ok()?;
    let root: serde_json::Value = serde_json::from_slice(&bytes).ok()?;
    let mut fields = HashMap::new();
    if let Some(serde_json::Value::Object(f)) = root.get("fields") {
        for (k, v) in f {
            let text = match v {
                serde_json::Value::String(s) => s.clone(),
                serde_json::Value::Null => String::new(),
                serde_json::Value::Bool(true) => "True".to_string(),
                serde_json::Value::Bool(false) => "False".to_string(),
                other => other.to_string(),
            };
            fields.insert(k.clone(), text);
        }
    }
    let gdf = root.get("gdf").and_then(|g| g.as_str()).map(str::to_string);
    let entry_name = root.get("name").and_then(|n| n.as_str()).unwrap_or(name).to_string();
    Some(GdtEntry { name: entry_name, gdf, parent: None, fields, source_file: path.to_string_lossy().into_owned() })
}
