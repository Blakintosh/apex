//! Where assets live and what they inherit (C# `MainViewModel.Placement.cs`, `DeleteNow`): copies and moves between
//! GDTs, deriving a new asset from another, flattening a derived one, and deleting. Everything happens in the session
//! (as structural ops the journal follows) and reaches the files only through Save. Each action is one step on a
//! window-wide placement stack (AP-UNDO-15): Ctrl+Z takes it when it is newer than the active record's next value
//! step; Ctrl+Y redoes whichever undo was newest.
//!
//! Fixed from 0.4.4: a save clears only the placement steps it wrote (a step whose ops the save took out of the
//! session, or that touches a GDT the save committed). 0.4.4 cleared every placement step on any committing save, so
//! saving an unrelated GDT lost the undo of a paste (AP-UNDO-09).
//!
//! Kept from 0.4.4: a step whose assets are gone is dropped when reached and its reason is the status (AP-UNDO-16);
//! redo ordering compares against the active record's last undo time, which value edits don't reset (moot here, since
//! every value edit clears placement redo).

mod actions;
mod moves;
mod retype;

use crate::record::{GdtId, RecordId, Timestamp};
use crate::sidecar::ExtensionValues;
use crate::store::{AssetStore, OpId, OpKind, Reader, UndoOutcome};

pub use moves::MoveBack;

/// The status a placement or its undo shows while a save runs (AP-BRW-43).
pub const WAIT_FOR_SAVE: &str = "Wait for the save to finish, then try again.";

/// One placement on the window-wide stack.
#[derive(Clone, Debug)]
pub struct PlacementStep {
    pub done_text: String,
    pub undone_text: String,
    at: Timestamp,
    kind: StepKind,
}

impl PlacementStep {
    pub fn at(&self) -> Timestamp {
        self.at
    }
}

#[derive(Clone, Debug)]
enum StepKind {
    /// Each copy with the name of the asset it was copied from and the extension data it started with.
    Copy {
        gdt: GdtId,
        clones: Vec<(RecordId, String, Option<ExtensionValues>)>,
        ops: Vec<OpId>,
    },
    Move {
        records: Vec<RecordId>,
        to: GdtId,
        from: Vec<GdtId>,
        backs: Vec<MoveBack>,
    },
    Derive {
        record: RecordId,
        gdt: GdtId,
        op: Option<OpId>,
    },
    Underive {
        record: RecordId,
        parent: String,
        op: Option<OpId>,
    },
    Delete {
        record: RecordId,
        gdt: GdtId,
        name: String,
        op: Option<OpId>,
    },
    /// An extension turned on or off for many assets at once: each record's own step carries `batch`.
    Switch {
        records: Vec<RecordId>,
        batch: crate::history::BatchId,
    },
    /// Change weapon class: the root of a family, what it was and became, and the user's picks for a redo.
    Retype {
        root: RecordId,
        from: String,
        to: String,
        picks: Vec<crate::weapon_class::Pick>,
        keep: bool,
        op: Option<OpId>,
    },
}

/// The window-wide placement undo and redo stacks.
#[derive(Clone, Debug, Default)]
pub struct PlacementHistory {
    undo: Vec<PlacementStep>,
    redo: Vec<PlacementStep>,
}

impl PlacementHistory {
    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }

    pub fn next_undo(&self) -> Option<&PlacementStep> {
        self.undo.last()
    }

    pub fn next_redo(&self) -> Option<&PlacementStep> {
        self.redo.last()
    }

    pub(crate) fn clear(&mut self) {
        self.undo.clear();
        self.redo.clear();
    }

    /// A new value edit: what was undone before it can't be redone after it.
    pub(crate) fn clear_redo(&mut self) {
        self.redo.clear();
    }

    fn push(&mut self, kind: StepKind, done: String, undone: String, now: Timestamp) {
        self.undo.push(PlacementStep { done_text: done, undone_text: undone, at: now, kind });
        self.redo.clear();
    }
}

/// What Ctrl+Z or Ctrl+Y did.
#[derive(Clone, Debug)]
pub enum Stepped {
    /// A value step on the record.
    Value(UndoOutcome),
    /// A placement step; the text is the status line. `records` are the assets it placed (to reopen, refresh).
    Placement {
        text: String,
        records: Vec<RecordId>,
    },
    /// A placement step that could do nothing any more was dropped; the text says why.
    Dropped(String),
    /// A save is running: nothing changed (status [`WAIT_FOR_SAVE`]).
    Blocked,
    Nothing,
}

