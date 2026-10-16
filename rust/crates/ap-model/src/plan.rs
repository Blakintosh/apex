//! What a save writes (C# `GdtSavePlanner` and `MainViewModel.PlanSave`): one plain plan per file the session changed,
//! holding `ap_gdt` asset edits, and after the save, bringing the session in line with what was written
//! ([`AssetStore::commit_save`]). The app maps each [`FilePlan`] to an `ap_files::SaveRequest` (path, expected stamp,
//! edits, sidecar) and hands the results back as [`FileOutcome`]s; nothing here touches the disk.
//!
//! An existing asset is saved as its delta against its session baseline (AP-SAVE-20, AP-SAVE-32): only the keys that
//! differ by [`crate::record::key_differs`], plus its header when it was renamed, re-parented or retyped. A new asset is
//! written whole. Deleted assets and the old places of moved ones (ghosts) are deletes carrying what Apex read
//! (AP-SAVE-22). `.gdtx` plans come before every GDT's (AP-SAVE-13): a save that stops partway leaves a `.gdtx` ahead
//! of its GDT, never behind it.
//!
//! Fixed from 0.4.4: the plan and the change mark use the same comparison, so `1` → `1.0` both shows as a change and is
//! written; a root key set to exactly its schema default where the file had none neither shows nor is written.

mod commit;

use std::path::{Path, PathBuf};

use ap_gdt::edits::{AssetEdit, DiskRef, ValueMap};
use ap_gdt::stamp::Stamp;

use crate::record::{Contents, GdtId, RecordId, Values, changes_between};
use crate::sidecar::{self, Block, BlockId};
use crate::store::{AssetStore, OpId, OpKind};

pub use commit::{FileOutcome, FileStatus, SaveCommit};

/// Which file a plan writes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum FileTarget {
    Gdt(GdtId),
    /// The `.gdtx` beside this GDT.
    Sidecar(GdtId),
}

/// What one edit in a plan is for.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum EditTag {
    Record(RecordId),
    /// A moved asset's old place (the move op's ghost).
    Ghost(OpId),
    /// An extension block of this GDT's sidecar.
    Block(GdtId, BlockId),
}

/// One file to save.
#[derive(Clone, Debug)]
pub struct FilePlan {
    pub target: FileTarget,
    pub path: PathBuf,
    /// The file as Apex last read or wrote it; `None` for a file the session creates (it must not exist yet).
    pub expected: Option<Stamp>,
    pub edits: Vec<AssetEdit>,
    /// What each edit is for, one per edit.
    pub tags: Vec<EditTag>,
    /// The values each written edit's asset held when planned (by edit index), so a key edited while the save runs
    /// keeps its newer value (AP-SAVE-23).
    pub snapshots: Vec<(usize, Values)>,
}

impl FilePlan {
    pub fn is_sidecar(&self) -> bool {
        matches!(self.target, FileTarget::Sidecar(_))
    }

    pub fn is_new_file(&self) -> bool {
        self.expected.is_none()
    }
}

/// A whole save: files in the order they must be written, and problems that stop it.
#[derive(Clone, Debug, Default)]
pub struct SavePlan {
    pub files: Vec<FilePlan>,
    /// Plain sentences; the first is the alert (AP-SAVE-01). A plan with problems must not be saved.
    pub problems: Vec<String>,
}

impl SavePlan {
    /// Nothing to write: "Nothing to save: the GDTs already hold every change."
    pub fn is_empty(&self) -> bool {
        self.files.is_empty()
    }
}

/// Where a GDT lives (C# `GdtSavePlanner.PathFor`): its loaded path, or for one made this session `source_data\<name>`
/// under the install (a name that already has a folder is relative to the install root).
pub fn path_for(name: &str, path: Option<&Path>, bo3_root: Option<&Path>) -> Option<PathBuf> {
    if let Some(p) = path {
        return Some(p.to_path_buf());
    }
    let root = bo3_root?;
    let rel: PathBuf = name.split(['/', '\\']).collect();
    Some(if name.contains(['/', '\\']) { root.join(rel) } else { root.join("source_data").join(rel) })
}

fn file_name(path: &Path) -> String {
    path.file_name().map_or_else(String::new, |f| f.to_string_lossy().into_owned())
}

