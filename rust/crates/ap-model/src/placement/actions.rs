//! The placement actions themselves (C# `CopyAssetsInto`, `MoveAssetsInto`, `DeriveAsset`, `UnderiveAsset`, `DeleteNow`,
//! `ReverseOp`): each makes its structural op and pushes one step on the placement stack.

use ap_gdt::edits::eq_ignore_case;

use super::{StepKind, reader_path, short};
use crate::record::{Contents, GdtId, Record, RecordId, Timestamp, Values};
use crate::store::{AssetStore, OpId, OpKind, Reader, StoreEvent, UNKNOWN_TYPE};

impl AssetStore {
    // ── Copy, Paste, Duplicate to… (AP-BRW-37, AP-BRW-39) ──────────────────

    /// Copies of `sources` in `gdt`, named as Duplicate names them, with their extension data; a derived copy keeps
    /// its parent and only its own values. One placement step. Returns the copies (open the first) and the status.
    pub fn copy_into(&mut self, sources: &[RecordId], gdt: GdtId, now: Timestamp) -> (Vec<RecordId>, String) {
        let gdt_name = self.gdts[gdt.index()].name.clone();
        let mut clones = Vec::new();
        let mut ops = Vec::new();
        let mut froms = Vec::new();
        let live: Vec<RecordId> = sources.iter().copied().filter(|s| self.is_live(*s)).collect();
        for source in live {
            let src = &self.records[source.index()];
            let name = self.free_name(&format!("{}_copy", src.name));
            let (ty, parent, from) = (src.type_name.clone(), src.parent.clone(), src.name.clone());
            let values = self.scan_values(source).into_owned();
            let extension = self.extension_values_of(source);
            let clone =
                self.push_record(Record::new(name.clone(), ty, parent, gdt, Contents::in_memory(values.clone())));
            if let Some(ext) = &extension {
                self.sidecar_mut(gdt).add(&name, ext);
            }
            self.attach(clone);
            ops.push(self.push_op(OpKind::Add {
                record: clone,
                gdt_name: gdt_name.clone(),
                from: Some(from.clone()),
                values,
                extension: extension.clone(),
            }));
            clones.push((clone, from.clone(), extension));
            froms.push(from);
        }
        if clones.is_empty() {
            return (Vec::new(), String::new());
        }
        let ids: Vec<RecordId> = clones.iter().map(|(c, _, _)| *c).collect();
        let first = self.records[ids[0].index()].name.clone();
        let done = if ids.len() == 1 {
            format!("Copied {} into {} as {first}", froms[0], short(&gdt_name))
        } else {
            format!("Copied {} assets into {}", ids.len(), short(&gdt_name))
        };
        let undone = if ids.len() == 1 {
            format!("Removed the copy {first}")
        } else {
            format!("Removed the {} copies", ids.len())
        };
        self.placement.push(StepKind::Copy { gdt, clones, ops }, done.clone(), undone, now);
        self.touch();
        (ids, done)
    }

    // ── Cut/Paste, Move to… (AP-BRW-39) ─────────────────────────────────────

    /// Moves `records` into `to` under the same names, so every reference stays valid; on save each is written in its
    /// new GDT and deleted from its old one. Moving an asset back to the GDT whose file still holds it cancels the
    /// move. One placement step. `Err` with the status or alert text when nothing moved.
    pub fn move_into(&mut self, records: &[RecordId], to: GdtId, now: Timestamp) -> Result<String, String> {
        let to_name = self.gdts[to.index()].name.clone();
        let moving: Vec<RecordId> =
            records.iter().copied().filter(|r| self.is_live(*r) && self.records[r.index()].gdt != to).collect();
        if moving.is_empty() {
            return Err(match records {
                [one] => format!("{} is already in {}", self.records[one.index()].name, short(&to_name)),
                _ => format!("They're already in {}", short(&to_name)),
            });
        }
        if let Some(why) = self.move_clash(&moving, to) {
            return Err(why);
        }
        let from: Vec<GdtId> = moving.iter().map(|r| self.records[r.index()].gdt).collect();
        let backs = self.move_all(&moving, to);
        let names: Vec<String> = moving.iter().map(|r| self.records[r.index()].name.clone()).collect();
        let done = match names.as_slice() {
            [one] => format!("Moved {one} to {}", short(&to_name)),
            _ => format!("Moved {} assets to {}", names.len(), short(&to_name)),
        };
        let undone = match names.as_slice() {
            [one] => format!("Moved {one} back to {}", short(&self.gdts[from[0].index()].name)),
            _ => format!("Moved {} assets back", names.len()),
        };
        self.placement.push(StepKind::Move { records: moving, to, from, backs }, done.clone(), undone, now);
        self.touch();
        Ok(done)
    }