fn short(name: &str) -> &str {
    let file = name.rsplit(['/', '\\']).next().unwrap_or(name);
    file.strip_suffix(".gdt").unwrap_or(file)
}

impl AssetStore {
    pub fn placement(&self) -> &PlacementHistory {
        &self.placement
    }

    /// Puts an extension switch done on `records` (each carrying `batch` on its own history) on the placement stack, so
    /// Ctrl+Z takes the whole of it back (AP-BRW-45).
    pub fn record_switch(
        &mut self,
        records: Vec<RecordId>,
        batch: crate::history::BatchId,
        done: String,
        undone: String,
        now: Timestamp,
    ) {
        if !records.is_empty() {
            self.placement.push(StepKind::Switch { records, batch }, done, undone, now);
        }
    }

    // ── Ctrl+Z / Ctrl+Y routing (AP-UNDO-13, AP-UNDO-15) ────────────────────

    /// Undo: the newest placement step when it is newer than `active`'s next value step (or there is no active
    /// record), else `active`'s value step. While `save_running`, a placement step isn't touched.
    pub fn undo(&mut self, active: Option<RecordId>, save_running: bool, now: Timestamp) -> Stepped {
        if let Some(step) = self.placement.undo.last() {
            let value_newer =
                active.and_then(|a| self.records[a.index()].history.next_undo()).is_some_and(|v| v.at() > step.at);
            if !value_newer {
                return self.step_placement(true, save_running, now);
            }
        }
        match active.and_then(|a| self.undo_record(a, now)) {
            Some(u) => Stepped::Value(u),
            None => Stepped::Nothing,
        }
    }

    /// Redo: the newest undone placement step unless `active`'s last undo is newer and it has something to redo.
    pub fn redo(&mut self, active: Option<RecordId>, save_running: bool, now: Timestamp) -> Stepped {
        if let Some(step) = self.placement.redo.last() {
            let value_newer = active.is_some_and(|a| {
                let h = &self.records[a.index()].history;
                h.can_redo() && h.last_undo_at() > step.at
            });
            if !value_newer {
                return self.step_placement(false, save_running, now);
            }
        }
        match active.and_then(|a| self.redo_record(a)) {
            Some(u) => Stepped::Value(u),
            None => Stepped::Nothing,
        }
    }

    fn step_placement(&mut self, undo: bool, save_running: bool, now: Timestamp) -> Stepped {
        if save_running {
            return Stepped::Blocked;
        }
        let popped = if undo { self.placement.undo.pop() } else { self.placement.redo.pop() };
        let Some(mut step) = popped else { return Stepped::Nothing };
        if undo && let Some(why) = self.gone(&step) {
            self.touch();
            return Stepped::Dropped(why);
        }
        let records = if undo { self.undo_step(&mut step, now) } else { self.redo_step(&mut step) };
        step.at = now;
        let text = if undo { step.undone_text.clone() } else { step.done_text.clone() };
        if undo {
            self.placement.redo.push(step);
        } else {
            self.placement.undo.push(step);
        }
        self.touch();
        Stepped::Placement { text, records }
    }

    fn is_live(&self, id: RecordId) -> bool {
        self.records[id.index()].live
    }

    fn op_live(&self, op: Option<OpId>) -> bool {
        op.is_some_and(|o| self.has_op(o))
    }

