//! Change weapon class as a placement step (C# `ChangeWeaponClass`, `RetypeOp`, `UndoRetypeOp`, AP-BRW-42): the root
//! of a weapon family and everything derived from it take another class, and the values the new class can't hold are
//! settled as [`crate::weapon_class`] plans. One undo step and one session op until a save writes it; the root's GDT
//! header is rewritten by the save (the record's type differs from the file's).

use ap_gdt::edits::eq_ignore_case;

use super::StepKind;
use crate::record::{RecordId, Timestamp, Values};
use crate::store::{AssetStore, OpId, OpKind};
use crate::weapon_class::{self, Pick, RemapPlan};

impl AssetStore {
    /// `root` and every asset derived from it at any depth, root first; each level's children by name.
    pub fn family_of(&self, root: RecordId) -> Vec<RecordId> {
        let mut family = vec![root];
        let mut i = 0;
        while i < family.len() {
            let name = self.records[family[i].index()].name.clone();
            let mut kids: Vec<RecordId> = self.derivers_of(&name).to_vec();
            kids.sort_by(|a, b| {
                ap_gdf::ci::cmp_ignore_case(&self.records[a.index()].name, &self.records[b.index()].name)
            });
            for k in kids {
                if !family.contains(&k) {
                    family.push(k);
                }
            }
            i += 1;
        }
        family
    }

    /// The root of `id`'s derivation chain (`id` itself without a parent); `None` when the chain leaves the loaded
    /// assets or loops.
    pub fn root_of(&self, id: RecordId) -> Option<RecordId> {
        let ty = self.records[id.index()].type_name.clone();
        let mut seen = vec![id];
        let mut cur = id;
        while let Some(parent) = self.records[cur.index()].parent.clone() {
            let next = self.find_typed(&ty, &parent)?;
            if seen.contains(&next) {
                return None;
            }
            seen.push(next);
            cur = next;
        }
        Some(cur)
    }

    /// What changing `root`'s family to `to` would do to its values; `None` when either class has no schema.
    pub fn plan_class_change(&self, root: RecordId, to: &str) -> Option<RemapPlan> {
        let from = self.schema(&self.records[root.index()].type_name)?.clone();
        let to = self.schema(to)?.clone();
        let family = self.family_of(root);
        let values: Vec<Values> = family.iter().map(|&r| self.values(r).clone()).collect();
        let refs: Vec<&Values> = values.iter().collect();
        Some(weapon_class::plan(&refs, &from, &to))
    }

    /// Changes `root`'s family to class `to`, one undo step. `Err` (empty when there is nothing to say) when nothing
    /// changed.
    pub fn change_class(
        &mut self,
        root: RecordId,
        to: &str,
        picks: &[Pick],
        keep_orphans: bool,
        now: Timestamp,
    ) -> Result<String, String> {
        let rec = &self.records[root.index()];
        if !rec.live || rec.parent.is_some() {
            return Err(String::new());
        }
        if eq_ignore_case(&rec.type_name, to) || self.schema(&rec.type_name).is_none() || self.schema(to).is_none() {
            return Err(String::new());
        }
        let (name, from) = (rec.name.clone(), rec.type_name.to_string());
        let (family, op) = self.retype(root, to, picks, keep_orphans);
        let others = family.len() - 1;
        let s = if others == 1 { "" } else { "s" };
        let done = if others == 0 {
            format!("Changed {name} to {to}. Ctrl+Z takes it back.")
        } else {
            format!("Changed {name} and {others} derived asset{s} to {to}. Ctrl+Z takes it back.")
        };
        self.placement.push(
            StepKind::Retype {
                root,
                from: from.clone(),
                to: to.to_owned(),
                picks: picks.to_vec(),
                keep: keep_orphans,
                op: Some(op),
            },
            done.clone(),
            format!("{name} is a {from} again"),
            now,
        );
        self.touch();
        Ok(done)
    }

    /// Gives the family `to` and the values the plan settles; returns the family and the op.
    fn retype(&mut self, root: RecordId, to: &str, picks: &[Pick], keep: bool) -> (Vec<RecordId>, OpId) {
        let from = self.records[root.index()].type_name.to_string();
        let family = self.family_of(root);
        let changed = match (self.schema(&from).cloned(), self.schema(to).cloned()) {
            (Some(f), Some(t)) => {
                let values: Vec<Values> = family.iter().map(|&r| self.values(r).clone()).collect();
                let refs: Vec<&Values> = values.iter().collect();
                let plan = weapon_class::plan(&refs, &f, &t);
                weapon_class::apply(&plan, &refs, &t, picks, keep)
            }
            _ => Vec::new(),
        };
        self.commit_retype(root, to, keep, family, changed)
    }

