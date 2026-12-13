//! Loading GDTs into the store (C# `GdtLoader.IndexToGdtFile`, `MainViewModel.PublishBatch`, `ResolveAllParents`).
//! The app indexes files off the UI thread (`ap_gdt::index::index`) and hands the results in; the store makes one
//! record per indexed asset with its body range and no values, then resolves derived assets' types once the batch is
//! in.

use std::path::PathBuf;

use ap_gdt::edits::DiskRef;
use ap_gdt::index::{Header, IndexedAsset};
use ap_gdt::stamp::Stamp;

use super::{AssetStore, GdtFile, UNKNOWN_TYPE};
use crate::record::{BodyRef, Contents, GdtId, Record, RecordId};
use crate::sidecar::Sidecar;

/// One indexed GDT for [`AssetStore::add_gdts`].
#[derive(Clone, Debug, Default)]
pub struct GdtLoad {
    /// Relative to the install (`source_data/zm_weapons.gdt`), as the catalog names it.
    pub name: String,
    pub path: Option<PathBuf>,
    /// The file's stamp as read; `None` when it couldn't be read (the GDT is then listed with no assets and a save
    /// refuses to write it).
    pub stamp: Option<Stamp>,
    pub assets: Vec<IndexedAsset>,
    pub sidecar: Option<SidecarLoad>,
}

/// A GDT's indexed `.gdtx`.
#[derive(Clone, Debug, Default)]
pub struct SidecarLoad {
    pub path: PathBuf,
    pub stamp: Option<Stamp>,
    pub assets: Vec<IndexedAsset>,
    /// Loading put the file back from an interrupted removal (`ap_files::recover_removed_sidecar`).
    pub recovered: bool,
}

/// The record's header as the file has it: (type, parent).
pub(crate) fn header_parts(kind: &Header) -> (&str, Option<String>) {
    match kind {
        Header::Type(t) => (t.as_str(), None),
        Header::Parent(p) => (UNKNOWN_TYPE, Some(p.clone())),
    }
}

/// Where the asset is on disk, when the file was read (a stamp).
pub(crate) fn disk_ref(a: &IndexedAsset, stamp: Option<Stamp>) -> Option<DiskRef> {
    stamp?;
    Some(match &a.kind {
        Header::Type(t) => {
            DiskRef { name: a.name.clone(), parent: None, body_offset: a.body.start, gdf_type: Some(t.clone()) }
        }
        Header::Parent(p) => {
            DiskRef { name: a.name.clone(), parent: Some(p.clone()), body_offset: a.body.start, gdf_type: None }
        }
    })
}

pub(crate) fn body_ref(a: &IndexedAsset) -> Option<BodyRef> {
    (!a.body.is_empty()).then(|| BodyRef { start: a.body.start, len: a.body.len() })
}

impl AssetStore {
    /// Adds indexed GDTs in load order (their assets reach name lookups in this order), then resolves every derived
    /// asset's type. Returns the new GDTs' ids.
    pub fn add_gdts(&mut self, loads: Vec<GdtLoad>) -> Vec<GdtId> {
        let ids = self.add_gdts_unresolved(loads);
        self.resolve_types();
        ids
    }

    /// Adds one drain of a progressive load (AP-DATA-32) without resolving derived types: the caller resolves once
    /// the wave is in ([`AssetStore::resolve_types`]), as C# did, so a drain costs only its own files.
    pub fn add_gdts_unresolved(&mut self, loads: Vec<GdtLoad>) -> Vec<GdtId> {
        let total: usize = loads.iter().map(|l| l.assets.len()).sum();
        self.records.reserve(total);
        self.by_name.reserve(total);
        self.gdts.reserve(loads.len());
        let mut ids = Vec::with_capacity(loads.len());
        for load in loads {
            ids.push(self.add_one(load));
        }
        self.touch();
        ids
    }

    fn add_one(&mut self, load: GdtLoad) -> GdtId {
        let gdt = GdtId(self.gdts.len() as u32);
        self.gdts.push(GdtFile::new(load.name, load.path, load.stamp));
        let mut ids = Vec::with_capacity(load.assets.len());
        for a in load.assets {
            let body = body_ref(&a);
            let IndexedAsset { name, kind, body: range, .. } = a;
            // The header's strings go to the record and to where it is on disk: one copy of each, not three.
            let on_disk = load.stamp.is_some();
            let (ty, parent, disk) = match kind {
                Header::Type(t) => {
                    let ty = self.intern(&t);
                    let disk = on_disk
                        .then(|| DiskRef { name: name.clone(), parent: None, body_offset: range.start, gdf_type: Some(t) });
                    (ty, None, disk)
                }
                Header::Parent(p) => {
                    let ty = self.intern(UNKNOWN_TYPE);
                    let disk = on_disk.then(|| DiskRef {
                        name: name.clone(),
                        parent: Some(p.clone()),
                        body_offset: range.start,
                        gdf_type: None,
                    });
                    (ty, Some(p), disk)
                }
            };
            let mut rec = Record::new(name, ty, parent, gdt, Contents::on_disk(body));
            rec.disk = disk;
            let id = self.push_record(rec);
            ids.push(id);
            self.index_add(id);
        }
        self.gdts[gdt.index()].assets = ids;
        if let Some(x) = load.sidecar {
            let reader = super::Reader { source: &*self.source, enc: self.enc, path: Some(x.path.as_path()) };
            let mut sidecar = Sidecar::default();
            sidecar.apply_file(x.path.clone(), x.stamp, &x.assets, &|b| reader.read(b));
            sidecar.recovered = x.recovered;
            self.gdts[gdt.index()].sidecar = Some(sidecar);
        }
        gdt
    }

    /// Resolves every derived asset's type from its root ancestor (C# `ResolveAllParents`).
    pub fn resolve_types(&mut self) {
        for i in 0..self.records.len() {
            if self.records[i].live && self.records[i].parent.is_some() {
                let t = self.root_type_of(RecordId(i as u32));
                self.records[i].type_name = t;
            }
        }
    }

    /// Re-resolves `seeds` and everything deriving from them, transitively (C# `ResolveTypesTargeted`).
    pub(crate) fn resolve_types_from(&mut self, seeds: Vec<RecordId>) {
        let mut seen: std::collections::HashSet<RecordId> = seeds.iter().copied().collect();
        let mut queue: std::collections::VecDeque<RecordId> = seeds.into();
        while let Some(id) = queue.pop_front() {
            if self.records[id.index()].parent.is_some() {
                let t = self.root_type_of(id);
                self.records[id.index()].type_name = t;
            }
            let kids = self.derivers_of(&self.records[id.index()].name).to_vec();
            for k in kids {
                if seen.insert(k) {
                    queue.push_back(k);
                }
            }
        }
    }

    /// The type at the top of `id`'s chain, through the first asset of each name (C# `ResolveRootTypeLocal`): 64 links
    /// at most, a missing parent or a self-reference is unknown.
    fn root_type_of(&mut self, id: RecordId) -> std::sync::Arc<str> {
        let mut cur = id;
        for _ in 0..ap_gdt::derive::MAX_DEPTH {
            let rec = &self.records[cur.index()];
            let Some(parent) = rec.parent.as_deref() else { return rec.type_name.clone() };
            match self.find(parent) {
                Some(next) if next != cur => cur = next,
                _ => break,
            }
        }
        self.intern(UNKNOWN_TYPE)
    }
}