    /// Why undoing `step` can't do anything any more, or `None`.
    fn gone(&self, step: &PlacementStep) -> Option<String> {
        match &step.kind {
            StepKind::Copy { clones, .. } => {
                (!clones.iter().any(|(c, _, _)| self.is_live(*c))).then(|| match clones.as_slice() {
                    [(c, _, _)] => {
                        format!("Nothing to take back: the copy {} was already deleted.", self.records[c.index()].name)
                    }
                    _ => "Nothing to take back: the copies were already deleted.".to_owned(),
                })
            }
            StepKind::Move { records, .. } => {
                (!records.iter().any(|r| self.is_live(*r))).then(|| match records.as_slice() {
                    [r] => {
                        format!("Nothing to move back: {} was deleted after it moved.", self.records[r.index()].name)
                    }
                    _ => "Nothing to move back: those assets were deleted after they moved.".to_owned(),
                })
            }
            StepKind::Derive { record, .. } => (!self.is_live(*record))
                .then(|| format!("Nothing to take back: {} was already deleted.", self.records[record.index()].name)),
            StepKind::Underive { record, op, .. } => {
                let name = &self.records[record.index()].name;
                if !self.is_live(*record) {
                    Some(format!("Nothing to take back: {name} was deleted after it was underived."))
                } else if self.records[record.index()].parent.is_some() || !self.op_live(*op) {
                    Some(format!("Nothing to take back: {name} isn't underived."))
                } else {
                    None
                }
            }
            StepKind::Retype { root, to, op, .. } => self.retype_gone(*root, to, *op),
            StepKind::Switch { records, .. } => (!records.iter().any(|r| self.is_live(*r)))
                .then(|| "Nothing to take back: those assets were deleted after the switch.".to_owned()),
            StepKind::Delete { gdt, name, op, .. } => {
                if !self.gdts[gdt.index()].live {
                    Some(format!("Nothing to restore: {} is no longer loaded.", short(&self.gdts[gdt.index()].name)))
                } else if self.find(name).is_some() {
                    Some(format!("Can't restore {name}: another asset has that name now."))
                } else if !self.op_live(*op) {
                    Some(format!("Nothing to restore: {name} isn't deleted."))
                } else {
                    None
                }
            }
        }
    }

    fn undo_step(&mut self, step: &mut PlacementStep, now: Timestamp) -> Vec<RecordId> {
        match &mut step.kind {
            StepKind::Copy { gdt, clones, ops } => {
                // A copy deleted since stays deleted (its delete is still in the session).
                let live: Vec<RecordId> = clones.iter().map(|(c, _, _)| *c).filter(|c| self.is_live(*c)).collect();
                for &c in live.iter().rev() {
                    self.remove_added(c, *gdt);
                }
                let mine: Vec<OpId> = ops
                    .iter()
                    .copied()
                    .filter(|o| self.op_index(*o).and_then(|i| self.ops[i].record()).is_some_and(|r| live.contains(&r)))
                    .collect();
                for o in &mine {
                    self.remove_op(*o);
                }
                ops.retain(|o| !mine.contains(o));
                live
            }
            StepKind::Move { records, backs, .. } => {
                // An asset deleted since its move stays deleted where it is (its delete is still in the session).
                for i in (0..backs.len()).rev() {
                    if self.is_live(records[i]) {
                        let back = std::mem::replace(&mut backs[i], MoveBack::Nothing);
                        self.undo_move(back);
                    }
                }
                records.clone()
            }
            StepKind::Derive { record, gdt, op } => {
                if self.is_live(*record) {
                    self.remove_added(*record, *gdt);
                    if let Some(o) = op.take() {
                        self.remove_op(o);
                    }
                }
                vec![*record]
            }
            StepKind::Underive { record, op, .. } => {
                if self.is_live(*record)
                    && self.records[record.index()].parent.is_none()
                    && self.op_live(*op)
                    && let Some(o) = op.take()
                    && let Some((_, removed)) = self.remove_op(o)
                {
                    self.undo_underive(&removed.kind);
                }
                vec![*record]
            }
            StepKind::Retype { root, to, op, .. } => self.undo_retype_step(*root, to, op),
            StepKind::Switch { records, batch } => {
                let live: Vec<RecordId> = records.iter().copied().filter(|r| self.is_live(*r)).collect();
                self.undo_batch(&live, *batch, now)
            }
            StepKind::Delete { record, op, name, .. } => {
                if self.find(name).is_none()
                    && let Some(o) = op.take()
                    && let Some((_, removed)) = self.remove_op(o)
                {
                    self.reverse_op(removed);
                    self.recount([*record]);
                }
                vec![*record]
            }
        }
    }

