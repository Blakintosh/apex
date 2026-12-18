//! What the watcher's on-disk changes do to the session (C# `MainViewModel.ApplyDiskBatch`, `ApplyDiskChange`,
//! `ApplyDiskDeletion`, AP-SAVE-25). The app re-indexes changed files off the UI thread, drops the ones whose hash is
//! what Apex itself last wrote, and hands the rest in as one batch.
//!
//! Records are matched by the name they have in the file, so a session rename keeps its record. Then: a session
//! rename, re-parent or class change wins over the file's header until saved; an edited record keeps its values (it
//! points at its new body, and a save reports what overlaps); one viewed but not edited reads as the file now and is
//! rebased (another program's change isn't the user's); one never read just forgets its old body; an edited record
//! the file no longer has is kept; an asset made this session is left alone; an asset moved away this session stays
//! moved (its ghost follows the file).
//!
//! Fixed from 0.4.4: a GDT deleted on disk no longer takes unsaved edits with it. Its records with edits, and assets
//! made in it this session, stay; the GDT becomes one the next save creates (at the same place), with those assets
//! written whole. 0.4.4 dropped the GDT and every edit in it silently. A GDT with nothing unsaved goes, as before.

use std::path::PathBuf;

use ap_gdt::edits::{eq_ignore_case, fold_key};
use ap_gdt::index::IndexedAsset;
use ap_gdt::stamp::Stamp;

use super::load::{body_ref, disk_ref, header_parts};
use super::{AssetStore, GdtFile, OpKind, StoreEvent, ordinal_cmp};
use crate::record::{Contents, GdtId, Record, RecordId};
use crate::sidecar::EXTENSION;

/// One re-indexed file from the watcher: a `.gdt` or a `.gdtx`.
#[derive(Clone, Debug)]
pub struct DiskChange {
    /// Relative to the install, as the catalog names it (`source_data/a.gdt`, `source_data/a.gdtx`).
    pub name: String,
    pub path: PathBuf,
    pub stamp: Option<Stamp>,
    pub assets: Vec<IndexedAsset>,
}

/// What a batch changed, for the status line and the views.
#[derive(Clone, Debug, Default)]
pub struct ReloadReport {
    /// GDTs re-read (name as listed).
    pub reloaded: Vec<(GdtId, String)>,
    /// GDTs removed with their file.
    pub removed: Vec<String>,
    /// GDTs deleted on disk whose unsaved edits were kept (the next save creates the file again).
    pub kept: Vec<(GdtId, String)>,
    /// `.gdtx` files re-read or gone.
    pub sidecars: Vec<String>,
    /// Records re-read and rebased (viewed, not edited): their open tabs re-read them.
    pub rebased: Vec<RecordId>,
}

impl ReloadReport {
    pub fn is_empty(&self) -> bool {
        self.reloaded.is_empty() && self.removed.is_empty() && self.kept.is_empty() && self.sidecars.is_empty()
    }

    /// The status line (C# `ApplyDiskBatch`), `asset_count` giving a GDT's asset count now.
    pub fn status(&self, asset_count: impl Fn(GdtId) -> usize) -> Option<String> {
        let plural = |n: usize, noun: &str| if n == 1 { format!("1 {noun}") } else { format!("{n} {noun}s") };
        let removed = self.removed.len() + self.kept.len();
        let first_removed = self.removed.first().or(self.kept.first().map(|(_, n)| n));
        Some(match (self.reloaded.len(), removed) {
            (0, 0) if self.sidecars.len() == 1 => format!("Reloaded {}: it changed on disk", self.sidecars[0]),
            (0, 0) if !self.sidecars.is_empty() => {
                format!("Reloaded {} extension files changed on disk", self.sidecars.len())
            }
            (0, 0) => return None,
            (1, 0) => {
                let (id, name) = &self.reloaded[0];
                format!("Reloaded {name}: it changed on disk ({})", plural(asset_count(*id), "asset"))
            }
            (0, 1) => format!("Removed {}: it was deleted on disk", first_removed.map_or("", String::as_str)),
            (n, 0) => format!("Reloaded {} that changed on disk", plural(n, "GDT")),
            (0, m) => format!("Removed {} that were deleted on disk", plural(m, "GDT")),
            (n, m) => format!(
                "Reloaded {} that changed on disk and removed {} deleted there",
                plural(n, "GDT"),
                plural(m, "GDT")
            ),
        })
    }
}

fn is_sidecar_name(name: &str) -> bool {
    name.len() >= EXTENSION.len() && name[name.len() - EXTENSION.len()..].eq_ignore_ascii_case(EXTENSION)
}

