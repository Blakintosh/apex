//! Shared helpers for the ap-model tests: GDT text in memory, a store over it, schemas, and a save that splices plans
//! into the in-memory files (no disk).

#![allow(dead_code, reason = "each test crate uses part of the helpers")]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, reason = "test helpers")]

use std::borrow::Cow;
use std::collections::HashMap;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::{Arc, RwLock};

use ap_gdf::{AssetSchema, PropertyDef, PropertyKind};
use ap_gdt::encoding::GdtEncoding;
use ap_gdt::index::index;
use ap_gdt::splice::{SpliceResult, splice};
use ap_gdt::stamp::Stamp;
use ap_model::plan::{FileOutcome, FileStatus, SaveCommit, SavePlan};
use ap_model::record::{GdtId, RecordId, Timestamp};
use ap_model::store::{AssetStore, BodySource, DiskChange, GdtLoad, SidecarLoad};

pub const ROOT: &str = r"C:\bo3";

/// Files that change under the store (a save, another program), shared with its body source.
#[derive(Clone, Default)]
pub struct Disk(pub Arc<RwLock<HashMap<PathBuf, Vec<u8>>>>);

impl BodySource for Disk {
    fn read(&self, path: &Path, range: Range<usize>) -> Option<Cow<'_, [u8]>> {
        let files = self.0.read().unwrap();
        let bytes = files.get(path)?;
        let end = range.end.min(bytes.len());
        Some(Cow::Owned(bytes[range.start.min(end)..end].to_vec()))
    }
}

impl Disk {
    pub fn get(&self, path: &Path) -> Option<Vec<u8>> {
        self.0.read().unwrap().get(path).cloned()
    }

    pub fn text(&self, name: &str) -> String {
        String::from_utf8(self.get(&path_of(name)).unwrap_or_default()).unwrap()
    }

    pub fn put(&self, path: &Path, bytes: Vec<u8>) {
        self.0.write().unwrap().insert(path.to_path_buf(), bytes);
    }

    pub fn remove(&self, path: &Path) {
        self.0.write().unwrap().remove(path);
    }

    pub fn has(&self, name: &str) -> bool {
        self.0.read().unwrap().contains_key(&path_of(name))
    }
}

pub fn path_of(name: &str) -> PathBuf {
    Path::new(ROOT).join(name.replace('/', "\\"))
}

pub fn enc() -> GdtEncoding {
    GdtEncoding::western()
}

/// A GDT holding `body` (asset blocks) in APE's layout.
pub fn gdt(body: &str) -> String {
    format!("{{\r\n{body}}}\r\n")
}

pub fn root(name: &str, ty: &str, props: &[(&str, &str)]) -> String {
    let mut s = format!("\t\"{name}\" ( \"{ty}.gdf\" )\r\n\t{{\r\n");
    for (k, v) in props {
        s.push_str(&format!("\t\t\"{k}\" \"{v}\"\r\n"));
    }
    s.push_str("\t}\r\n");
    s
}

pub fn derived(name: &str, parent: &str, props: &[(&str, &str)]) -> String {
    let mut s = format!("\t\"{name}\" [ \"{parent}\" ]\r\n\t{{\r\n");
    for (k, v) in props {
        s.push_str(&format!("\t\t\"{k}\" \"{v}\"\r\n"));
    }
    s.push_str("\t}\r\n");
    s
}

/// A `.gdtx` block.
pub fn block(asset: &str, ext: &str, props: &[(&str, &str)]) -> String {
    let mut s = format!("\t\"{asset}\" ( \"{ext}\" )\r\n\t{{\r\n");
    for (k, v) in props {
        s.push_str(&format!("\t\t\"{k}\" \"{v}\"\r\n"));
    }
    s.push_str("\t}\r\n");
    s
}