    /// A GDT can't hold two assets by one name: the alert when moving `moving` into `to` would make it.
    fn move_clash(&self, moving: &[RecordId], to: GdtId) -> Option<String> {
        let ghosts = self.ghosts_in(to);
        let to_short = short(&self.gdts[to.index()].name);
        for &r in moving {
            let name = &self.records[r.index()].name;
            let taken = self.gdts[to.index()]
                .assets
                .iter()
                .any(|a| *a != r && eq_ignore_case(&self.records[a.index()].name, name));
            let ghost = ghosts.iter().any(|(op, g)| eq_ignore_case(g, name) && self.ops[*op].record() != Some(r));
            if taken || ghost {
                return Some(format!(
                    "Can't move {name}: {to_short} already has an asset by that name. Rename one of them first."
                ));
            }
        }
        for (i, &r) in moving.iter().enumerate() {
            let name = &self.records[r.index()].name;
            if moving[i + 1..].iter().any(|o| eq_ignore_case(&self.records[o.index()].name, name)) {
                return Some(format!(
                    "Can't move these together: two of them are named {name}, and one GDT can't hold both. Rename one of them first."
                ));
            }
        }
        None
    }

    // ── Derive / Underive (AP-BRW-40) ───────────────────────────────────────

    /// APE's Derive: a new asset in `source`'s GDT with `source` as its parent and no values of its own. One placement
    /// step. Returns the new asset (open it on its Overrides view) and the status.
    pub fn derive(&mut self, source: RecordId, now: Timestamp) -> Result<(RecordId, String), String> {
        let src = &self.records[source.index()];
        if !src.live || !self.gdts[src.gdt.index()].live {
            return Err(String::new());
        }
        if eq_ignore_case(&src.type_name, UNKNOWN_TYPE) {
            return Err(format!(
                "Can't derive from {}: Apex doesn't know its type, because its parent isn't in any loaded GDT.",
                src.name
            ));
        }
        let gdt = src.gdt;
        let (ty, from) = (src.type_name.clone(), src.name.clone());
        let name = self.free_name(&format!("{from}_derived"));
        let id = self.push_record(Record::new(
            name.clone(),
            ty,
            Some(from.clone()),
            gdt,
            Contents::in_memory(Values::new()),
        ));
        let op = self.add_derived(id, gdt);
        let done = format!("Derived {name} from {from}. F2 renames it.");
        self.placement.push(
            StepKind::Derive { record: id, gdt, op: Some(op) },
            done.clone(),
            format!("Removed {name}"),
            now,
        );
        self.touch();
        Ok((id, done))
    }

    pub(super) fn add_derived(&mut self, id: RecordId, gdt: GdtId) -> OpId {
        self.attach(id);
        let gdt_name = self.gdts[gdt.index()].name.clone();
        let values = self.values(id).clone();
        self.push_op(OpKind::Add { record: id, gdt_name, from: None, values, extension: None })
    }

    /// APE's Underive: the asset takes every value it inherits as its own (own, else nearest ancestor's, else the
    /// schema default) and no longer has a parent; on save its header becomes a root asset's. One placement step.
    pub fn underive(&mut self, id: RecordId, now: Timestamp) -> Result<String, String> {
        let rec = &self.records[id.index()];
        let Some(parent) = rec.parent.clone() else { return Err(String::new()) };
        if !rec.live {
            return Err(String::new());
        }
        let name = rec.name.clone();
        let flat = if eq_ignore_case(&rec.type_name, UNKNOWN_TYPE) { None } else { self.flattened_values(id) };
        let Some(flat) = flat else {
            return Err(format!(
                "Can't underive {name}: its parent {parent} isn't in any loaded GDT, so Apex can't read what it inherits."
            ));
        };
        let op = self.underive_op(id, flat);
        let done = format!("Underived {name}: it holds every value it inherited from {parent} and has no parent");
        let undone = format!("{name} derives from {parent} again");
        self.placement.push(StepKind::Underive { record: id, parent, op: Some(op) }, done.clone(), undone, now);
        self.touch();
        Ok(done)
    }

    pub(super) fn underive_op(&mut self, id: RecordId, flat: Values) -> OpId {
        self.capture_baseline(id);
        let old_values = self.values(id).clone();
        let rec = &mut self.records[id.index()];
        let old_parent = rec.parent.take().unwrap_or_default();
        rec.contents.replace(flat.clone());
        rec.contents.touched = true;
        let gdt_name = self.gdts[rec.gdt.index()].name.clone();
        self.index_reparent(id, Some(&old_parent));
        self.recount([id]);
        self.push_op(OpKind::Underive { record: id, gdt_name, old_parent, old_values, flat })
    }

    pub(super) fn undo_underive(&mut self, kind: &OpKind) {
        let OpKind::Underive { record, old_parent, old_values, .. } = kind else { return };
        let rec = &mut self.records[record.index()];
        rec.parent = Some(old_parent.clone());
        rec.contents.replace(old_values.clone());
        self.index_reparent(*record, None);
        self.recount([*record]);
    }

