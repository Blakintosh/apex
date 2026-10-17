//! The session's assets (C# `AssetDatabase` plus the index, membership and inheritance logic of `MainViewModel`): every
//! loaded GDT, every asset record, the name and parent indexes, and the session's structural edits. One store per
//! install; views read it through `&AssetStore` and change it through its methods, each of which keeps the indexes,
//! change counts, undo histories and session ops in step.
//!
//! Values are lazy (AP-BRW-05): loading keeps each asset's body range, and its values are read through the app's
//! [`BodySource`] the first time anything asks. Reads take `&self` (the values are kept once read); bulk scans use
//! [`AssetStore::scan_values`], which keeps nothing.
//!
//! Splits by lifetime: `load` (indexing and type resolution), `edit` (value edits and undo), `refactor` (new, rename,
//! duplicate, references), `reload` (the watcher's merge rules), `ops` (structural edits the journal and save follow),
//! `replay` (a journal putting last session back), `inherit` (inherited values and change counts).
//! Placement (paste, move, derive, underive, delete) is `crate::placement`; the save plan is `crate::plan`.

mod edit;
mod inherit;
mod load;
mod ops;
mod refactor;
mod reload;
mod replay;
mod resolve;
mod scan;
mod stock;

use std::borrow::Cow;
use std::collections::HashMap;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use ap_gdf::AssetSchema;
use ap_gdt::edits::fold_key;
use ap_gdt::encoding::GdtEncoding;
use ap_gdt::layout::read_values;
use ap_gdt::stamp::Stamp;

use crate::placement::PlacementHistory;
use crate::record::{BodyRef, GdtId, Record, RecordId, Values};
use crate::sidecar::Sidecar;

pub use edit::{EditOutcome, ExtensionWrite, UndoOutcome};
pub use load::{GdtLoad, SidecarLoad};
pub use ops::{Ghost, OpId, OpKind, SessionOp};
pub use refactor::{RenameError, RenameReport, sanitize_identifier};
pub use reload::{DiskChange, ReloadReport};
pub use replay::JournalChange;
pub use scan::ScanAsset;

/// The type a derived asset gets when its parent chain doesn't reach a root (C# `GdtLoader.UnknownType`).
pub const UNKNOWN_TYPE: &str = ap_gdt::derive::UNKNOWN_TYPE;

/// Reads asset bodies for the store. The app's implementation reads the GDT on disk (`ap-files`); tests and mock data
/// use [`MemorySource`]. Called the first time an asset's values are needed, possibly from any thread that holds the
/// store.
pub trait BodySource: Send + Sync {
    /// The bytes `range` of the file at `path` (a `.gdt` or `.gdtx`). `None` when the file can't be read; the asset
    /// then reads as having no values. A range past the end is cut at it.
    fn read(&self, path: &Path, range: Range<usize>) -> Option<Cow<'_, [u8]>>;
}

/// A [`BodySource`] over files held in memory.
#[derive(Clone, Debug, Default)]
pub struct MemorySource {
    files: HashMap<PathBuf, Arc<[u8]>>,
}

impl MemorySource {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn insert(&mut self, path: impl Into<PathBuf>, bytes: impl Into<Arc<[u8]>>) {
        self.files.insert(path.into(), bytes.into());
    }
}

impl BodySource for MemorySource {
    fn read(&self, path: &Path, range: Range<usize>) -> Option<Cow<'_, [u8]>> {
        let bytes = self.files.get(path)?;
        let end = range.end.min(bytes.len());
        let start = range.start.min(end);
        Some(Cow::Borrowed(&bytes[start..end]))
    }
}

/// Reads one file's bodies: what a record's or block's lazy values are loaded with.
#[derive(Clone, Copy)]
pub(crate) struct Reader<'a> {
    source: &'a dyn BodySource,
    enc: GdtEncoding,
    path: Option<&'a Path>,
}

impl<'a> Reader<'a> {
    pub(crate) fn new(source: &'a dyn BodySource, enc: GdtEncoding, path: Option<&'a Path>) -> Self {
        Reader { source, enc, path }
    }

    pub(crate) fn path(&self) -> Option<&'a Path> {
        self.path
    }

    pub(crate) fn read(&self, body: BodyRef) -> Values {
        match self.path.and_then(|p| self.source.read(p, body.start..body.start + body.len)) {
            Some(bytes) => read_values(&bytes, self.enc),
            None => Values::new(),
        }
    }
}