    /// Gives `family` the class `to`, the members in `changed` (`(position in family, new values)`) their new values,
    /// and records the op.
    fn commit_retype(
        &mut self,
        root: RecordId,
        to: &str,
        keep: bool,
        family: Vec<RecordId>,
        changed: Vec<(usize, Values)>,
    ) -> (Vec<RecordId>, OpId) {
        let from = self.records[root.index()].type_name.to_string();
        let mut old_values = Vec::new();
        for (at, new) in changed {
            let id = family[at];
            self.capture_baseline(id);
            old_values.push((id, self.values(id).clone()));
            let rec = &mut self.records[id.index()];
            rec.contents.replace(new);
            rec.contents.touched = true;
        }
        let ty = self.intern(to);
        for &id in &family {
            self.records[id.index()].type_name = ty.clone();
        }
        self.recount(family.iter().copied());
        let gdt_name = self.gdts[self.records[root.index()].gdt.index()].name.clone();
        let op = self.push_op(OpKind::Retype {
            record: root,
            gdt_name,
            from,
            to: to.to_owned(),
            keep,
            family: family.clone(),
            old_values,
        });
        (family, op)
    }

    /// `cls` at launch (C# `Replay`, `ReplayedValues`, `RetypeOp`): the family of `name` in `gdt_name` takes class
    /// `to`; unless `keep`, a key the new class has no field for is dropped from the members that hold one (the other
    /// values come back with the replayed `set`s, like any edit). `None` when the asset isn't loaded, isn't a root, or
    /// the class has no deffile: the journal keeps the record. No undo history (AP-UNDO-21).
    pub fn replay_retype(&mut self, gdt_name: &str, name: &str, to: &str, keep: bool) -> Option<RecordId> {
        let gdt = self.find_gdt(gdt_name)?;
        let root = self.find_in_gdt(gdt, name)?;
        if self.records[root.index()].parent.is_some() {
            return None;
        }
        let schema = self.schema(to)?.clone();
        let family = self.family_of(root);
        let mut changed = Vec::new();
        if !keep {
            for (at, &id) in family.iter().enumerate() {
                let values = self.values(id).clone();
                let orphans: Vec<String> =
                    values.iter().filter(|(k, _)| schema.find(k).is_none()).map(|(k, _)| k.to_owned()).collect();
                if !orphans.is_empty() {
                    let mut kept = values;
                    for key in &orphans {
                        kept.remove(key);
                    }
                    changed.push((at, kept));
                }
            }
        }
        let (family, _) = self.commit_retype(root, to, keep, family, changed);
        self.touch();
        Some(family[0])
    }

    /// Puts a retyped family's class (and the values the change replaced) back.
    pub(crate) fn undo_retype(&mut self, kind: &OpKind) {
        let OpKind::Retype { from, family, old_values, .. } = kind else { return };
        let ty = self.intern(from);
        for &id in family {
            self.records[id.index()].type_name = ty.clone();
        }
        for (id, values) in old_values {
            self.records[id.index()].contents.replace(values.clone());
        }
        self.recount(family.iter().copied());
    }

    pub(super) fn retype_gone(&self, root: RecordId, to: &str, op: Option<OpId>) -> Option<String> {
        let rec = &self.records[root.index()];
        if !rec.live {
            Some(format!("Nothing to take back: {} was deleted after its class changed.", rec.name))
        } else if !eq_ignore_case(&rec.type_name, to) || !self.op_live(op) {
            Some(format!("Nothing to take back: {} isn't a {to}.", rec.name))
        } else {
            None
        }
    }

    pub(super) fn undo_retype_step(&mut self, root: RecordId, to: &str, op: &mut Option<OpId>) -> Vec<RecordId> {
        let rec = &self.records[root.index()];
        if rec.live
            && eq_ignore_case(&rec.type_name, to)
            && self.op_live(*op)
            && let Some(o) = op.take()
            && let Some((_, removed)) = self.remove_op(o)
        {
            self.undo_retype(&removed.kind);
            return self.family_of(root);
        }
        vec![root]
    }

    pub(super) fn redo_retype_step(
        &mut self,
        root: RecordId,
        (from, to): (&str, &str),
        (picks, keep): (&[Pick], bool),
        op: &mut Option<OpId>,
    ) -> Vec<RecordId> {
        let rec = &self.records[root.index()];
        // What the family holds now: values may have been edited since the undo.
        if rec.live && rec.parent.is_none() && eq_ignore_case(&rec.type_name, from) {
            let (family, o) = self.retype(root, to, picks, keep);
            *op = Some(o);
            return family;
        }
        vec![root]
    }
}

impl AssetStore {
    /// Every type that has a deffile schema (C# `SchemaRegistry.TypeNames`), in no particular order.
    pub fn schema_type_names(&self) -> Vec<String> {
        self.schemas.values().map(|s| s.type_name.clone()).collect()
    }
}
