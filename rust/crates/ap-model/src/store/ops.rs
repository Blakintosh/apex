//! The session's structural edits (C# `MainViewModel.SessionOp` and its journal entry): new GDTs, new and copied
//! assets, renames, deletes, moves and underives, in the order they were made. Each counts as one change until a save
//! writes it; the save plan reads them (deletes, ghosts, new GDTs), the journal serializes them, and Discard all
//! reverses them newest first. Values edited on records are not ops: they are the records' differences from their
//! baselines.

use ap_gdt::edits::DiskRef;

use crate::record::{GdtId, RecordId, Values};
use crate::sidecar::{Block, ExtensionValues};

/// One structural edit.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct OpId(pub(crate) u64);

/// A moved asset's old place: the asset as it still sits in its old GDT's file, which a save deletes there.
#[derive(Clone, Debug)]
pub struct Ghost {
    pub gdt: GdtId,
    pub name: String,
    pub type_name: String,
    pub parent: Option<String>,
    /// Where it is in the old file; `None` once a save deleted it there.
    pub disk: Option<DiskRef>,
    /// What Apex read there: a change on disk since is "changed before delete" (AP-SAVE-22).
    pub baseline: Values,
}

/// What an op did, with what undoing it needs. GDT names are as they were when the op was made (what the journal
/// writes), and the journal's value snapshots ride along where 0.4.4's entries carried them.
#[derive(Clone, Debug)]
#[allow(clippy::large_enum_variant, reason = "a session holds a handful of ops, in one Vec; boxing buys nothing")]
pub enum OpKind {
    /// `gdt`: a GDT made this session.
    NewGdt { gdt: GdtId },
    /// `add`: a new, duplicated, copied or derived asset. `from` names the asset it was copied from.
    Add { record: RecordId, gdt_name: String, from: Option<String>, values: Values, extension: Option<ExtensionValues> },
    /// `ren`: a rename, the derivers re-pointed with it, and blocks of no asset its new name replaced.
    Rename {
        record: RecordId,
        gdt_name: String,
        old: String,
        new: String,
        reparented: Vec<RecordId>,
        replaced: Vec<Block>,
    },
    /// `del`: a delete, and the asset's extension blocks taken out with it.
    Delete { record: RecordId, gdt: GdtId, gdt_name: String, name: String, blocks: Vec<Block> },
    /// `mov`: a move. `from` is `None` when the journal replayed a move with no old copy anywhere.
    Move {
        record: RecordId,
        from: Option<GdtId>,
        from_name: String,
        to: GdtId,
        to_name: String,
        ghost: Option<Ghost>,
        blocks: Vec<Block>,
        values: Values,
        extension: Option<ExtensionValues>,
    },
    /// `flat`: an underive, with the parent and own values it had.
    Underive { record: RecordId, gdt_name: String, old_parent: String, old_values: Values, flat: Values },
    /// `cls`: a weapon class change on the family of `record` (its root): the class it had and took, whether the keys
    /// the new class lacks were kept, the family (root first) and the values the change replaced.
    Retype {
        record: RecordId,
        gdt_name: String,
        from: String,
        to: String,
        keep: bool,
        family: Vec<RecordId>,
        old_values: Vec<(RecordId, Values)>,
    },
}

/// One structural edit in the session.
#[derive(Clone, Debug)]
pub struct SessionOp {
    pub id: OpId,
    pub kind: OpKind,
}

impl SessionOp {
    /// The record the op is about (`None` for a new GDT).
    pub fn record(&self) -> Option<RecordId> {
        match &self.kind {
            OpKind::NewGdt { .. } => None,
            OpKind::Add { record, .. }
            | OpKind::Rename { record, .. }
            | OpKind::Delete { record, .. }
            | OpKind::Move { record, .. }
            | OpKind::Underive { record, .. }
            | OpKind::Retype { record, .. } => Some(*record),
        }
    }

    /// The journal's op name.
    pub fn name(&self) -> &'static str {
        match self.kind {
            OpKind::NewGdt { .. } => "gdt",
            OpKind::Add { .. } => "add",
            OpKind::Rename { .. } => "ren",
            OpKind::Delete { .. } => "del",
            OpKind::Move { .. } => "mov",
            OpKind::Underive { .. } => "flat",
            OpKind::Retype { .. } => "cls",
        }
    }

    /// The GDT name the journal files the op under, which a cancelled move rewrites (C# `Relocate`).
    pub(crate) fn gdt_name_mut(&mut self) -> Option<&mut String> {
        match &mut self.kind {
            OpKind::Add { gdt_name, .. }
            | OpKind::Rename { gdt_name, .. }
            | OpKind::Delete { gdt_name, .. }
            | OpKind::Underive { gdt_name, .. }
            | OpKind::Retype { gdt_name, .. } => Some(gdt_name),
            OpKind::Move { from_name, .. } => Some(from_name),
            OpKind::NewGdt { .. } => None,
        }
    }
}

impl super::AssetStore {
    /// The session's structural edits, oldest first.
    pub fn ops(&self) -> &[SessionOp] {
        &self.ops
    }

    pub(crate) fn push_op(&mut self, kind: OpKind) -> OpId {
        self.next_op += 1;
        let id = OpId(self.next_op);
        self.ops.push(SessionOp { id, kind });
        id
    }

    pub(crate) fn op_index(&self, id: OpId) -> Option<usize> {
        self.ops.iter().position(|o| o.id == id)
    }

    pub(crate) fn has_op(&self, id: OpId) -> bool {
        self.op_index(id).is_some()
    }

    pub(crate) fn remove_op(&mut self, id: OpId) -> Option<(usize, SessionOp)> {
        let at = self.op_index(id)?;
        Some((at, self.ops.remove(at)))
    }

    /// Assets moved out of `gdt` whose old copy a save still has to delete there: (op index, ghost name).
    pub(crate) fn ghosts_in(&self, gdt: GdtId) -> Vec<(usize, String)> {
        let mut out = Vec::new();
        for (i, op) in self.ops.iter().enumerate() {
            if let OpKind::Move { ghost: Some(g), .. } = &op.kind
                && g.gdt == gdt
                && let Some(d) = &g.disk
            {
                out.push((i, d.name.clone()));
            }
        }
        out
    }
}
