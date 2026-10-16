//! The install's GDTs as an asset lookup (C# `GdtIndex`, `LayeredGdtLookup`): `source_data` and `model_export`, with
//! `texture_assets`, `art_assets` and `xanim_export` behind them (APE resolves through gdtdb, which covers those too).
//! The editor hands in its own lookup instead, so unsaved edits preview.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock, PoisonError};

use ap_gdt::encoding::GdtEncoding;
use ap_gdt::parse::fold_key;
use ap_render_data::assets::gdt::{GdtEntry, GdtLookup, parse_gdt};
use rayon::prelude::*;

/// A lookup the renderer can share with worker threads.
pub trait SharedLookup: GdtLookup + Send + Sync {}
impl<T: GdtLookup + Send + Sync> SharedLookup for T {}

/// Every `*.gdt` under some roots, parsed on first use; later files win.
pub struct GdtIndex {
    roots: Vec<PathBuf>,
    entries: OnceLock<Index>,
    merged: Mutex<HashMap<(String, usize), GdtEntry>>,
}

struct Index {
    /// Every entry, in file order.
    all: Vec<GdtEntry>,
    /// The last entry of each (folded) name.
    last: HashMap<String, usize>,
    /// Every entry of each name, oldest first.
    by_name: HashMap<String, Vec<usize>>,
}

impl GdtIndex {
    pub fn new(roots: Vec<PathBuf>) -> GdtIndex {
        GdtIndex { roots, entries: OnceLock::new(), merged: Mutex::new(HashMap::new()) }
    }

    /// `source_data` and `model_export`.
    pub fn for_install(root: &Path) -> GdtIndex {
        GdtIndex::new(vec![root.join("source_data"), root.join("model_export")])
    }

    /// `texture_assets`, `art_assets`, `xanim_export`.
    pub fn for_install_extras(root: &Path) -> GdtIndex {
        GdtIndex::new(vec![root.join("texture_assets"), root.join("art_assets"), root.join("xanim_export")])
    }

    fn index(&self) -> &Index {
        self.entries.get_or_init(|| {
            let mut files: Vec<PathBuf> = Vec::new();
            for root in &self.roots {
                let mut found = Vec::new();
                collect(root, &mut found);
                found.sort_by_key(|p| p.to_string_lossy().to_lowercase());
                files.extend(found);
            }
            let encoding = GdtEncoding::western();
            let parsed: Vec<Vec<GdtEntry>> = files
                .par_iter()
                .map(|f| match std::fs::read(f) {
                    Ok(bytes) => parse_gdt(&encoding.decode(&bytes), &f.to_string_lossy()),
                    // A file that can't be read (one mid-save) is skipped, as the C# skipped an IOException.
                    Err(_) => Vec::new(),
                })
                .collect();
            let mut index = Index { all: Vec::new(), last: HashMap::new(), by_name: HashMap::new() };
            for entries in parsed {
                for e in entries {
                    let key = fold_key(&e.name).into_owned();
                    let i = index.all.len();
                    index.last.insert(key.clone(), i);
                    index.by_name.entry(key).or_default().push(i);
                    index.all.push(e);
                }
            }
            index
        })
    }

    /// The entry at `i` with its parent chain merged (root first, children overriding; the first gdf wins).
    fn merged(&self, i: usize) -> GdtEntry {
        let index = self.index();
        let e = &index.all[i];
        if e.parent.is_none() {
            return e.clone();
        }
        let key = (fold_key(&e.name).into_owned(), i);
        if let Some(m) = self.merged.lock().unwrap_or_else(PoisonError::into_inner).get(&key) {
            return m.clone();
        }
        let mut chain = Vec::new();
        let mut seen = std::collections::HashSet::new();
        let mut cur = Some(i);
        while let Some(c) = cur {
            let entry = &index.all[c];
            if !seen.insert(fold_key(&entry.name).into_owned()) {
                break;
            }
            chain.push(c);
            cur = entry.parent.as_ref().and_then(|p| index.last.get(fold_key(p).as_ref()).copied());
        }
        let mut fields = HashMap::new();
        let mut gdf = None;
        for &c in chain.iter().rev() {
            let entry = &index.all[c];
            if gdf.is_none() {
                gdf = entry.gdf.clone();
            }
            for (k, v) in &entry.fields {
                fields.insert(k.clone(), v.clone());
            }
        }
        let m = GdtEntry { gdf, fields, ..e.clone() };
        self.merged.lock().unwrap_or_else(PoisonError::into_inner).insert(key, m.clone());
        m
    }
}

fn collect(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(read) = std::fs::read_dir(dir) else { return };
    for entry in read.flatten() {
        let path = entry.path();
        match entry.file_type() {
            Ok(t) if t.is_dir() => collect(&path, out),
            Ok(_) if path.extension().is_some_and(|e| e.eq_ignore_ascii_case("gdt")) => out.push(path),
            _ => {}
        }
    }
}

impl GdtLookup for GdtIndex {
    fn find(&self, name: &str) -> Option<GdtEntry> {
        let i = *self.index().last.get(fold_key(name).as_ref())?;
        Some(self.merged(i))
    }

    /// Newest to oldest, the first whose merged type matches (or has none).
    fn find_typed(&self, name: &str, type_: &str) -> Option<GdtEntry> {
        let list = self.index().by_name.get(fold_key(name).as_ref())?;
        list.iter().rev().map(|&i| self.merged(i)).find(|m| m.gdf.as_deref().is_none_or(|g| GdtEntry::is_type(g, type_)))
    }
}

/// A primary lookup with fallbacks behind it, asked in order.
pub struct LayeredLookup {
    pub layers: Vec<Box<dyn SharedLookup>>,
}

impl GdtLookup for LayeredLookup {
    fn find(&self, name: &str) -> Option<GdtEntry> {
        self.layers.iter().find_map(|l| l.find(name))
    }

    fn find_typed(&self, name: &str, type_: &str) -> Option<GdtEntry> {
        self.layers.iter().find_map(|l| l.find_typed(name, type_))
    }
}
