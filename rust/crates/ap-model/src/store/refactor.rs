//! New asset, new GDT, rename with reference updates, duplicate, and what references an asset (C#
//! `MainViewModel.Shell.cs` and the refactoring ops of `MainViewModel.cs`: `CreateAsset`, `CreateGdt`, `RenameTab`,
//! `DuplicateAsset`, `ReferencesTo`, `FindReferencesAsync`). The dialogs are the app's; the rules are here.
//!
//! Kept from 0.4.4: a rename and a duplicate are not undo steps (they are structural edits Discard all reverses, and
//! the journal keeps); a rename rewrites references only in assets whose values are in memory, plus those the
//! caller's corpus scan found ([`AssetStore::scan_references`]); a new material asset doesn't get its techset's
//! seeded values here (`Techsetdefs.SeedNewAsset` belongs with the techset library).

use std::path::Path;

use ap_gdt::edits::{eq_ignore_case, fold_key};
use ap_gdt::lex::PropertyReader;

use super::{AssetStore, GdtFile, OpKind, StoreEvent};
use crate::record::{Contents, GdtId, Record, RecordId, Values};

/// Why a rename can't go ahead, in the dialog's words.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum RenameError {
    #[error("Type a name.")]
    Empty,
    #[error("{0} already exists.")]
    Exists(String),
}

/// What a rename did.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RenameReport {
    pub from: String,
    pub to: String,
    /// References rewritten: derivers re-pointed plus values changed.
    pub updated: usize,
    /// Records whose values were rewritten (they now show as changed).
    pub rewritten: Vec<RecordId>,
}

impl RenameReport {
    /// The status line (C# `RenameTab`).
    pub fn status(&self) -> String {
        let s = if self.updated == 1 { "" } else { "s" };
        format!("Renamed {} → {} · updated {} reference{s}", self.from, self.to, self.updated)
    }
}

/// Asset and GDT names are identifiers, sanitised as typed (AP-BRW-34): lowercased; space and `-` become `_`; only
/// `a-z 0-9 _` (and `.` for a GDT name) kept.
pub fn sanitize_identifier(value: &str, allow_dot: bool) -> String {
    let mut out = String::with_capacity(value.len());
    for raw in value.chars() {
        for c in raw.to_lowercase() {
            match c {
                ' ' | '-' => out.push('_'),
                '_' | 'a'..='z' | '0'..='9' => out.push(c),
                '.' if allow_dot => out.push(c),
                _ => {}
            }
        }
    }
    out
}

/// `name.gdt` for a typed GDT name (the suffix added unless it is there, ignoring case).
fn gdt_file_name(name: &str) -> String {
    if name.len() >= 4 && name[name.len() - 4..].eq_ignore_ascii_case(".gdt") {
        name.to_owned()
    } else {
        format!("{name}.gdt")
    }
}

fn short_name(name: &str) -> &str {
    name.rsplit(['/', '\\']).next().unwrap_or(name)
}

impl AssetStore {
    /// Why `name` can't be a new asset (C# `NewNameProblem`), or `None`.
    pub fn new_asset_problem(&self, name: &str) -> Option<String> {
        if name.is_empty() {
            return None;
        }
        self.find(name).map(|_| format!("{name} already exists."))
    }

    /// Why `name` can't be a new GDT, or `None`: a GDT with that file name is loaded.
    pub fn new_gdt_problem(&self, name: &str) -> Option<String> {
        if name.is_empty() {
            return None;
        }
        let file = gdt_file_name(name);
        let short = short_name(&file);
        self.gdts().any(|(_, g)| eq_ignore_case(short_name(&g.name), short)).then(|| format!("{file} already exists."))
    }

    /// New asset (AP-BRW-35): a root asset of `type_name` in `gdt` holding every schema default (APE writes all fields
    /// of a root). `Err` with the dialog's message.
    pub fn create_asset(&mut self, name: &str, type_name: &str, gdt: GdtId) -> Result<RecordId, String> {
        let name = name.trim();
        if name.is_empty() {
            return Err("Type a name for the asset.".into());
        }
        if let Some(problem) = self.new_asset_problem(name) {
            return Err(problem);
        }
        if type_name.is_empty() {
            return Err("Pick a type.".into());
        }
        let mut values = Values::new();
        if let Some(schema) = self.schema(type_name) {
            for def in &schema.properties {
                values.insert(def.key.as_str(), def.default.clone());
            }
        }
        let ty = self.intern(type_name);
        let id = self.push_record(Record::new(name.to_owned(), ty, None, gdt, Contents::in_memory(values.clone())));
        self.attach(id);
        let gdt_name = self.gdts[gdt.index()].name.clone();
        self.push_op(OpKind::Add { record: id, gdt_name, from: None, values, extension: None });
        self.touch();
        Ok(id)
    }