impl AssetStore {
    /// Applies one settled burst of on-disk changes: deleted GDTs, changed GDTs, then their sidecars (so a GDT and its
    /// `.gdtx` arriving together find each other). A file whose stamp the session already has is skipped (a save's
    /// commit got there first). A GDT re-read without its `.gdtx` that has one on disk should be passed with it.
    pub fn apply_disk_batch(&mut self, changes: Vec<DiskChange>, deleted: &[String]) -> ReloadReport {
        let mut report = ReloadReport::default();
        for name in deleted.iter().filter(|n| !is_sidecar_name(n)) {
            self.apply_disk_deletion(name, &mut report);
        }
        let (sidecars, gdts): (Vec<DiskChange>, Vec<DiskChange>) =
            changes.into_iter().partition(|c| is_sidecar_name(&c.name));
        for c in gdts {
            if let (Some(s), Some(g)) = (c.stamp, self.find_gdt(&c.name))
                && self.gdts[g.index()].stamp == Some(s)
            {
                continue;
            }
            let name = c.name.clone();
            let (id, rebased) = self.apply_disk_change(c);
            report.rebased.extend(rebased);
            report.reloaded.push((id, name));
        }
        for name in deleted.iter().filter(|n| is_sidecar_name(n)) {
            let Some(owner) = self.find_gdt(&name[..name.len() - 1]) else { continue };
            if let Some(x) = self.gdts[owner.index()].sidecar.as_mut()
                && x.path.is_some()
            {
                x.remove_file();
                report.sidecars.push(name.clone());
            }
        }
        for c in sidecars {
            let Some(owner) = self.find_gdt(&c.name[..c.name.len() - 1]) else { continue };
            if c.stamp.is_some() && self.gdts[owner.index()].sidecar.as_ref().and_then(|x| x.stamp) == c.stamp {
                continue;
            }
            let reader = super::Reader { source: &*self.source, enc: self.enc, path: Some(c.path.as_path()) };
            let x = self.gdts[owner.index()].sidecar.get_or_insert_with(Default::default);
            x.apply_file(c.path.clone(), c.stamp, &c.assets, &|b| reader.read(b));
            report.sidecars.push(c.name);
        }
        let owners: Vec<RecordId> = report
            .sidecars
            .iter()
            .filter_map(|n| self.find_gdt(&n[..n.len() - 1]))
            .flat_map(|g| self.gdts[g.index()].assets.clone())
            .collect();
        self.recount(owners);
        if !report.is_empty() {
            self.touch();
        }
        report
    }

    /// Applies one re-indexed GDT (never writes back). Returns the GDT and the records rebased.
    fn apply_disk_change(&mut self, c: DiskChange) -> (GdtId, Vec<RecordId>) {
        let gdt = match self.find_gdt(&c.name) {
            Some(g) => g,
            None => {
                self.gdts.push(GdtFile::new(c.name.clone(), None, None));
                GdtId((self.gdts.len() - 1) as u32)
            }
        };
        let stamp = c.stamp;
        {
            let g = &mut self.gdts[gdt.index()];
            g.path = Some(c.path.clone());
            g.stamp = stamp;
            g.created = false;
        }
        // Matched by the name they have in the file; assets made this session aren't in it and stay as they are.
        let mut existing: std::collections::HashMap<String, RecordId> = std::collections::HashMap::new();
        for &a in &self.gdts[gdt.index()].assets {
            let rec = &self.records[a.index()];
            match &rec.disk {
                Some(d) => {
                    existing.insert(fold_key(&d.name).into_owned(), a);
                }
                None if stamp.is_none() => {
                    existing.insert(fold_key(&rec.name).into_owned(), a);
                }
                None => {}
            }
        }
        let ghosts = self.ghosts_in(gdt);
        let mut seen = std::collections::HashSet::new();
        let mut structural = false;
        let mut rebased = Vec::new();
        for e in &c.assets {
            seen.insert(fold_key(&e.name).into_owned());
            // An asset moved to another GDT and not saved yet is still in this file: it stays moved (the save deletes it
            // here), and its old copy is found where it now sits.
            if let Some((op, _)) = ghosts.iter().find(|(_, n)| eq_ignore_case(n, &e.name)) {
                if let OpKind::Move { ghost: Some(g), .. } = &mut self.ops[*op].kind
                    && stamp.is_some()
                {
                    g.disk = disk_ref(e, stamp);
                }
                continue;
            }
            let (ty, parent) = header_parts(&e.kind);
            let disk = disk_ref(e, stamp);
            let body = body_ref(e);
            if let Some(&id) = existing.get(fold_key(&e.name).as_ref()) {
                if self.rebind_survivor(id, ty, parent, disk, body) {
                    rebased.push(id);
                }
            } else {
                let ty = self.intern(ty);
                let mut rec = Record::new(e.name.clone(), ty, parent, gdt, Contents::on_disk(body));
                rec.disk = disk;
                let id = self.push_record(rec);
                self.gdts[gdt.index()].assets.push(id);
                self.index_add(id);
                structural = true;
            }
        }
        // Records that vanished from the file go, unless they hold unsaved edits (saving then asks: never a silent loss).
        let eligible: std::collections::HashSet<RecordId> = existing.values().copied().collect();
        let removed: Vec<RecordId> = self.gdts[gdt.index()]
            .assets
            .iter()
            .copied()
            .filter(|a| {
                let rec = &self.records[a.index()];
                let name = rec.disk.as_ref().map_or(&rec.name, |d| &d.name);
                eligible.contains(a) && !rec.session_edits && !seen.contains(fold_key(name).as_ref())
            })
            .collect();
        let mut seeds = self.gdts[gdt.index()].assets.clone();
        for &a in &removed {
            seeds.extend(self.derivers_of(&self.records[a.index()].name).iter().copied());
            self.detach(a);
            structural = true;
        }
        if structural {
            let mut assets = std::mem::take(&mut self.gdts[gdt.index()].assets);
            assets.sort_by(|a, b| ordinal_cmp(&self.records[a.index()].name, &self.records[b.index()].name));
            self.gdts[gdt.index()].assets = assets;
        }
        seeds.retain(|s| self.records[s.index()].live);
        self.resolve_types_from(seeds);
        (gdt, rebased)
    }