pub fn load_of(disk: &Disk, name: &str) -> GdtLoad {
    let path = path_of(name);
    let bytes = disk.get(&path).unwrap();
    let side = ap_model::sidecar::path_for(&path);
    let sidecar = disk.get(&side).map(|b| SidecarLoad {
        path: side.clone(),
        stamp: Some(Stamp::of(&b)),
        assets: index(&b, enc()),
        recovered: false,
    });
    GdtLoad {
        name: name.to_owned(),
        path: Some(path),
        stamp: Some(Stamp::of(&bytes)),
        assets: index(&bytes, enc()),
        sidecar,
    }
}

/// A session over `files` (name relative to the install, GDT text); a name ending in `.gdtx` is a sidecar.
pub fn session(files: &[(&str, &str)]) -> (AssetStore, Disk, Vec<GdtId>) {
    let disk = Disk::default();
    for (name, text) in files {
        disk.put(&path_of(name), text.as_bytes().to_vec());
    }
    let mut store = AssetStore::new(Arc::new(disk.clone()), enc());
    let loads = files.iter().filter(|(n, _)| !n.ends_with(".gdtx")).map(|(n, _)| load_of(&disk, n)).collect();
    let ids = store.add_gdts(loads);
    (store, disk, ids)
}

pub fn prop(key: &str, kind: PropertyKind, default: &str) -> PropertyDef {
    let mut p = PropertyDef::new(key, key, "General", kind, "");
    p.default = default.to_owned();
    p
}

pub fn schema(type_name: &str, props: &[(&str, &str)]) -> Arc<AssetSchema> {
    Arc::new(AssetSchema::new(
        type_name,
        &format!("{type_name}.gdf"),
        props.iter().map(|(k, d)| prop(k, PropertyKind::Text, d)).collect(),
    ))
}

pub fn id(store: &AssetStore, name: &str) -> RecordId {
    store.find(name).unwrap_or_else(|| panic!("no asset {name}"))
}

pub fn t(ms: u64) -> Timestamp {
    Timestamp(ms)
}

/// Saves `plan` into the in-memory files the way `ap-files` would (splice, write, stamp) and commits it.
pub fn save(store: &mut AssetStore, disk: &Disk, plan: &SavePlan) -> (SaveCommit, Vec<SpliceResult>) {
    assert!(plan.problems.is_empty(), "plan problems: {:?}", plan.problems);
    let mut results = Vec::new();
    for f in &plan.files {
        let original = disk.get(&f.path).unwrap_or_else(|| ap_gdt::splice::EMPTY_FILE.to_vec());
        let r = splice(&original, &f.edits, f.is_sidecar(), enc()).expect("splice verifies");
        assert!(r.conflicts.is_empty(), "conflicts: {:?}", r.conflicts);
        assert!(r.problems.is_empty(), "problems: {:?}", r.problems);
        results.push(r);
    }
    let mut outcomes = Vec::new();
    for (f, r) in plan.files.iter().zip(&results) {
        let bytes = r.bytes.clone().unwrap();
        let removed = f.is_sidecar() && ap_gdt::splice::is_empty_shell(&bytes);
        let status = if r.changed { FileStatus::Saved } else { FileStatus::Unchanged };
        if removed {
            disk.remove(&f.path);
        } else if r.changed || f.is_new_file() {
            disk.put(&f.path, bytes.clone());
        }
        outcomes.push(FileOutcome { status, stamp: Some(Stamp::of(&bytes)), splice: Some(r), removed });
    }
    let commit = store.commit_save(plan, &outcomes);
    (commit, results)
}

/// Saves everything the session changed.
pub fn save_all(store: &mut AssetStore, disk: &Disk) -> SaveCommit {
    let plan = store.plan_save(Some(Path::new(ROOT)), &[]);
    save(store, disk, &plan).0
}

/// What the watcher would hand in after `name` changed on disk.
pub fn disk_change(disk: &Disk, name: &str) -> DiskChange {
    let path = path_of(name);
    let bytes = disk.get(&path).unwrap();
    DiskChange { name: name.to_owned(), path, stamp: Some(Stamp::of(&bytes)), assets: index(&bytes, enc()) }
}