/// One GDT in the session.
#[derive(Debug)]
pub struct GdtFile {
    /// As the loader names it: relative to the install (`source_data/zm_weapons.gdt`), or a sample name.
    pub(crate) name: String,
    /// The file; `None` for sample data and for a GDT made this session and not saved yet.
    pub(crate) path: Option<PathBuf>,
    /// The file as Apex last read or wrote it (what a save expects to find); `None` when it isn't on disk or couldn't
    /// be read.
    pub(crate) stamp: Option<Stamp>,
    /// The assets, kept in name order once anything is inserted (C# `InsertByName`); in file order after loading.
    pub(crate) assets: Vec<RecordId>,
    pub(crate) sidecar: Option<Sidecar>,
    /// Made this session (a save writes it even while empty).
    pub(crate) created: bool,
    pub(crate) live: bool,
}

impl GdtFile {
    fn new(name: String, path: Option<PathBuf>, stamp: Option<Stamp>) -> Self {
        GdtFile { name, path, stamp, assets: Vec::new(), sidecar: None, created: false, live: true }
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    /// The file name without folders (`zm_weapons.gdt`; C# `Path.GetFileName`).
    pub fn file_name(&self) -> &str {
        self.name.rsplit(['/', '\\']).next().unwrap_or(&self.name)
    }

    pub fn path(&self) -> Option<&Path> {
        self.path.as_deref()
    }

    pub fn stamp(&self) -> Option<Stamp> {
        self.stamp
    }

    pub fn assets(&self) -> &[RecordId] {
        &self.assets
    }

    /// The extension data, when the GDT has any.
    pub fn sidecar(&self) -> Option<&Sidecar> {
        self.sidecar.as_ref().filter(|x| !x.is_absent())
    }

    pub fn is_created(&self) -> bool {
        self.created
    }

    pub fn is_live(&self) -> bool {
        self.live
    }
}

/// Something views that hold record ids by name (pins, recents, Back/Forward, tabs) need to follow. Drained with
/// [`AssetStore::take_events`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StoreEvent {
    /// An asset's name changed (rename, or its undo). 0.4.4 left pins and recents pointing at the old name.
    Renamed { record: RecordId, from: String, to: String },
    /// An asset left the session (deleted, an undone add, dropped by a reload): close its tab.
    Removed { record: RecordId },
    /// An asset came back (an undone delete).
    Restored { record: RecordId },
    /// A GDT left the session (deleted on disk, or an undone New GDT).
    GdtRemoved { gdt: GdtId },
}

/// The session's assets. See the module docs.
pub struct AssetStore {
    pub(crate) enc: GdtEncoding,
    pub(crate) source: Arc<dyn BodySource>,
    pub(crate) gdts: Vec<GdtFile>,
    pub(crate) records: Vec<Record>,
    /// Live records by folded name, in load order (the first is the one a lookup by name reaches).
    pub(crate) by_name: HashMap<String, Vec<RecordId>>,
    /// Live derived records by folded parent name.
    pub(crate) by_parent: HashMap<String, Vec<RecordId>>,
    pub(crate) schemas: HashMap<String, Arc<AssetSchema>>,
    /// Each record's share of the session's change count (keys differing from its baseline, its blocks' included).
    pub(crate) changed: HashMap<RecordId, usize>,
    pub(crate) ops: Vec<SessionOp>,
    pub(crate) next_op: u64,
    pub(crate) placement: PlacementHistory,
    pub(crate) events: Vec<StoreEvent>,
    pub(crate) types: HashMap<String, Arc<str>>,
    /// The records that stand for shipped assets, by (engine type, name), and the hidden GDT they sit in (`stock`).
    pub(crate) stock_records: HashMap<(String, String), RecordId>,
    pub(crate) stock_gdt: Option<GdtId>,
    revision: u64,
}

impl std::fmt::Debug for AssetStore {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AssetStore").field("gdts", &self.gdts.len()).field("records", &self.records.len()).finish()
    }
}

impl AssetStore {
    pub fn new(source: Arc<dyn BodySource>, enc: GdtEncoding) -> Self {
        AssetStore {
            enc,
            source,
            gdts: Vec::new(),
            records: Vec::new(),
            by_name: HashMap::new(),
            by_parent: HashMap::new(),
            schemas: HashMap::new(),
            changed: HashMap::new(),
            ops: Vec::new(),
            next_op: 0,
            placement: PlacementHistory::default(),
            events: Vec::new(),
            types: HashMap::new(),
            stock_records: HashMap::new(),
            stock_gdt: None,
            revision: 0,
        }
    }

    pub fn encoding(&self) -> GdtEncoding {
        self.enc
    }