    // ── Delete (AP-BRW-41) ──────────────────────────────────────────────────

    /// Deletes `id` as one placement step (Ctrl+Z puts it back with its values and extension data, until a save).
    /// Refused when a deriver or an in-memory asset references it; the app runs the corpus scan
    /// ([`AssetStore::scan_references`]) first and refuses on what it finds too.
    pub fn delete(&mut self, id: RecordId, now: Timestamp) -> Result<String, String> {
        let rec = &self.records[id.index()];
        if !rec.live {
            return Err(String::new());
        }
        let name = rec.name.clone();
        let gdt = rec.gdt;
        let refs = self.references_to(&name, Some(id));
        if let Some(first) = refs.first() {
            let first = &self.records[first.index()].name;
            return Err(if refs.len() == 1 {
                format!("Can't delete {name}: {first} still references it.")
            } else {
                format!(
                    "Can't delete {name}: {} assets still reference it. The Inspector's “Used by” list has all of them.",
                    refs.len()
                )
            });
        }
        let op = self.delete_op(id);
        let done = format!("Deleted {name} · Ctrl+Z restores it");
        self.placement.push(
            StepKind::Delete { record: id, gdt, name: name.clone(), op: Some(op) },
            done.clone(),
            format!("Restored {name}"),
            now,
        );
        self.touch();
        Ok(done)
    }

    /// A delete with no placement step and no reference check (a journal replaying it).
    pub(crate) fn delete_now(&mut self, id: RecordId) -> OpId {
        self.delete_op(id)
    }

    /// An underive with no placement step (a journal replaying it).
    pub(crate) fn underive_now(&mut self, id: RecordId, flat: Values) -> OpId {
        self.underive_op(id, flat)
    }

    pub(super) fn delete_op(&mut self, id: RecordId) -> OpId {
        // What Apex read is what the save's delete is checked against ("changed before delete", AP-SAVE-22).
        self.capture_baseline(id);
        let rec = &self.records[id.index()];
        let (gdt, name) = (rec.gdt, rec.name.clone());
        let gdt_name = self.gdts[gdt.index()].name.clone();
        let path = reader_path(&self.sidecar_reader(gdt));
        let blocks = match self.gdts[gdt.index()].sidecar.as_mut() {
            Some(x) => {
                let reader = Reader::new(&*self.source, self.enc, path.as_deref());
                x.detach(&name, &|b| reader.read(b))
            }
            None => Vec::new(),
        };
        self.detach(id);
        self.push_op(OpKind::Delete { record: id, gdt, gdt_name, name, blocks })
    }

    // ── Reversing ops (Discard all, an undone delete) ───────────────────────

    /// Undoes one structural op (C# `ReverseOp`). Values go back with every other value, to their baselines.
    pub(crate) fn reverse_op(&mut self, op: crate::store::SessionOp) {
        match op.kind {
            OpKind::Add { record, .. } => {
                let gdt = self.records[record.index()].gdt;
                if self.records[record.index()].live {
                    self.remove_added(record, gdt);
                }
            }
            OpKind::NewGdt { gdt } => {
                if self.gdts[gdt.index()].assets.is_empty() {
                    self.gdts[gdt.index()].live = false;
                    self.events.push(StoreEvent::GdtRemoved { gdt });
                }
            }
            OpKind::Rename { record, old, new, reparented, replaced, .. } => {
                self.records[record.index()].name = old.clone();
                self.index_rename(record, &new);
                let gdt = self.records[record.index()].gdt;
                let path = reader_path(&self.sidecar_reader(gdt));
                if let Some(x) = self.gdts[gdt.index()].sidecar.as_mut() {
                    let reader = Reader::new(&*self.source, self.enc, path.as_deref());
                    x.rename(&new, &old, &|b| reader.read(b));
                    x.restore(replaced);
                }
                for d in reparented {
                    let p = self.records[d.index()].parent.replace(old.clone());
                    self.index_reparent(d, p.as_deref());
                }
                self.events.push(StoreEvent::Renamed { record, from: new, to: old });
            }
            OpKind::Delete { record, gdt, blocks, .. } => {
                if self.gdts[gdt.index()].live {
                    self.records[record.index()].gdt = gdt;
                    self.attach(record);
                    self.sidecar_mut(gdt).restore(blocks);
                    self.events.push(StoreEvent::Restored { record });
                }
            }
            OpKind::Move { record, from: None, .. } => {
                // Brought back from the journal with no old copy anywhere: discarding removes it.
                self.detach(record);
            }
            OpKind::Move { record, from: Some(from), ghost, blocks, .. } => {
                self.undo_move_op(record, from, ghost.and_then(|g| g.disk), blocks);
            }
            kind @ OpKind::Underive { .. } => self.undo_underive(&kind),
            kind @ OpKind::Retype { .. } => self.undo_retype(&kind),
        }
    }
}
