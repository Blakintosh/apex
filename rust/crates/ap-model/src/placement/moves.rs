//! Moving assets between GDTs (C# `MoveAll`, `MoveOp`, `UndoMoveOp`, `CarryBlocks`, `Relocate`). A moved record keeps
//! its id, name and history; it becomes new to its GDT (a save writes it whole there), and a ghost of its old place
//! makes the save delete it from the old file. Moving it back to the GDT whose file still holds it cancels the earlier
//! moves, so the save leaves that file alone.

use ap_gdt::edits::eq_ignore_case;

use crate::record::{GdtId, RecordId};
use crate::sidecar::Block;
use crate::store::{AssetStore, Ghost, OpId, OpKind, Reader, SessionOp};

use super::reader_path;

/// How to put one moved record back.
#[derive(Clone, Debug)]
pub enum MoveBack {
    /// It wasn't moved (no longer live, or already there).
    Nothing,
    /// A plain move: its op comes out and the record goes back where it was.
    Moved { record: RecordId, op: OpId },
    /// A move back to the GDT whose file still holds it, which cancelled its earlier moves: undoing puts those back.
    Cancelled {
        record: RecordId,
        back: GdtId,
        cancelled: Vec<(usize, SessionOp)>,
        relocated: Vec<(OpId, String)>,
        carried: Vec<Block>,
    },
}

impl MoveBack {
    pub(crate) fn op(&self) -> Option<OpId> {
        match self {
            MoveBack::Moved { op, .. } => Some(*op),
            _ => None,
        }
    }
}

impl AssetStore {
    /// Moves each record into `to`, returning how to put each back, in the same order.
    pub(crate) fn move_all(&mut self, records: &[RecordId], to: GdtId) -> Vec<MoveBack> {
        let to_name = self.gdts[to.index()].name.clone();
        let mut backs = Vec::with_capacity(records.len());
        for &rec in records {
            if !self.records[rec.index()].live || self.records[rec.index()].gdt == to {
                backs.push(MoveBack::Nothing);
                continue;
            }
            let back = self.records[rec.index()].gdt;
            let moves: Vec<usize> = (0..self.ops.len())
                .filter(|&i| matches!(self.ops[i].kind, OpKind::Move { .. }) && self.ops[i].record() == Some(rec))
                .collect();
            let cancels = moves.first().and_then(|&first| match &self.ops[first].kind {
                OpKind::Move { ghost: Some(g), .. } if g.gdt == to => Some((first, g.disk.clone())),
                _ => None,
            });
            let Some((first, ghost_disk)) = cancels else {
                let op = self.move_op(rec, to);
                backs.push(MoveBack::Moved { record: rec, op });
                continue;
            };
            // Back to the GDT whose file still holds it (A → B → A): the earlier moves cancel out.
            let first_id = self.ops[first].id;
            let originals = match &mut self.ops[first].kind {
                OpKind::Move { blocks, .. } => std::mem::take(blocks),
                _ => Vec::new(),
            };
            let relocated = self.relocate(rec, first_id, &to_name);
            let name = self.records[rec.index()].name.clone();
            let carried = self.carry_blocks(&name, Some(back), to, originals);
            self.rehome(rec, to);
            self.records[rec.index()].disk = ghost_disk;
            let mut cancelled = Vec::new();
            for &i in moves.iter().rev() {
                cancelled.push((i, self.ops.remove(i)));
            }
            cancelled.reverse();
            backs.push(MoveBack::Cancelled { record: rec, back, cancelled, relocated, carried });
        }
        backs
    }

