//! The editor's assets over the install's GDTs (C# `ApexGdtLookup`): every preview resolves GDT assets through this,
//! so unsaved edits preview. The install's `source_data` and `model_export` GDTs are read from disk once; the assets
//! the session has changed (and the ones derived from them) sit over them as an overlay the editor replaces whenever
//! a load begins.
//!
//! Each overlay entry carries a version, bumped when its fields change. A recording ([`OverlayLookup::record`]) notes
//! every name a preparation looked up with the version it saw, so a prepared model can be reused for exactly as long
//! as nothing it was built from changed (AP-PREV-50).

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError, RwLock, Weak};

use ap_gdt::parse::fold_key;
use ap_render_data::assets::gdt::{GdtEntry, GdtLookup};

use crate::data::GdtIndex;

/// One looked-up name and the overlay version it had (0: read from disk).
pub type Dependency = (String, u64);

#[derive(Default)]
struct Overlay {
    /// By folded name: the asset's own entry (parent chain not merged) and its version.
    entries: HashMap<String, (GdtEntry, u64)>,
    next_version: u64,
}

type Recording = Arc<Mutex<Vec<Dependency>>>;

struct Inner {
    disk: GdtIndex,
    disk_version: AtomicU64,
    overlay: RwLock<Overlay>,
    recordings: Mutex<Vec<Weak<Mutex<Vec<Dependency>>>>>,
}

/// The lookup (clone it freely: clones share the overlay). Give one clone to [`crate::data::DataOptions::lookup`] and
/// keep another to update the overlay and record dependencies.
#[derive(Clone)]
pub struct OverlayLookup {
    inner: Arc<Inner>,
}

/// While alive, every lookup through the [`OverlayLookup`] it came from is noted (from any thread).
pub struct Recorder {
    lookup: OverlayLookup,
    seen: Recording,
}

impl Recorder {
    /// The names looked up so far, each once, with the version seen first.
    pub fn dependencies(&self) -> Vec<Dependency> {
        let seen = self.seen.lock().unwrap_or_else(PoisonError::into_inner);
        let mut names = HashSet::new();
        seen.iter().filter(|(n, _)| names.insert(n.clone())).cloned().collect()
    }
}

impl Drop for Recorder {
    fn drop(&mut self) {
        let mut list = self.lookup.inner.recordings.lock().unwrap_or_else(PoisonError::into_inner);
        list.retain(|w| w.upgrade().is_some_and(|r| !Arc::ptr_eq(&r, &self.seen)));
    }
}

/// A lookup a host started scanning before it had anywhere to keep it ([`OverlayLookup::keep_ahead`]).
static AHEAD: Mutex<Option<(PathBuf, OverlayLookup)>> = Mutex::new(None);

impl OverlayLookup {
    /// Keeps `lookup` (one a host is scanning ahead of its first preview, on a thread of its own) for the install at
    /// `root` until [`OverlayLookup::take_ahead`] asks for it. A later one replaces it.
    pub fn keep_ahead(root: &Path, lookup: &OverlayLookup) {
        *AHEAD.lock().unwrap_or_else(PoisonError::into_inner) = Some((root.to_path_buf(), lookup.clone()));
    }

    /// The lookup kept for the install at `root`, once.
    pub fn take_ahead(root: &Path) -> Option<OverlayLookup> {
        let (ahead, lookup) = AHEAD.lock().unwrap_or_else(PoisonError::into_inner).take()?;
        (ahead == root).then_some(lookup)
    }

    /// The install's `source_data` and `model_export` GDTs under an empty overlay.
    pub fn for_install(root: &Path) -> OverlayLookup {
        Self::over(GdtIndex::for_install(root))
    }

    pub fn over(disk: GdtIndex) -> OverlayLookup {
        OverlayLookup {
            inner: Arc::new(Inner {
                disk,
                disk_version: AtomicU64::new(0),
                overlay: RwLock::new(Overlay::default()),
                recordings: Mutex::new(Vec::new()),
            }),
        }
    }

    /// Monotonic version of the disk GDT index, bumped on every [`OverlayLookup::invalidate_disk`].
    pub fn disk_version(&self) -> u64 {
        self.inner.disk_version.load(Ordering::Acquire)
    }