/// The keys of `contents` that differ from its baseline, as an edit's `set` (`None`: remove), when an edit path wrote to
/// it; `None` when nothing differs.
fn delta<'m>(contents: &Contents, missing: impl Fn(&str) -> Option<&'m str>) -> Option<ValueMap<Option<String>>> {
    let (Some(values), Some(baseline)) = (contents.values.get(), &contents.baseline) else { return None };
    if !contents.touched {
        return None;
    }
    let changes = changes_between(values, baseline, missing);
    (!changes.is_empty()).then(|| changes.into_iter().map(|c| (c.key, c.now)).collect())
}

impl AssetStore {
    /// What saving `id` means, or `None` when its file already says it (C# `EditFor`).
    pub fn edit_for(&self, id: RecordId) -> Option<AssetEdit> {
        let r = self.record(id);
        let Some(disk) = &r.disk else {
            return Some(AssetEdit {
                name: r.name.clone(),
                gdf_type: r.type_name.to_string(),
                parent: r.parent.clone(),
                full: Some(self.values(id).clone()),
                ..AssetEdit::default()
            });
        };
        let set = delta(&r.contents, self.missing_meaning(id));
        if set.is_none() && !r.header_edited() {
            return None;
        }
        Some(AssetEdit {
            disk: Some(disk.clone()),
            name: r.name.clone(),
            gdf_type: r.type_name.to_string(),
            parent: r.parent.clone(),
            set,
            baseline: r.contents.baseline.clone(),
            ..AssetEdit::default()
        })
    }

    fn block_edit(&self, b: &Block) -> Option<AssetEdit> {
        let Some(disk) = &b.disk else {
            let values = b.contents.values.get().cloned().unwrap_or_default();
            return Some(AssetEdit {
                name: b.asset.clone(),
                gdf_type: b.extension.clone(),
                parent: b.parent.clone(),
                full: Some(values),
                ..AssetEdit::default()
            });
        };
        let set = delta(&b.contents, |_| None);
        let header = disk.name != b.asset || disk.parent != b.parent;
        if set.is_none() && !header {
            return None;
        }
        Some(AssetEdit {
            disk: Some(disk.clone()),
            name: b.asset.clone(),
            gdf_type: b.extension.clone(),
            parent: b.parent.clone(),
            set,
            baseline: b.contents.baseline.clone(),
            ..AssetEdit::default()
        })
    }

    fn block_delete(b: &Block, disk: &DiskRef) -> AssetEdit {
        AssetEdit {
            disk: Some(disk.clone()),
            delete: true,
            name: b.asset.clone(),
            gdf_type: b.extension.clone(),
            baseline: b.contents.baseline.clone(),
            ..AssetEdit::default()
        }
    }

    /// Plans a save of everything the session changed (AP-SAVE-01). `skip_check` are edits whose conflicts the user
    /// resolved with Keep mine: they are written without checking what the file holds now.
    pub fn plan_save(&self, bo3_root: Option<&Path>, skip_check: &[EditTag]) -> SavePlan {
        let mut plan = SavePlan::default();
        let mut by_gdt: Vec<Vec<(AssetEdit, EditTag)>> = (0..self.gdts.len()).map(|_| Vec::new()).collect();
        for (id, r) in self.records() {
            if let Some(e) = self.edit_for(id) {
                by_gdt[r.gdt.index()].push((e, EditTag::Record(id)));
            }
        }
        for op in &self.ops {
            match &op.kind {
                OpKind::Delete { record, gdt, .. } => {
                    let r = self.record(*record);
                    if let Some(disk) = &r.disk {
                        let e = AssetEdit {
                            disk: Some(disk.clone()),
                            delete: true,
                            name: r.name.clone(),
                            gdf_type: r.type_name.to_string(),
                            parent: r.parent.clone(),
                            baseline: r.contents.baseline.clone(),
                            ..AssetEdit::default()
                        };
                        by_gdt[gdt.index()].push((e, EditTag::Record(*record)));
                    }
                }
                OpKind::Move { ghost: Some(g), .. } => {
                    if let Some(disk) = &g.disk {
                        let e = AssetEdit {
                            disk: Some(disk.clone()),
                            delete: true,
                            name: g.name.clone(),
                            gdf_type: g.type_name.clone(),
                            parent: g.parent.clone(),
                            baseline: Some(g.baseline.clone()),
                            ..AssetEdit::default()
                        };
                        by_gdt[g.gdt.index()].push((e, EditTag::Ghost(op.id)));
                    }
                }
                _ => {}
            }
        }
        for (gdt, _) in self.gdts() {
            if let Some(file) = self.plan_sidecar(gdt, bo3_root, &mut plan.problems) {
                plan.files.push(file);
            }
        }
        for (gdt, g) in self.gdts() {
            let edits = std::mem::take(&mut by_gdt[gdt.index()]);
            if edits.is_empty() && !(g.created && g.path.is_none()) {
                continue;
            }
            if let (Some(path), None) = (&g.path, g.stamp) {
                plan.problems
                    .push(format!("Apex couldn't read {} when it loaded, so it won't write to it.", file_name(path)));
                continue;
            }
            let Some(path) = path_for(&g.name, g.path.as_deref(), bo3_root) else {
                plan.problems.push(format!("{} is sample data: there is no GDT file to save it to.", g.name));
                continue;
            };
            plan.files.push(self.file_plan(FileTarget::Gdt(gdt), path, g.stamp, edits, skip_check));
        }
        plan
    }