    /// Puts one moved record back.
    pub(crate) fn undo_move(&mut self, back: MoveBack) {
        match back {
            MoveBack::Nothing => {}
            MoveBack::Moved { record, op } => {
                let Some(at) = self.op_index(op) else { return };
                let (from, from_name, ghost_disk) = match &self.ops[at].kind {
                    OpKind::Move { from, from_name, ghost, .. } => {
                        (*from, from_name.clone(), ghost.as_ref().and_then(|g| g.disk.clone()))
                    }
                    _ => return,
                };
                self.relocate(record, op, &from_name);
                let Some((_, removed)) = self.remove_op(op) else { return };
                let blocks = match removed.kind {
                    OpKind::Move { blocks, .. } => blocks,
                    _ => Vec::new(),
                };
                if let Some(from) = from {
                    self.undo_move_op(record, from, ghost_disk, blocks);
                }
            }
            MoveBack::Cancelled { record, back, cancelled, relocated, carried } => {
                let now = self.records[record.index()].gdt;
                let name = self.records[record.index()].name.clone();
                let taken = self.carry_blocks(&name, Some(now), back, carried);
                self.rehome(record, back);
                self.records[record.index()].disk = None;
                let mut first = true;
                for (i, mut op) in cancelled {
                    if first && let OpKind::Move { blocks, .. } = &mut op.kind {
                        *blocks = taken.clone();
                    }
                    first = false;
                    let at = i.min(self.ops.len());
                    self.ops.insert(at, op);
                }
                for (op, gdt) in relocated {
                    if let Some(at) = self.op_index(op)
                        && let Some(slot) = self.ops[at].gdt_name_mut()
                    {
                        *slot = gdt;
                    }
                }
            }
        }
    }

    /// Moves one record into `to` (C# `MoveOp`). Its extension blocks come along as new blocks there; its old ones
    /// leave the old sidecar (the save deletes them from that file).
    pub(crate) fn move_op(&mut self, rec: RecordId, to: GdtId) -> OpId {
        self.move_op_with(rec, to, None)
    }

    /// `move_op`, or with `replayed` the journal's version of it.
    fn move_op_with(
        &mut self,
        rec: RecordId,
        to: GdtId,
        replayed: Option<Option<crate::sidecar::ExtensionValues>>,
    ) -> OpId {
        let from = self.records[rec.index()].gdt;
        // Everything it holds must come along, and what Apex read is what the old file's delete is checked against.
        self.capture_baseline(rec);
        let r = &self.records[rec.index()];
        let ghost = r.disk.clone().map(|disk| Ghost {
            gdt: from,
            name: disk.name.clone(),
            type_name: r.type_name.to_string(),
            parent: disk.parent.clone(),
            disk: Some(disk),
            baseline: r.contents.baseline.clone().unwrap_or_default(),
        });
        let name = r.name.clone();
        let is_replay = replayed.is_some();
        let extension = match replayed {
            Some(carried) => carried,
            None => self.extension_values_of(rec),
        };
        let path = reader_path(&self.sidecar_reader(from));
        let blocks = match self.gdts[from.index()].sidecar.as_mut() {
            Some(x) => {
                let reader = Reader::new(&*self.source, self.enc, path.as_deref());
                x.detach(&name, &|b| reader.read(b))
            }
            None => Vec::new(),
        };
        if let Some(ext) = &extension {
            self.sidecar_mut(to);
            if is_replay {
                let path = reader_path(&self.sidecar_reader(to));
                let reader = Reader::new(&*self.source, self.enc, path.as_deref());
                if let Some(x) = self.gdts[to.index()].sidecar.as_mut() {
                    x.add_replayed(&name, ext, &|b| reader.read(b));
                }
            } else {
                self.sidecar_mut(to).add(&name, ext);
            }
        }
        self.rehome(rec, to);
        self.records[rec.index()].disk = None;
        let values = self.values(rec).clone();
        let (from_name, to_name) = (self.gdts[from.index()].name.clone(), self.gdts[to.index()].name.clone());
        self.push_op(OpKind::Move {
            record: rec,
            from: Some(from),
            from_name,
            to,
            to_name,
            ghost,
            blocks,
            values,
            extension,
        })
    }

