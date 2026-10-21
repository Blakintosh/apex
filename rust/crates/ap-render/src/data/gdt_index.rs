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

    /// Reads and indexes the GDTs now (they are otherwise read at the first lookup): a background task warms the
    /// index so the first preview doesn't wait for it.
    pub fn warm(&self) {
        self.index();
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs::{self, OpenOptions};
    use std::os::windows::fs::OpenOptionsExt as _;
    use std::path::Path;

    /// A GDT file holding these entries, in the file's own layout.
    fn gdt(entries: &str) -> String {
        format!("{{\r\n{entries}\r\n}}\r\n")
    }

    fn put(root: &Path, rel: &str, text: &str) -> PathBuf {
        let p = root.join(rel);
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(&p, text).unwrap();
        p
    }

    fn field(entry: Option<GdtEntry>, key: &str) -> Option<String> {
        entry.and_then(|e| e.fields.get(key).cloned())
    }

    #[test]
    fn ap_data_13_the_roots_are_walked_for_gdts_and_only_gdts() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        put(root, "source_data\\sub\\a.gdt", &gdt("\"one\" ( \"t.gdf\" ) { \"k\" \"1\" }"));
        put(root, "model_export\\B.GDT", &gdt("\"two\" ( \"t.gdf\" ) { \"k\" \"2\" }"));
        put(root, "model_export\\notes.txt", &gdt("\"ignored\" ( \"t.gdf\" ) { }"));
        put(root, "texture_assets\\c.gdt", &gdt("\"three\" ( \"t.gdf\" ) { \"k\" \"3\" }"));
        put(root, "art_assets\\d.gdt", &gdt("\"four\" ( \"t.gdf\" ) { \"k\" \"4\" }"));
        let main = GdtIndex::for_install(root);
        assert_eq!(field(main.find("one"), "k").as_deref(), Some("1"), "source_data, in subfolders");
        assert_eq!(field(main.find("two"), "k").as_deref(), Some("2"), "model_export, with an upper-case extension");
        assert!(main.find("three").is_none() && main.find("ignored").is_none());
        let extras = GdtIndex::for_install_extras(root);
        assert_eq!(field(extras.find("three"), "k").as_deref(), Some("3"));
        assert_eq!(field(extras.find("four"), "k").as_deref(), Some("4"));
        assert!(extras.find("one").is_none());
    }

    #[test]
    fn ap_data_13_files_sort_ignoring_case_and_find_takes_the_last_definition() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("source_data");
        // Ignoring case, a.gdt sorts before B.gdt, so B's definition is the last one.
        put(&root, "a.gdt", &gdt("\"dup\" ( \"t.gdf\" ) { \"k\" \"from a\" }"));
        put(&root, "B.gdt", &gdt("\"dup\" ( \"t.gdf\" ) { \"k\" \"from B\" }"));
        let index = GdtIndex::new(vec![root]);
        assert_eq!(field(index.find("dup"), "k").as_deref(), Some("from B"));
        assert_eq!(field(index.find("DUP"), "k").as_deref(), Some("from B"), "names match ignoring case");
    }

    #[test]
    fn ap_data_13_find_typed_takes_the_newest_definition_of_the_type() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("texture_assets");
        put(&root, "a.gdt", &gdt("\"thing\" ( \"image.gdf\" ) { \"k\" \"old image\" }"));
        put(&root, "b.gdt", &gdt("\"thing\" ( \"material.gdf\" ) { \"k\" \"material\" }"));
        put(&root, "c.gdt", &gdt("\"thing\" ( \"image.gdf\" ) { \"k\" \"newest image\" }"));
        let index = GdtIndex::new(vec![root]);
        assert_eq!(field(index.find_typed("thing", "image"), "k").as_deref(), Some("newest image"));
        assert_eq!(field(index.find_typed("thing", "material"), "k").as_deref(), Some("material"));
        assert!(index.find_typed("thing", "xmodel").is_none());
    }

    #[test]
    fn ap_data_13_a_file_that_cannot_be_read_is_skipped() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("source_data");
        put(&root, "a.gdt", &gdt("\"readable\" ( \"t.gdf\" ) { \"k\" \"1\" }"));
        let locked = put(&root, "b.gdt", &gdt("\"locked\" ( \"t.gdf\" ) { \"k\" \"2\" }"));
        // Another program holds it with no sharing at all (a save in progress), so the read fails.
        let _held = OpenOptions::new().read(true).share_mode(0).open(&locked).unwrap();
        let index = GdtIndex::new(vec![root]);
        assert_eq!(field(index.find("readable"), "k").as_deref(), Some("1"));
        assert!(index.find("locked").is_none(), "the unreadable file is skipped, not an error");
    }

    #[test]
    fn ap_data_14_a_derived_entry_merges_its_parent_chain_with_children_overriding() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("source_data");
        put(
            &root,
            "chain.gdt",
            &gdt("\"base\" ( \"t.gdf\" ) { \"a\" \"1\" \"b\" \"2\" }\r\n\"mid\" [ \"base\" ] { \"b\" \"3\" }\r\n\"child\" [ \"mid\" ] { \"c\" \"4\" }"),
        );
        let index = GdtIndex::new(vec![root]);
        let child = index.find("child").expect("child");
        assert_eq!(child.gdf.as_deref(), Some("t.gdf"), "the first type in the chain, from the root");
        assert_eq!(child.fields.get("a").map(String::as_str), Some("1"), "inherited from the root");
        assert_eq!(child.fields.get("b").map(String::as_str), Some("3"), "the middle entry overrides the root");
        assert_eq!(child.fields.get("c").map(String::as_str), Some("4"), "the child's own value");
        // The type comes from the root, and find_typed sees it.
        assert_eq!(field(index.find_typed("child", "t"), "a").as_deref(), Some("1"));
        // A parent cycle is cut, not followed forever.
        put(&dir.path().join("cycle"), "c.gdt", &gdt("\"x\" [ \"y\" ] { \"p\" \"1\" }\r\n\"y\" [ \"x\" ] { \"q\" \"2\" }"));
        let cyclic = GdtIndex::new(vec![dir.path().join("cycle")]);
        assert_eq!(field(cyclic.find("x"), "p").as_deref(), Some("1"));
    }

    #[test]
    fn ap_data_14_the_layered_lookup_asks_its_layers_in_order() {
        let dir = tempfile::tempdir().unwrap();
        let primary = dir.path().join("primary");
        let fallback = dir.path().join("fallback");
        put(&primary, "p.gdt", &gdt("\"dup\" ( \"material.gdf\" ) { \"k\" \"primary\" }"));
        put(&fallback, "f.gdt", &gdt("\"dup\" ( \"image.gdf\" ) { \"k\" \"fallback\" }\r\n\"only\" ( \"image.gdf\" ) { \"k\" \"only\" }"));
        let layered = LayeredLookup {
            layers: vec![Box::new(GdtIndex::new(vec![primary])), Box::new(GdtIndex::new(vec![fallback]))],
        };
        assert_eq!(field(layered.find("dup"), "k").as_deref(), Some("primary"));
        assert_eq!(field(layered.find("only"), "k").as_deref(), Some("only"));
        // A type the primary does not have falls through to the fallback.
        assert_eq!(field(layered.find_typed("dup", "image"), "k").as_deref(), Some("fallback"));
        assert_eq!(field(layered.find_typed("dup", "material"), "k").as_deref(), Some("primary"));
        assert!(layered.find("nothing").is_none());
    }
}