    /// Drops the underlying disk GDT index snapshot and bumps [`OverlayLookup::disk_version`] so caches know disk
    /// entries (including prior misses) may have changed. Does no I/O on the calling thread.
    pub fn invalidate_disk(&self) {
        self.inner.disk_version.fetch_add(1, Ordering::AcqRel);
        self.inner.disk.invalidate();
    }

    /// Replaces the overlay with `entries` (each asset's own fields, unmerged; the first of a name wins). An entry whose
    /// fields, parent and type are unchanged keeps its version.
    pub fn set(&self, entries: Vec<GdtEntry>) {
        let mut overlay = self.inner.overlay.write().unwrap_or_else(PoisonError::into_inner);
        let mut next = HashMap::with_capacity(entries.len());
        for e in entries {
            let key = fold_key(&e.name).into_owned();
            if next.contains_key(&key) {
                continue;
            }
            let version = match overlay.entries.get(&key) {
                Some((old, v)) if old.fields == e.fields && old.parent == e.parent && old.gdf == e.gdf => *v,
                _ => {
                    overlay.next_version += 1;
                    overlay.next_version
                }
            };
            next.insert(key, (e, version));
        }
        overlay.entries = next;
    }

    /// Reads the install's GDTs now, on the calling thread (see [`GdtIndex::warm`]).
    pub fn warm(&self) {
        self.inner.disk.warm();
    }

    /// [`OverlayLookup::warm`] on at most `threads` threads (see [`GdtIndex::warm_on`]).
    pub fn warm_on(&self, threads: usize) {
        self.inner.disk.warm_on(threads);
    }

    /// The version a name has now (0: not in the overlay).
    pub fn version_of(&self, name: &str) -> u64 {
        let overlay = self.inner.overlay.read().unwrap_or_else(PoisonError::into_inner);
        overlay.entries.get(fold_key(name).as_ref()).map_or(0, |(_, v)| *v)
    }

    /// True when every dependency still has the version it was recorded with.
    pub fn is_current(&self, dependencies: &[Dependency]) -> bool {
        dependencies.iter().all(|(n, v)| self.version_of(n) == *v)
    }

    /// Starts noting lookups (until the recorder drops). Lookups made for other loads at the same time are noted too,
    /// which only ever makes a reuse more careful.
    pub fn record(&self) -> Recorder {
        let seen: Recording = Arc::new(Mutex::new(Vec::new()));
        self.inner.recordings.lock().unwrap_or_else(PoisonError::into_inner).push(Arc::downgrade(&seen));
        Recorder { lookup: self.clone(), seen }
    }

    fn note(&self, name: &str, version: u64) {
        let list = self.inner.recordings.lock().unwrap_or_else(PoisonError::into_inner);
        if list.is_empty() {
            return;
        }
        let key = fold_key(name).into_owned();
        for r in list.iter().filter_map(Weak::upgrade) {
            r.lock().unwrap_or_else(PoisonError::into_inner).push((key.clone(), version));
        }
    }

    /// `name` from the overlay with its parent chain merged (root first, children overriding; the root-most type wins),
    /// or `None` when the overlay doesn't hold it.
    fn overlaid(&self, name: &str) -> Option<GdtEntry> {
        let overlay = self.inner.overlay.read().unwrap_or_else(PoisonError::into_inner);
        let (own, version) = overlay.entries.get(fold_key(name).as_ref())?.clone();
        drop(overlay);
        self.note(name, version);
        let Some(parent) = own.parent.clone() else { return Some(own) };
        let mut chain = vec![own];
        let mut seen: HashSet<String> = HashSet::from([fold_key(name).into_owned()]);
        let mut next = Some(parent);
        while let Some(p) = next.take() {
            if !seen.insert(fold_key(&p).into_owned()) {
                break;
            }
            let found = {
                let overlay = self.inner.overlay.read().unwrap_or_else(PoisonError::into_inner);
                overlay.entries.get(fold_key(&p).as_ref()).cloned()
            };
            match found {
                Some((e, v)) => {
                    self.note(&p, v);
                    next = e.parent.clone();
                    chain.push(e);
                }
                None => {
                    // The rest of the chain is on disk, already merged.
                    self.note(&p, 0);
                    if let Some(e) = self.inner.disk.find(&p) {
                        chain.push(GdtEntry { parent: None, ..e });
                    }
                }
            }
        }
        let mut fields = HashMap::new();
        let mut gdf = None;
        for e in chain.iter().rev() {
            if gdf.is_none() {
                gdf.clone_from(&e.gdf);
            }
            for (k, v) in &e.fields {
                fields.insert(k.clone(), v.clone());
            }
        }
        let first = chain.swap_remove(0);
        Some(GdtEntry { gdf, fields, ..first })
    }
}