    /// Bumped by every change; a view caches what it derived from the store against it.
    pub fn revision(&self) -> u64 {
        self.revision
    }

    pub(crate) fn touch(&mut self) {
        self.revision += 1;
    }

    /// What happened that views holding names must follow, since the last call.
    pub fn take_events(&mut self) -> Vec<StoreEvent> {
        std::mem::take(&mut self.events)
    }

    // ── Schemas ─────────────────────────────────────────────────────────────

    /// Gives the store a type's schema (deffiles load after GDTs). Defaults decide what a root asset's missing key
    /// means, so every count is redone.
    pub fn set_schema(&mut self, schema: Arc<AssetSchema>) {
        self.schemas.insert(fold_key(&schema.type_name).into_owned(), schema);
        self.recount_all();
        self.touch();
    }

    pub fn schema(&self, type_name: &str) -> Option<&Arc<AssetSchema>> {
        self.schemas.get(fold_key(type_name).as_ref())
    }

    /// A key's schema default for a type (`""` when the type or key has none, as C# reads it).
    pub fn default_of(&self, type_name: &str, key: &str) -> &str {
        self.schema(type_name).and_then(|s| s.find(key)).map_or("", |d| d.default.as_str())
    }

    /// What an absent key means on `id` (C# `SameAsMissing`): a root asset's schema default; nothing on a derived one.
    pub(crate) fn missing_meaning<'s>(&'s self, id: RecordId) -> impl Fn(&str) -> Option<&'s str> + 's {
        let rec = &self.records[id.index()];
        let derived = rec.parent.is_some();
        let schema = self.schema(&rec.type_name);
        move |key| {
            if derived { None } else { Some(schema.and_then(|s| s.find(key)).map_or("", |d| d.default.as_str())) }
        }
    }

    pub(crate) fn intern(&mut self, type_name: &str) -> Arc<str> {
        if let Some(t) = self.types.get(type_name) {
            return t.clone();
        }
        let t: Arc<str> = Arc::from(type_name);
        self.types.insert(type_name.to_owned(), t.clone());
        t
    }

    // ── GDTs ────────────────────────────────────────────────────────────────

    /// Every GDT still in the session, in load order.
    pub fn gdts(&self) -> impl Iterator<Item = (GdtId, &GdtFile)> {
        self.gdts.iter().enumerate().filter(|(_, g)| g.live).map(|(i, g)| (GdtId(i as u32), g))
    }

    pub fn gdt(&self, id: GdtId) -> &GdtFile {
        &self.gdts[id.index()]
    }

    /// The live GDT named `name` (ignoring case).
    pub fn find_gdt(&self, name: &str) -> Option<GdtId> {
        self.gdts().find(|(_, g)| ap_gdt::edits::eq_ignore_case(&g.name, name)).map(|(id, _)| id)
    }

    pub(crate) fn sidecar_mut(&mut self, gdt: GdtId) -> &mut Sidecar {
        self.gdts[gdt.index()].sidecar.get_or_insert_with(Sidecar::default)
    }

    // ── Records ─────────────────────────────────────────────────────────────

    pub fn record(&self, id: RecordId) -> &Record {
        &self.records[id.index()]
    }

    pub fn len(&self) -> usize {
        self.records.iter().filter(|r| r.live && r.stock.is_none()).count()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Every live record, in arena order (load order, then made this session). The records that stand for shipped
    /// assets are not among them: they belong to no GDT and the session's search, counts and save never see them.
    pub fn records(&self) -> impl Iterator<Item = (RecordId, &Record)> {
        self.records.iter().enumerate().filter(|(_, r)| r.live && r.stock.is_none()).map(|(i, r)| (RecordId(i as u32), r))
    }

    /// The first asset (in load order) named `name`, ignoring case.
    pub fn find(&self, name: &str) -> Option<RecordId> {
        if name.trim().is_empty() {
            return None;
        }
        self.by_name.get(fold_key(name).as_ref()).and_then(|l| l.first().copied())
    }

    /// An asset by name preferring `type_name` (C# `FindAsset`): a match of that type anywhere among the assets so
    /// named wins; a `weapon` reference (when no type is literally called that) takes any weapon type; else the first.
    pub fn find_typed(&self, type_name: &str, name: &str) -> Option<RecordId> {
        if name.trim().is_empty() {
            return None;
        }
        let list = self.by_name.get(fold_key(name).as_ref())?;
        if !type_name.is_empty() {
            let eq = |id: &&RecordId| ap_gdt::edits::eq_ignore_case(&self.records[id.index()].type_name, type_name);
            if let Some(id) = list.iter().find(eq) {
                return Some(*id);
            }
            if type_name.eq_ignore_ascii_case("weapon")
                && self.schema(type_name).is_none()
                && let Some(id) = list.iter().find(|id| is_weapon_type(&self.records[id.index()].type_name))
            {
                return Some(*id);
            }
        }
        list.first().copied()
    }

    /// Every live record named `name` (ignoring case), in load order.
    pub fn all_named(&self, name: &str) -> &[RecordId] {
        self.by_name.get(fold_key(name).as_ref()).map_or(&[], Vec::as_slice)
    }

    /// The live records deriving directly from `name`.
    pub fn derivers_of(&self, name: &str) -> &[RecordId] {
        self.by_parent.get(fold_key(name).as_ref()).map_or(&[], Vec::as_slice)
    }

    /// The record `id` named in GDT `gdt` (C# `FindInGdt`).
    pub fn find_in_gdt(&self, gdt: GdtId, name: &str) -> Option<RecordId> {
        self.all_named(name).iter().copied().find(|id| self.records[id.index()].gdt == gdt)
    }

    pub(crate) fn reader_for(&self, gdt: GdtId) -> Reader<'_> {
        Reader { source: &*self.source, enc: self.enc, path: self.gdts[gdt.index()].path.as_deref() }
    }

    pub(crate) fn sidecar_reader(&self, gdt: GdtId) -> Reader<'_> {
        let path = self.gdts[gdt.index()].sidecar.as_ref().and_then(|x| x.path.as_deref());
        Reader { source: &*self.source, enc: self.enc, path }
    }

    /// `id`'s values, read now if they haven't been (and kept from then on).
    pub fn values(&self, id: RecordId) -> &Values {
        let rec = &self.records[id.index()];
        let reader = self.reader_for(rec.gdt);
        rec.contents.values(&|b| reader.read(b))
    }

    /// `id`'s values without keeping them (bulk scans: `prop:` filters, reference scans).
    pub fn scan_values(&self, id: RecordId) -> Cow<'_, Values> {
        let rec = &self.records[id.index()];
        let reader = self.reader_for(rec.gdt);
        rec.contents.scan(&|b| reader.read(b))
    }

    /// One of `id`'s own values (ignoring the key's case).
    pub fn value(&self, id: RecordId, key: &str) -> Option<&str> {
        self.values(id).get(key).map(String::as_str)
    }

    /// The record and a reader for its GDT, borrowed apart so the record can be written while its values load.
    pub(crate) fn split(&mut self, id: RecordId) -> (&mut Record, Reader<'_>) {
        let gdt = self.records[id.index()].gdt;
        let reader = Reader { source: &*self.source, enc: self.enc, path: self.gdts[gdt.index()].path.as_deref() };
        (&mut self.records[id.index()], reader)
    }

    /// Reads `id`'s values into memory and takes them as its baseline, unless it has one (C# `CaptureBaseline`).
    /// Every edit does this first; the compare view and table call it when they first reach a record.
    pub fn capture_baseline(&mut self, id: RecordId) {
        let (rec, reader) = self.split(id);
        rec.contents.capture_baseline(&|b| reader.read(b));
    }

    /// `ids` in the order to read them: by file, then by place in it, so one pass over them reads each GDT once
    /// (AP-TBL-32; the disk cache keeps only the last few files, and rows in match order can hop between many).
    pub fn read_order(&self, ids: &[RecordId]) -> Vec<RecordId> {
        let mut order = ids.to_vec();
        order.sort_by_key(|id| {
            let rec = &self.records[id.index()];
            (rec.gdt.index(), rec.contents.body.map_or(0, |b| b.start))
        });
        order
    }

    /// Reads and keeps the values of `ids`, one file at a time (a table's rows, so value-reference scans find what
    /// they hold and no later pass rereads a file).
    pub fn materialize(&self, ids: &[RecordId]) {
        for id in self.read_order(ids) {
            let _ = self.values(id);
        }
    }

    // ── Index upkeep ────────────────────────────────────────────────────────

    pub(crate) fn index_add(&mut self, id: RecordId) {
        let rec = &self.records[id.index()];
        let list = self.by_name.entry(fold_key(&rec.name).into_owned()).or_default();
        if !list.contains(&id) {
            list.push(id);
        }
        if let Some(p) = &rec.parent {
            let kids = self.by_parent.entry(fold_key(p).into_owned()).or_default();
            if !kids.contains(&id) {
                kids.push(id);
            }
        }
    }

    pub(crate) fn index_remove(&mut self, id: RecordId) {
        let rec = &self.records[id.index()];
        remove_from(&mut self.by_name, &rec.name, id);
        if let Some(p) = &rec.parent {
            remove_from(&mut self.by_parent, p, id);
        }
    }

    /// Re-keys `id` after its name changed from `old`.
    pub(crate) fn index_rename(&mut self, id: RecordId, old: &str) {
        remove_from(&mut self.by_name, old, id);
        let list = self.by_name.entry(fold_key(&self.records[id.index()].name).into_owned()).or_default();
        if !list.contains(&id) {
            list.push(id);
        }
    }

    /// Moves `id` between parent buckets after its parent changed from `old`.
    pub(crate) fn index_reparent(&mut self, id: RecordId, old: Option<&str>) {
        if let Some(old) = old {
            remove_from(&mut self.by_parent, old, id);
        }
        if let Some(p) = &self.records[id.index()].parent {
            let kids = self.by_parent.entry(fold_key(p).into_owned()).or_default();
            if !kids.contains(&id) {
                kids.push(id);
            }
        }
    }

    /// Adds a record to the arena (not yet to any GDT or index).
    pub(crate) fn push_record(&mut self, rec: Record) -> RecordId {
        self.records.push(rec);
        RecordId((self.records.len() - 1) as u32)
    }

    /// Puts `id` into its GDT (in name order) and the indexes, and marks it live.
    pub(crate) fn attach(&mut self, id: RecordId) {
        let gdt = self.records[id.index()].gdt;
        self.records[id.index()].live = true;
        let names: Vec<RecordId> = std::mem::take(&mut self.gdts[gdt.index()].assets);
        let assets = insert_by_name(names, id, |r| &self.records[r.index()].name);
        self.gdts[gdt.index()].assets = assets;
        self.index_add(id);
    }

    /// Takes `id` out of its GDT and the indexes (it keeps its slot, values and history).
    pub(crate) fn detach(&mut self, id: RecordId) {
        let gdt = self.records[id.index()].gdt;
        self.gdts[gdt.index()].assets.retain(|&r| r != id);
        self.index_remove(id);
        self.records[id.index()].live = false;
        self.changed.remove(&id);
        self.events.push(StoreEvent::Removed { record: id });
    }

    /// Moves `id` to another GDT, in name order there.
    pub(crate) fn rehome(&mut self, id: RecordId, to: GdtId) {
        let from = self.records[id.index()].gdt;
        self.gdts[from.index()].assets.retain(|&r| r != id);
        self.records[id.index()].gdt = to;
        let names: Vec<RecordId> = std::mem::take(&mut self.gdts[to.index()].assets);
        let assets = insert_by_name(names, id, |r| &self.records[r.index()].name);
        self.gdts[to.index()].assets = assets;
    }
}