    /// New GDT (AP-BRW-36): `source_data/<name>.gdt` live (`in_source_data`), else the bare name. Written as
    /// `{\r\n}\r\n` by the next save. `Err` with the dialog's message.
    pub fn create_gdt(&mut self, name: &str, in_source_data: bool) -> Result<GdtId, String> {
        let name = name.trim();
        if name.is_empty() {
            return Err("Type a name for the GDT.".into());
        }
        if let Some(problem) = self.new_gdt_problem(name) {
            return Err(problem);
        }
        let file = gdt_file_name(name);
        let full = if in_source_data { format!("source_data/{file}") } else { file };
        let mut g = GdtFile::new(full, None, None);
        g.created = true;
        self.gdts.push(g);
        let id = GdtId((self.gdts.len() - 1) as u32);
        self.push_op(OpKind::NewGdt { gdt: id });
        self.touch();
        Ok(id)
    }

    /// The first `.gdtx` holding extension data under `name` (which no asset has), by file name, or `None`.
    pub fn orphan_block_file(&self, name: &str) -> Option<String> {
        self.gdts().find_map(|(_, g)| {
            g.sidecar.as_ref().filter(|x| x.has_blocks_of(name)).map(|_| format!("{}x", short_name(&g.name)))
        })
    }

    /// A free name for a copy (C# `FreeName`): `base`, then `base2`, `base3`… A name only extension data still has
    /// isn't free either: the copy would read that data as its own.
    pub fn free_name(&self, base: &str) -> String {
        let mut name = base.to_owned();
        let mut n = 2;
        while self.find(&name).is_some() || self.orphan_block_file(&name).is_some() {
            name = format!("{base}{n}");
            n += 1;
        }
        name
    }

    /// Records referencing `name` that the store can tell without reading files (C# `ReferencesTo`): derivers, and
    /// assets whose values are in memory holding `name` as a value. Delete refuses on these at once (AP-BRW-41).
    pub fn references_to(&self, name: &str, exclude: Option<RecordId>) -> Vec<RecordId> {
        let mut out: Vec<RecordId> = self.derivers_of(name).iter().copied().filter(|&r| Some(r) != exclude).collect();
        for (id, rec) in self.records() {
            if Some(id) == exclude || out.contains(&id) {
                continue;
            }
            if let Some(values) = rec.contents.values.get()
                && values.iter().any(|(_, v)| eq_ignore_case(v, name))
            {
                out.push(id);
            }
        }
        out
    }

    /// Every asset referencing `name` as its parent or by any value, across the whole corpus (C#
    /// `FindReferencesAsync`'s scan): values in memory are checked there (session edits count), the rest are read from
    /// their bodies without being kept. Results in GDT order. A name the code page can't hold refers to nothing.
    pub fn scan_references(&self, name: &str, exclude: Option<RecordId>) -> Vec<RecordId> {
        let Ok(needle) = self.enc.encode(name) else { return Vec::new() };
        let mut out = Vec::new();
        for (_, g) in self.gdts() {
            let path = g.path.as_deref();
            for &id in &g.assets {
                if Some(id) == exclude {
                    continue;
                }
                let rec = &self.records[id.index()];
                if rec.parent.as_deref().is_some_and(|p| eq_ignore_case(p, name)) {
                    out.push(id);
                    continue;
                }
                let hit = match (rec.contents.values.get(), rec.contents.body, path) {
                    (Some(values), _, _) => values.iter().any(|(_, v)| eq_ignore_case(v, name)),
                    (None, Some(body), Some(path)) => self.raw_refers(path, body, &needle),
                    _ => false,
                };
                if hit {
                    out.push(id);
                }
            }
        }
        out
    }

    fn raw_refers(&self, path: &Path, body: crate::record::BodyRef, needle: &[u8]) -> bool {
        let Some(bytes) = self.source.read(path, body.start..body.start + body.len) else { return false };
        PropertyReader::new(&bytes).any(|(_, v)| v.len() == needle.len() && ascii_eq_ignore_case(v, needle))
    }