    fn redo_step(&mut self, step: &mut PlacementStep) -> Vec<RecordId> {
        match &mut step.kind {
            StepKind::Copy { gdt, clones, ops } => {
                if !self.gdts[gdt.index()].live {
                    return Vec::new();
                }
                let gdt = *gdt;
                let gdt_name = self.gdts[gdt.index()].name.clone();
                let mut placed = Vec::new();
                for (clone, from, extension) in clones.iter() {
                    let name = self.records[clone.index()].name.clone();
                    if self.find(&name).is_some() {
                        continue;
                    }
                    if let Some(ext) = extension {
                        self.sidecar_mut(gdt).add(&name, ext);
                    }
                    self.attach(*clone);
                    let values = self.values(*clone).clone();
                    ops.push(self.push_op(OpKind::Add {
                        record: *clone,
                        gdt_name: gdt_name.clone(),
                        from: Some(from.clone()),
                        values,
                        extension: extension.clone(),
                    }));
                    placed.push(*clone);
                }
                placed
            }
            StepKind::Move { records, to, backs, .. } => {
                *backs = self.move_all(records, *to);
                records.clone()
            }
            StepKind::Derive { record, gdt, op } => {
                let name = self.records[record.index()].name.clone();
                if self.gdts[gdt.index()].live && self.find(&name).is_none() {
                    *op = Some(self.add_derived(*record, *gdt));
                }
                vec![*record]
            }
            StepKind::Underive { record, parent, op } => {
                let rec = &self.records[record.index()];
                if rec.live
                    && rec.parent.as_deref() == Some(parent.as_str())
                    && let Some(flat) = self.flattened_values(*record)
                {
                    *op = Some(self.underive_op(*record, flat));
                }
                vec![*record]
            }
            StepKind::Switch { records, batch } => {
                let live: Vec<RecordId> = records.iter().copied().filter(|r| self.is_live(*r)).collect();
                self.redo_batch(&live, *batch)
            }
            StepKind::Retype { root, from, to, picks, keep, op } => {
                self.redo_retype_step(*root, (from, to), (picks, *keep), op)
            }
            StepKind::Delete { record, gdt, op, .. } => {
                if self.is_live(*record) && self.gdts[gdt.index()].live {
                    *op = Some(self.delete_op(*record));
                }
                vec![*record]
            }
        }
    }

    /// Takes an asset made this session out again (an undone copy or derive, a discarded add).
    fn remove_added(&mut self, id: RecordId, gdt: GdtId) {
        let name = self.records[id.index()].name.clone();
        let path = reader_path(&self.sidecar_reader(gdt));
        if let Some(x) = self.gdts[gdt.index()].sidecar.as_mut() {
            let reader = Reader::new(&*self.source, self.enc, path.as_deref());
            x.detach(&name, &|b| reader.read(b));
        }
        self.detach(id);
    }

    // ── After a save ────────────────────────────────────────────────────────

    /// Drops the placement steps a save wrote: an undo step whose ops left the session, and any step touching a GDT the
    /// save committed (`written`). Every other step stays.
    pub(crate) fn prune_placement(&mut self, written: &[GdtId]) {
        let touches = |store: &AssetStore, step: &PlacementStep| -> bool {
            let gdts: Vec<GdtId> = match &step.kind {
                StepKind::Copy { gdt, .. } | StepKind::Derive { gdt, .. } | StepKind::Delete { gdt, .. } => vec![*gdt],
                StepKind::Move { to, from, .. } => from.iter().copied().chain([*to]).collect(),
                StepKind::Underive { record, .. } => vec![store.records[record.index()].gdt],
                StepKind::Retype { root, .. } => vec![store.records[root.index()].gdt],
                StepKind::Switch { records, .. } => records.iter().map(|r| store.records[r.index()].gdt).collect(),
            };
            gdts.iter().any(|g| written.contains(g))
        };
        let ops_gone = |store: &AssetStore, step: &PlacementStep| -> bool {
            match &step.kind {
                StepKind::Copy { ops, .. } => ops.iter().any(|o| !store.has_op(*o)),
                StepKind::Move { backs, .. } => backs.iter().any(|b| b.op().is_some_and(|o| !store.has_op(o))),
                StepKind::Switch { .. } => false,
                StepKind::Derive { op, .. }
                | StepKind::Underive { op, .. }
                | StepKind::Delete { op, .. }
                | StepKind::Retype { op, .. } => !store.op_live(*op),
            }
        };
        let undo = std::mem::take(&mut self.placement.undo);
        let undo: Vec<PlacementStep> = undo.into_iter().filter(|s| !touches(self, s) && !ops_gone(self, s)).collect();
        let redo = std::mem::take(&mut self.placement.redo);
        let redo: Vec<PlacementStep> = redo.into_iter().filter(|s| !touches(self, s)).collect();
        self.placement.undo = undo;
        self.placement.redo = redo;
    }
}

pub(crate) fn reader_path(reader: &Reader<'_>) -> Option<std::path::PathBuf> {
    reader.path().map(std::path::Path::to_path_buf)
}