/// A type the `weapon` family covers (C# `ExtensionManifest.IsWeapon`: ends with `weapon`).
pub fn is_weapon_type(type_name: &str) -> bool {
    let t = type_name.as_bytes();
    t.len() >= 6 && t[t.len() - 6..].eq_ignore_ascii_case(b"weapon")
}

fn remove_from(map: &mut HashMap<String, Vec<RecordId>>, key: &str, id: RecordId) {
    let folded = fold_key(key);
    if let Some(list) = map.get_mut(folded.as_ref()) {
        list.retain(|&r| r != id);
        if list.is_empty() {
            map.remove(folded.as_ref());
        }
    }
}

/// C# `string.CompareOrdinal`: UTF-16 code units.
pub(crate) fn ordinal_cmp(a: &str, b: &str) -> std::cmp::Ordering {
    if a.is_ascii() && b.is_ascii() {
        return a.cmp(b);
    }
    a.encode_utf16().cmp(b.encode_utf16())
}

/// Adds `id` in ordinal name order without re-sorting (C# `InsertByName`); a list out of order (a rename, or file
/// order from loading) is sorted whole first, as re-sorting would give.
fn insert_by_name<'a>(mut assets: Vec<RecordId>, id: RecordId, name: impl Fn(RecordId) -> &'a str) -> Vec<RecordId> {
    let sorted = assets.windows(2).all(|w| ordinal_cmp(name(w[0]), name(w[1])) != std::cmp::Ordering::Greater);
    if !sorted {
        assets.push(id);
        assets.sort_by(|a, b| ordinal_cmp(name(*a), name(*b)));
        return assets;
    }
    let at = assets.partition_point(|r| ordinal_cmp(name(*r), name(id)) != std::cmp::Ordering::Greater);
    assets.insert(at, id);
    assets
}
