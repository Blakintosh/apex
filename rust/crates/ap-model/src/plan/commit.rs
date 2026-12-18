//! After a save (C# `GdtSavePlanner.Commit`, `Rebind`, and the session half of `MainViewModel.ApplySaveResult`): every
//! record of a written file points at its new offset, written records read as the file now holds them (a key edited
//! again while the save ran keeps its newer value), their baselines move to what was written, the GDT expects the new
//! stamp, and the structural edits now in the files leave the session (AP-SAVE-24).

use ap_gdt::edits::DiskRef;
use ap_gdt::layout::{AssetSpan, read_values};
use ap_gdt::splice::SpliceResult;
use ap_gdt::stamp::Stamp;

use super::{EditTag, FilePlan, FileTarget, SavePlan};
use crate::record::{BodyRef, Contents, GdtId, RecordId, Values};
use crate::store::{AssetStore, OpKind};

/// How a file's save ended, as far as the session cares.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FileStatus {
    /// Written and verified.
    Saved,
    /// The edits leave the file as it is.
    Unchanged,
    /// Anything else (conflict, locked, failed, not written): the session keeps its edits for the next save.
    NotSaved,
}

/// One file's result, in plan order (from `ap_files::FileResult`).
#[derive(Clone, Copy, Debug)]
pub struct FileOutcome<'a> {
    pub status: FileStatus,
    /// The file after the save.
    pub stamp: Option<Stamp>,
    /// The splice that was written: the new file's bytes and where each asset landed.
    pub splice: Option<&'a SpliceResult>,
    /// A `.gdtx` left with no blocks was removed from disk.
    pub removed: bool,
}

/// What a commit changed, for the status line and the views.
#[derive(Clone, Debug, Default)]
pub struct SaveCommit {
    /// Records whose edits were in a committed file (their tabs rebase; their change marks clear).
    pub written: Vec<RecordId>,
    /// Records saved in a file that was actually written (a moved asset counts once).
    pub saved: Vec<RecordId>,
    /// GDTs whose file (or `.gdtx`) was committed.
    pub gdts: Vec<GdtId>,
}

fn rebind_disk(span: &AssetSpan) -> DiskRef {
    DiskRef {
        name: span.name.clone(),
        parent: span.is_derived.then(|| span.type_or_parent.clone()),
        body_offset: span.body_start,
        gdf_type: (!span.is_derived).then(|| span.type_or_parent.clone()),
    }
}

fn body_of(span: &AssetSpan) -> Option<BodyRef> {
    (span.body_len() > 0).then(|| BodyRef { start: span.body_start, len: span.body_len() })
}

/// Brings written contents in line with the file: every key reads as saved except one edited again since the plan's
/// snapshot, which keeps its newer value. Then the baseline moves to what was saved.
fn reread(contents: &mut Contents, saved: Values, snapshot: Option<&Values>) {
    if let Some(props) = contents.values.get_mut() {
        let mut keys: Vec<String> = props.keys().map(str::to_owned).collect();
        keys.extend(saved.keys().map(str::to_owned));
        if let Some(s) = snapshot {
            keys.extend(s.keys().map(str::to_owned));
        }
        for key in keys {
            let current = props.get(&key).cloned();
            if let Some(s) = snapshot
                && current.as_ref() != s.get(&key)
            {
                continue;
            }
            match saved.get(&key) {
                Some(v) if current.as_ref() != Some(v) => props.insert(key.as_str(), v.clone()),
                Some(_) => {}
                None => {
                    props.remove(&key);
                }
            }
        }
    }
    contents.rebase(Some(saved));
}