    /// Points a surviving record at its body as the file has it now. Returns whether it was re-read and rebased.
    fn rebind_survivor(
        &mut self,
        id: RecordId,
        ty: &str,
        parent: Option<String>,
        disk: Option<ap_gdt::edits::DiskRef>,
        body: Option<crate::record::BodyRef>,
    ) -> bool {
        let header_edited = self.records[id.index()].header_edited();
        let ty = self.intern(ty);
        let rec = &mut self.records[id.index()];
        rec.disk = disk;
        if !header_edited {
            let old_parent = rec.parent.take();
            rec.parent = parent;
            rec.type_name = ty;
            let changed = match (&old_parent, &rec.parent) {
                (Some(a), Some(b)) => !eq_ignore_case(a, b),
                (None, None) => false,
                _ => true,
            };
            if changed {
                self.index_reparent(id, old_parent.as_deref());
            }
        }
        let (rec, reader) = self.split(id);
        rec.contents.body = body;
        if rec.session_edits {
            return false;
        }
        if rec.contents.baseline.is_some() && rec.contents.is_materialized() {
            // Seen this session but not edited: it reads as the file now, and that is what "changed" is measured against.
            let now = body.map_or_else(Default::default, |b| reader.read(b));
            rec.contents.replace(now.clone());
            rec.contents.rebase(Some(now));
            return true;
        }
        rec.contents.drop_materialized();
        false
    }

    /// A GDT removed on disk. Records with unsaved edits and assets made this session stay (see the module docs).
    fn apply_disk_deletion(&mut self, name: &str, report: &mut ReloadReport) {
        let Some(gdt) = self.find_gdt(name) else { return };
        let members = self.gdts[gdt.index()].assets.clone();
        let (kept, dropped): (Vec<RecordId>, Vec<RecordId>) = members.into_iter().partition(|a| {
            let rec = &self.records[a.index()];
            rec.session_edits || rec.disk.is_none()
        });
        let mut seeds = Vec::new();
        for &a in &dropped {
            seeds.extend(self.derivers_of(&self.records[a.index()].name).iter().copied());
            self.detach(a);
        }
        // Old copies of assets moved out of this file are gone with it: nothing left for a save to delete there.
        for op in &mut self.ops {
            if let OpKind::Move { ghost: Some(g), .. } = &mut op.kind
                && g.gdt == gdt
            {
                g.disk = None;
            }
        }
        if kept.is_empty() {
            self.gdts[gdt.index()].live = false;
            self.events.push(StoreEvent::GdtRemoved { gdt });
            report.removed.push(name.to_owned());
        } else {
            let g = &mut self.gdts[gdt.index()];
            g.path = None;
            g.stamp = None;
            g.created = true;
            for &a in &kept {
                let (rec, reader) = self.split(a);
                // Everything it holds must be in memory now: the file is gone.
                rec.contents.values(&|b| reader.read(b));
                rec.contents.body = None;
                rec.disk = None;
            }
            report.kept.push((gdt, name.to_owned()));
        }
        seeds.retain(|s| self.records[s.index()].live);
        self.resolve_types_from(seeds);
    }
}