    /// Rename (AP-BRW-38): the asset takes `new_name`; its extension blocks follow (blocks of no asset under the new
    /// name are replaced); derivers are re-pointed; and every in-memory value equal to the old name, plus the values of
    /// `scanned` (referrers a corpus scan found in assets nobody opened), is rewritten. Emits
    /// [`StoreEvent::Renamed`] so pins, recents and history follow (0.4.4 left them on the old name).
    pub fn rename(&mut self, id: RecordId, new_name: &str, scanned: &[RecordId]) -> Result<RenameReport, RenameError> {
        let new_name = new_name.trim();
        if new_name.is_empty() {
            return Err(RenameError::Empty);
        }
        let old = self.records[id.index()].name.clone();
        if eq_ignore_case(new_name, &old) {
            return Ok(RenameReport { from: old.clone(), to: old, updated: 0, rewritten: Vec::new() });
        }
        if self.find(new_name).is_some() {
            return Err(RenameError::Exists(new_name.to_owned()));
        }
        // Referrers in GDTs nobody opened are read into memory and marked edited, so they show as changed and survive
        // a reload; the pass below rewrites them with every other in-memory record.
        for &r in scanned {
            if !self.records[r.index()].contents.is_materialized() {
                self.capture_baseline(r);
                self.records[r.index()].session_edits = true;
            }
        }
        let mut updated = self.rename_core(id, new_name);
        let mut rewritten = Vec::new();
        let folded_old = fold_key(&old).into_owned();
        for i in 0..self.records.len() {
            let r = RecordId(i as u32);
            let rec = &self.records[i];
            if r == id || !rec.live || rec.stock.is_some() {
                continue;
            }
            let Some(values) = rec.contents.values.get() else { continue };
            let keys: Vec<String> =
                values.iter().filter(|(_, v)| fold_key(v) == folded_old).map(|(k, _)| k.to_owned()).collect();
            if keys.is_empty() {
                continue;
            }
            self.capture_baseline(r);
            let (rec, reader) = self.split(r);
            for k in keys {
                rec.contents.set(&k, Some(new_name), &|b| reader.read(b));
                updated += 1;
            }
            rewritten.push(r);
        }
        self.recount(rewritten.iter().copied());
        self.touch();
        Ok(RenameReport { from: old, to: new_name.to_owned(), updated, rewritten })
    }

    /// The rename itself, without rewriting values (a journal replays those as the referrers' own changes): the name,
    /// the index, the extension blocks, the derivers, the op and the event. Returns how many derivers were re-pointed.
    pub(crate) fn rename_core(&mut self, id: RecordId, new_name: &str) -> usize {
        let old = std::mem::replace(&mut self.records[id.index()].name, new_name.to_owned());
        self.index_rename(id, &old);
        let gdt = self.records[id.index()].gdt;
        let path = self.sidecar_reader(gdt).path.map(Path::to_path_buf);
        let replaced = match self.gdts[gdt.index()].sidecar.as_mut() {
            Some(x) => {
                let reader = super::Reader { source: &*self.source, enc: self.enc, path: path.as_deref() };
                x.rename(&old, new_name, &|b| reader.read(b))
            }
            None => Vec::new(),
        };
        let mut reparented = Vec::new();
        for d in self.derivers_of(&old).to_vec() {
            if d == id {
                continue;
            }
            self.records[d.index()].parent = Some(new_name.to_owned());
            self.index_reparent(d, Some(&old));
            reparented.push(d);
        }
        let n = reparented.len();
        let gdt_name = self.gdts[gdt.index()].name.clone();
        self.events.push(StoreEvent::Renamed { record: id, from: old.clone(), to: new_name.to_owned() });
        self.push_op(OpKind::Rename { record: id, gdt_name, old, new: new_name.to_owned(), reparented, replaced });
        self.touch();
        n
    }

    /// Duplicate (AP-BRW-37): a copy named `<name>_copy` (then `_copy2`, …) in the same GDT with all its values (a
    /// derived copy keeps its parent and only its own values) and its extension data.
    pub fn duplicate(&mut self, source: RecordId) -> Result<RecordId, String> {
        let src = &self.records[source.index()];
        let gdt = src.gdt;
        if !self.gdts[gdt.index()].live {
            return Err(format!(
                "Can't duplicate {}: its GDT “{}” is no longer loaded.",
                src.name,
                self.gdts[gdt.index()].name
            ));
        }
        let name = self.free_name(&format!("{}_copy", src.name));
        let from = src.name.clone();
        let (ty, parent) = (src.type_name.clone(), src.parent.clone());
        let values = self.values(source).clone();
        let extension = self.extension_values_of(source);
        let id = self.push_record(Record::new(name.clone(), ty, parent, gdt, Contents::in_memory(values.clone())));
        self.attach(id);
        if let Some(ext) = &extension {
            self.sidecar_mut(gdt).add(&name, ext);
        }
        let gdt_name = self.gdts[gdt.index()].name.clone();
        self.push_op(OpKind::Add { record: id, gdt_name, from: Some(from), values, extension });
        self.touch();
        Ok(id)
    }

    /// `id`'s extension values per extension id, as its blocks hold them now; `None` when it has none.
    pub fn extension_values_of(&self, id: RecordId) -> Option<crate::sidecar::ExtensionValues> {
        let rec = &self.records[id.index()];
        let x = self.gdts[rec.gdt.index()].sidecar.as_ref()?;
        let reader = self.sidecar_reader(rec.gdt);
        x.values_of(&rec.name, &|b| reader.read(b))
    }
}

/// Asset names are plain ASCII identifiers, so raw value bytes compare as they are (C# `AsciiEqualsIgnoreCase`).
fn ascii_eq_ignore_case(a: &[u8], b: &[u8]) -> bool {
    a.iter().zip(b).all(|(&x, &y)| x == y || ((x | 0x20) == (y | 0x20) && (x | 0x20).is_ascii_lowercase()))
}