impl AssetStore {
    /// Commits a save's results (`outcomes` in the plan's file order). Only Saved and Unchanged files with a splice are
    /// committed; the rest keep their edits.
    pub fn commit_save(&mut self, plan: &SavePlan, outcomes: &[FileOutcome<'_>]) -> SaveCommit {
        let mut commit = SaveCommit::default();
        let mut deleted_done: Vec<EditTag> = Vec::new();
        for (file, outcome) in plan.files.iter().zip(outcomes) {
            if outcome.status == FileStatus::NotSaved {
                continue;
            }
            let Some(splice) = outcome.splice.filter(|s| s.bytes.is_some()) else { continue };
            match file.target {
                FileTarget::Gdt(gdt) => self.commit_gdt(gdt, file, outcome, splice),
                FileTarget::Sidecar(gdt) => self.commit_sidecar(gdt, file, outcome, splice),
            }
            let gdt = match file.target {
                FileTarget::Gdt(g) | FileTarget::Sidecar(g) => g,
            };
            if !commit.gdts.contains(&gdt) {
                commit.gdts.push(gdt);
            }
            for (e, tag) in file.edits.iter().zip(&file.tags) {
                let owner = match *tag {
                    EditTag::Record(r) => Some(r),
                    EditTag::Ghost(op) => self.op_index(op).and_then(|i| self.ops[i].record()),
                    EditTag::Block(g, b) => self.block_owner(g, b, e),
                };
                if e.delete {
                    deleted_done.push(*tag);
                }
                let Some(owner) = owner else { continue };
                if !e.delete && !commit.written.contains(&owner) {
                    commit.written.push(owner);
                }
                if outcome.status == FileStatus::Saved && !commit.saved.contains(&owner) {
                    commit.saved.push(owner);
                }
            }
        }
        if commit.gdts.is_empty() {
            return commit;
        }
        self.prune_ops(&deleted_done, &commit.gdts);
        self.prune_placement(&commit.gdts);
        self.recount(commit.written.clone());
        self.touch();
        commit
    }

    /// The asset an extension block belongs to (by name in the block's GDT).
    fn block_owner(
        &self,
        gdt: GdtId,
        _block: crate::sidecar::BlockId,
        e: &ap_gdt::edits::AssetEdit,
    ) -> Option<RecordId> {
        self.gdt(gdt).assets.iter().copied().find(|a| ap_gdt::edits::eq_ignore_case(&self.record(*a).name, &e.name))
    }

    fn commit_gdt(&mut self, gdt: GdtId, file: &FilePlan, outcome: &FileOutcome<'_>, splice: &SpliceResult) {
        let Some(bytes) = &splice.bytes else { return };
        {
            let g = &mut self.gdts[gdt.index()];
            g.path = Some(file.path.clone());
            g.stamp = outcome.stamp;
            g.created = false;
        }
        let mut written: Vec<(RecordId, &AssetSpan, Option<&Values>)> = Vec::new();
        for (i, tag) in file.tags.iter().enumerate() {
            if let (EditTag::Record(r), Some(span)) = (tag, splice.placed.get(&i)) {
                let snapshot = file.snapshots.iter().find(|(at, _)| *at == i).map(|(_, v)| v);
                written.push((*r, span, snapshot));
            }
        }
        let members = self.gdts[gdt.index()].assets.clone();
        for r in members {
            let mine = written.iter().find(|(w, _, _)| *w == r);
            let span = match mine {
                Some((_, span, _)) => *span,
                None => {
                    match self.records[r.index()].disk.as_ref().and_then(|d| splice.survivors.get(&d.body_offset)) {
                        Some(span) => span,
                        None => continue,
                    }
                }
            };
            let rec = &mut self.records[r.index()];
            rec.disk = Some(rebind_disk(span));
            rec.contents.body = body_of(span);
            let Some((_, _, snapshot)) = mine else { continue };
            if rec.contents.is_materialized() {
                let saved = read_values(span.body(bytes), self.enc);
                reread(&mut rec.contents, saved, *snapshot);
            }
            rec.session_edits = false;
        }
    }

    fn commit_sidecar(&mut self, gdt: GdtId, file: &FilePlan, outcome: &FileOutcome<'_>, splice: &SpliceResult) {
        let Some(bytes) = &splice.bytes else { return };
        let enc = self.enc;
        let x = self.sidecar_mut(gdt);
        x.path = Some(file.path.clone());
        x.stamp = outcome.stamp;
        let placed: Vec<(crate::sidecar::BlockId, &AssetSpan, Option<&Values>)> = file
            .tags
            .iter()
            .enumerate()
            .filter_map(|(i, tag)| match (tag, splice.placed.get(&i)) {
                (EditTag::Block(_, b), Some(span)) => {
                    Some((*b, span, file.snapshots.iter().find(|(at, _)| *at == i).map(|(_, v)| v)))
                }
                _ => None,
            })
            .collect();
        for b in &mut x.blocks {
            let mine = placed.iter().find(|(id, _, _)| *id == b.id);
            let span = match mine {
                Some((_, span, _)) => *span,
                None => match b.disk.as_ref().and_then(|d| splice.survivors.get(&d.body_offset)) {
                    Some(span) => span,
                    None => continue,
                },
            };
            b.disk = Some(rebind_disk(span));
            b.contents.body = body_of(span);
            let Some((_, _, snapshot)) = mine else { continue };
            if b.contents.is_materialized() {
                let saved = read_values(span.body(bytes), enc);
                reread(&mut b.contents, saved, *snapshot);
            }
            b.session_edits = false;
        }
        if outcome.removed || (file.is_new_file() && outcome.status == FileStatus::Unchanged) {
            x.path = None;
            x.stamp = None;
        }
        for (e, tag) in file.edits.iter().zip(&file.tags) {
            let EditTag::Block(_, id) = *tag else { continue };
            if !e.delete {
                continue;
            }
            if x.forget(id) {
                continue;
            }
            if let Some(at) = x.blocks.iter().position(|b| b.id == id) {
                let b = &mut x.blocks[at];
                b.disk = None;
                b.contents.body = None;
                // Given a value again while the save ran: it stays, to be written as new.
                if b.contents.values.get().is_none_or(Values::is_empty) {
                    let mut b = x.blocks.remove(at);
                    let now = b.contents.values.get().cloned();
                    b.contents.rebase(now);
                }
            }
        }
    }

    /// The structural edits now in the files leave the session (C# `ApplySaveResult`'s `RemoveAll`).
    fn prune_ops(&mut self, deleted_done: &[EditTag], committed: &[GdtId]) {
        // A moved asset's old copy is gone from its file once that file saved.
        for op in &mut self.ops {
            if let OpKind::Move { ghost: Some(g), .. } = &mut op.kind
                && deleted_done.contains(&EditTag::Ghost(op.id))
            {
                g.disk = None;
            }
        }
        let ghosts_on_disk: Vec<RecordId> = self
            .ops
            .iter()
            .filter_map(|o| match &o.kind {
                OpKind::Move { record, ghost: Some(g), .. } if g.disk.is_some() => Some(*record),
                _ => None,
            })
            .collect();
        let ops = std::mem::take(&mut self.ops);
        let kept = ops
            .into_iter()
            .filter(|op| {
                let gone = match &op.kind {
                    OpKind::Move { record, ghost, .. } => {
                        ghost.as_ref().is_none_or(|g| g.disk.is_none())
                            && (self.record(*record).disk.is_some() || !self.record(*record).live)
                    }
                    OpKind::Underive { record, .. } => {
                        let r = self.record(*record);
                        r.disk.as_ref().is_some_and(|d| d.parent == r.parent)
                    }
                    OpKind::Retype { record, .. } => !self.record(*record).type_changed(),
                    OpKind::NewGdt { gdt } => committed.contains(gdt),
                    OpKind::Add { record, .. } => {
                        let r = self.record(*record);
                        r.disk.is_some() || !r.live
                    }
                    OpKind::Delete { record, .. } => {
                        deleted_done.contains(&EditTag::Record(*record))
                            || (self.record(*record).disk.is_none() && !ghosts_on_disk.contains(record))
                    }
                    OpKind::Rename { record, reparented, .. } => {
                        let r = self.record(*record);
                        r.disk.as_ref().is_some_and(|d| d.name == r.name)
                            && reparented.iter().all(|x| {
                                let x = self.record(*x);
                                x.disk.as_ref().is_some_and(|d| d.parent == x.parent)
                            })
                    }
                };
                !gone
            })
            .collect();
        self.ops = kept;
    }
}