    /// A journal replaying a move (C# `MoveOp` with an entry): the extension values it carried then come along (not
    /// the old file's), and a block `to`'s `.gdtx` already has under the asset's name takes them (a save wrote the
    /// `.gdtx` and stopped before the GDT). Records no undo step (AP-UNDO-21).
    pub fn replay_move(
        &mut self,
        rec: RecordId,
        to: GdtId,
        extension: Option<crate::sidecar::ExtensionValues>,
    ) -> OpId {
        let op = self.move_op_with(rec, to, Some(extension));
        self.touch();
        op
    }

    /// Puts a moved record back in the GDT it came from, at its old place in that file (C# `UndoMoveOp`).
    pub(crate) fn undo_move_op(
        &mut self,
        rec: RecordId,
        from: GdtId,
        ghost_disk: Option<ap_gdt::edits::DiskRef>,
        blocks: Vec<Block>,
    ) {
        let now = self.records[rec.index()].gdt;
        let name = self.records[rec.index()].name.clone();
        self.carry_blocks(&name, Some(now), from, blocks);
        self.rehome(rec, from);
        self.records[rec.index()].disk = ghost_disk;
    }

    /// Takes `asset`'s blocks out of `from`'s sidecar into `to`'s with the values they hold now: into `originals`
    /// (blocks an earlier move took out of `to`, so the file keeps them in place) when given, else as new blocks.
    /// Returns the blocks taken out of `from`.
    fn carry_blocks(&mut self, asset: &str, from: Option<GdtId>, to: GdtId, originals: Vec<Block>) -> Vec<Block> {
        let mut values = None;
        let mut taken = Vec::new();
        if let Some(from) = from {
            let path = reader_path(&self.sidecar_reader(from));
            if let Some(x) = self.gdts[from.index()].sidecar.as_mut() {
                let reader = Reader::new(&*self.source, self.enc, path.as_deref());
                values = x.values_of(asset, &|b| reader.read(b));
                taken = x.detach(asset, &|b| reader.read(b));
            }
        }
        if !originals.is_empty() {
            self.sidecar_mut(to);
            let path = reader_path(&self.sidecar_reader(to));
            let reader = Reader::new(&*self.source, self.enc, path.as_deref());
            let load = |b| reader.read(b);
            if let Some(x) = self.gdts[to.index()].sidecar.as_mut() {
                let restored: Vec<(String, String, Vec<String>)> = originals
                    .iter()
                    .map(|b| {
                        (
                            b.asset.clone(),
                            b.extension.clone(),
                            b.contents.values(&load).keys().map(str::to_owned).collect(),
                        )
                    })
                    .collect();
                x.restore(originals);
                for (block_asset, ext, keys) in restored {
                    let now = values.as_mut().and_then(|v| v.remove(&ext));
                    for key in keys {
                        if !now.as_ref().is_some_and(|n| n.contains_key(&key)) {
                            let _ = x.set(&block_asset, &ext, &key, None, None, &load);
                        }
                    }
                    for (k, v) in now.iter().flat_map(|n| n.iter()) {
                        let _ = x.set(&block_asset, &ext, k, Some(v), None, &load);
                    }
                }
            }
        }
        if let Some(values) = values
            && !values.is_empty()
        {
            self.sidecar_mut(to).add(asset, &values);
        }
        taken
    }

    /// The ops after `op` that name `rec` by its GDT (rename, underive, delete) happened, as far as the journal is
    /// concerned, in `gdt` (C# `Relocate`). Returns what to put back.
    fn relocate(&mut self, rec: RecordId, op: OpId, gdt: &str) -> Vec<(OpId, String)> {
        let mut changed = Vec::new();
        let Some(at) = self.op_index(op) else { return changed };
        for o in &mut self.ops[at + 1..] {
            if o.record() != Some(rec) || matches!(o.kind, OpKind::Move { .. } | OpKind::Add { .. }) {
                continue;
            }
            let id = o.id;
            if let Some(slot) = o.gdt_name_mut()
                && !eq_ignore_case(slot, gdt)
            {
                changed.push((id, std::mem::replace(slot, gdt.to_owned())));
            }
        }
        changed
    }
}