impl GdtLookup for OverlayLookup {
    fn find(&self, name: &str) -> Option<GdtEntry> {
        if let Some(e) = self.overlaid(name) {
            return Some(e);
        }
        self.note(name, 0);
        self.inner.disk.find(name)
    }

    fn find_typed(&self, name: &str, type_: &str) -> Option<GdtEntry> {
        if let Some(e) = self.overlaid(name)
            && e.gdf.as_deref().is_none_or(|g| GdtEntry::is_type(g, type_))
        {
            return Some(e);
        }
        self.note(name, 0);
        self.inner.disk.find_typed(name, type_)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(name: &str, gdf: Option<&str>, parent: Option<&str>, fields: &[(&str, &str)]) -> GdtEntry {
        GdtEntry {
            name: name.into(),
            gdf: gdf.map(Into::into),
            parent: parent.map(Into::into),
            fields: fields.iter().map(|(k, v)| ((*k).into(), (*v).into())).collect(),
            source_file: "t.gdt".into(),
        }
    }

    fn empty() -> OverlayLookup {
        OverlayLookup::over(GdtIndex::new(Vec::new()))
    }

    #[test]
    fn ap_prev_50_an_unchanged_entry_keeps_its_version_and_an_edit_bumps_it() {
        let l = empty();
        l.set(vec![entry("mtl_a", Some("material.gdf"), None, &[("colorMap", "a")])]);
        let v1 = l.version_of("MTL_A");
        assert!(v1 > 0);
        l.set(vec![entry("mtl_a", Some("material.gdf"), None, &[("colorMap", "a")])]);
        assert_eq!(l.version_of("mtl_a"), v1);
        l.set(vec![entry("mtl_a", Some("material.gdf"), None, &[("colorMap", "b")])]);
        assert!(l.version_of("mtl_a") > v1);
        l.set(Vec::new());
        assert_eq!(l.version_of("mtl_a"), 0);
    }

    #[test]
    fn ap_prev_50_a_derived_entry_merges_its_parents_and_records_them() {
        let l = empty();
        l.set(vec![
            entry("child", None, Some("parent"), &[("b", "child")]),
            entry("parent", Some("xmodel.gdf"), None, &[("a", "parent"), ("b", "parent")]),
        ]);
        let rec = l.record();
        let e = l.find_typed("child", "xmodel").expect("found");
        assert_eq!(e.gdf.as_deref(), Some("xmodel.gdf"));
        assert_eq!(e.fields.get("a").map(String::as_str), Some("parent"));
        assert_eq!(e.fields.get("b").map(String::as_str), Some("child"));
        let deps = rec.dependencies();
        assert_eq!(deps.len(), 2);
        assert!(l.is_current(&deps));
        l.set(vec![
            entry("child", None, Some("parent"), &[("b", "child")]),
            entry("parent", Some("xmodel.gdf"), None, &[("a", "edited")]),
        ]);
        assert!(!l.is_current(&deps));
        assert!(l.find_typed("child", "material").is_none());
    }

    #[test]
    fn invalidate_disk_bumps_version_and_sees_new_disk_gdts() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("source_data");
        std::fs::create_dir_all(&root).unwrap();
        let l = OverlayLookup::over(GdtIndex::new(vec![root.clone()]));
        let v0 = l.disk_version();
        assert!(l.find_typed("added_img", "image").is_none());
        std::fs::write(root.join("new.gdt"), "{\r\n\"added_img\" ( \"image.gdf\" )\r\n{\r\n\"baseImage\" \"a.tif\"\r\n}\r\n}\r\n").unwrap();
        l.invalidate_disk();
        assert!(l.disk_version() > v0);
        let found = l.find_typed("added_img", "image").expect("new disk entry should be visible");
        assert_eq!(found.fields.get("baseImage").map(String::as_str), Some("a.tif"));
    }
}