    /// The save of one GDT's `.gdtx`, or `None` when the session left its extension data as the file has it. A block is
    /// written only when it holds a value; a saved block emptied this session is deleted (the file with its last
    /// block); untouched blocks, orphans included, stay byte for byte.
    fn plan_sidecar(&self, gdt: GdtId, bo3_root: Option<&Path>, problems: &mut Vec<String>) -> Option<FilePlan> {
        let g = self.gdt(gdt);
        let x = g.sidecar.as_ref()?;
        let mut edits: Vec<(AssetEdit, EditTag)> = Vec::new();
        for b in &x.blocks {
            let e = match &b.disk {
                None => b.contents.values.get().is_some_and(|v| !v.is_empty()).then(|| self.block_edit(b)).flatten(),
                Some(disk) if b.contents.touched && b.contents.values.get().is_some_and(Values::is_empty) => {
                    Some(Self::block_delete(b, disk))
                }
                Some(_) => self.block_edit(b),
            };
            let Some(e) = e else { continue };
            let keys: Vec<&str> = match (&e.set, &e.full) {
                (Some(set), _) => set.keys().collect(),
                (None, Some(full)) => full.keys().collect(),
                _ => Vec::new(),
            };
            let owner =
                g.assets.iter().copied().find(|a| ap_gdt::edits::eq_ignore_case(&self.record(*a).name, &b.asset));
            for key in keys {
                if let Some(t) = owner.and_then(|o| self.core_type(o, key)) {
                    problems.push(format!(
                        "{}: {key} is a {t} key, so it belongs in {}, not in its extension data.",
                        b.asset,
                        g.file_name()
                    ));
                }
            }
            edits.push((e, EditTag::Block(gdt, b.id)));
        }
        // Blocks whose asset was deleted or moved away go with it.
        for b in &x.removed {
            if let Some(disk) = &b.disk {
                edits.push((Self::block_delete(b, disk), EditTag::Block(gdt, b.id)));
            }
        }
        if edits.is_empty() {
            return None;
        }
        if let (Some(path), None) = (&x.path, x.stamp) {
            problems.push(format!("Apex couldn't read {} when it loaded, so it won't write to it.", file_name(path)));
            return None;
        }
        let path =
            x.path.clone().or_else(|| path_for(&g.name, g.path.as_deref(), bo3_root).map(|p| sidecar::path_for(&p)));
        let Some(path) = path else {
            problems
                .push(format!("{} is sample data: there is no GDT file to save its extension data beside.", g.name));
            return None;
        };
        Some(self.file_plan(FileTarget::Sidecar(gdt), path, x.stamp, edits, &[]))
    }

    fn file_plan(
        &self,
        target: FileTarget,
        path: PathBuf,
        expected: Option<Stamp>,
        edits: Vec<(AssetEdit, EditTag)>,
        skip_check: &[EditTag],
    ) -> FilePlan {
        let mut plan = FilePlan { target, path, expected, edits: Vec::new(), tags: Vec::new(), snapshots: Vec::new() };
        for (i, (mut e, tag)) in edits.into_iter().enumerate() {
            if skip_check.contains(&tag) {
                e.baseline = None;
            }
            if !e.delete
                && let Some(values) = self.tag_values(tag)
            {
                plan.snapshots.push((i, values));
            }
            plan.edits.push(e);
            plan.tags.push(tag);
        }
        plan
    }

    /// The in-memory values of what `tag` names, when they are read.
    fn tag_values(&self, tag: EditTag) -> Option<Values> {
        match tag {
            EditTag::Record(id) => self.record(id).contents.values.get().cloned(),
            EditTag::Block(gdt, b) => {
                self.gdt(gdt).sidecar.as_ref()?.block(b).and_then(|b| b.contents.values.get().cloned())
            }
            EditTag::Ghost(_) => None,
        }
    }
}
