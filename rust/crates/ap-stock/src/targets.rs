//! Finds the maps and mods under an install that a stock asset can be copied into: a usermap or a mod with a zone file
//! to link against (C# `StockTargets`).

use std::cmp::Ordering;
use std::path::{Path, PathBuf};

/// A map or mod a stock asset can be copied into.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CloneTarget {
    /// "usermap" or "mod".
    pub kind: String,
    /// The folder's name.
    pub name: String,
    /// What the helper's `map` parameter takes: the usermap's name, or `mods/<mod>`.
    pub argument: String,
}

impl CloneTarget {
    pub fn label(&self) -> String {
        format!("{}  ·  {}", self.name, if self.kind == "mod" { "mod" } else { "map" })
    }

    /// The key kept in the settings to offer the same target first next time.
    pub fn key(&self) -> String {
        format!("{}:{}", self.kind, self.name)
    }
}

/// The targets of `bo3_root`: the preferred one first (by key, ignoring case), then maps before mods, then by name.
pub fn enumerate(bo3_root: Option<&Path>, preferred_key: Option<&str>) -> Vec<CloneTarget> {
    let Some(root) = bo3_root else {
        return Vec::new();
    };
    let mut list = Vec::new();
    for dir in folders(&root.join("usermaps")) {
        let Some(name) = dir.file_name().map(|n| n.to_string_lossy().into_owned()) else {
            continue;
        };
        if dir.join("zone_source").join(format!("{name}.zone")).is_file() {
            list.push(CloneTarget { kind: "usermap".to_owned(), argument: name.clone(), name });
        }
    }
    for dir in folders(&root.join("mods")) {
        let Some(name) = dir.file_name().map(|n| n.to_string_lossy().into_owned()) else {
            continue;
        };
        if has_zone_file(&dir.join("zone_source")) {
            list.push(CloneTarget { kind: "mod".to_owned(), argument: format!("mods/{name}"), name });
        }
    }
    list.sort_by(|a, b| {
        let preferred = |t: &CloneTarget| preferred_key.is_some_and(|k| t.key().eq_ignore_ascii_case(k));
        (!preferred(a))
            .cmp(&!preferred(b))
            .then((a.kind != "usermap").cmp(&(b.kind != "usermap")))
            .then_with(|| compare_names(&a.name, &b.name))
    });
    list
}

fn compare_names(a: &str, b: &str) -> Ordering {
    a.to_uppercase().encode_utf16().cmp(b.to_uppercase().encode_utf16())
}

fn has_zone_file(dir: &Path) -> bool {
    std::fs::read_dir(dir).is_ok_and(|entries| {
        entries.flatten().any(|e| e.path().extension().is_some_and(|x| x.eq_ignore_ascii_case("zone")) && e.path().is_file())
    })
}

/// The sub-folders of `dir`; none when it is missing or can't be read.
fn folders(dir: &Path) -> Vec<PathBuf> {
    std::fs::read_dir(dir).map(|entries| entries.flatten().map(|e| e.path()).filter(|p| p.is_dir()).collect()).unwrap_or_default()
}
