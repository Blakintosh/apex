//! Value edits and their undo (C# `AssetEditorViewModel.OnPropertyEdited`, `RevertAll`, `EditHistory.Undo/Redo`, the
//! extension writes, `DiscardSessionNow`'s value half). Every edit path goes through here, so each one captures the
//! baseline first, records into the record's history, clears placement redo, and recounts.
//!
//! Fixed from 0.4.4: every value edit clears placement redo. 0.4.4 cleared it only for the editor's own edits, so
//! after compare's ◀, a table edit, a bulk apply, Undo all or a deffile button, Ctrl+Y could still redo a paste or
//! move from before them (AP-UNDO-16).

use ap_gdt::edits::eq_ignore_case;

use super::AssetStore;
use crate::history::{BatchId, EditStep, PropertyChange};
use crate::record::{RecordId, Timestamp};

/// What a value edit did.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum EditOutcome {
    /// The value was already that: nothing written, nothing recorded (AP-UNDO-12).
    Unchanged,
    /// Written. `stored` is what the asset now holds for the key (`None`: absent, so a derived asset inherits again);
    /// `recorded` is false when the write changed nothing the user sees (the same value spelled as the unowned one).
    Written { before: Option<String>, stored: Option<String>, recorded: bool },
}

/// One extension value to set: `None`, or a value equal to `default`, removes the key.
#[derive(Clone, Copy, Debug)]
pub struct ExtensionWrite<'a> {
    pub extension: &'a str,
    pub key: &'a str,
    pub value: Option<&'a str>,
    pub default: Option<&'a str>,
}

impl<'a> ExtensionWrite<'a> {
    /// `key` of `extension` set to `value`, with no default.
    pub fn new(extension: &'a str, key: &'a str, value: Option<&'a str>) -> Self {
        ExtensionWrite { extension, key, value, default: None }
    }
}

/// A step undone or redone on a record.
#[derive(Clone, Debug)]
pub struct UndoOutcome {
    pub record: RecordId,
    pub changes: Vec<PropertyChange>,
}

impl AssetStore {
    /// Sets one value as the editor does (`None` removes the key: "Use parent value"). A derived asset brought back to
    /// its inherited value, on a key it didn't hold when the session began, inherits again rather than holding a copy
    /// (AP-EDT-30). A `continuous` edit (a scrub tick, an arrow step) merges into the run before it (AP-UNDO-02).
    pub fn set_value(
        &mut self,
        id: RecordId,
        key: &str,
        value: Option<&str>,
        continuous: bool,
        now: Timestamp,
    ) -> EditOutcome {
        self.set_value_in(id, key, value, continuous, None, now)
    }

    /// [`AssetStore::set_value`] for a view that keeps its own stack over the records' histories (table mode): the
    /// step carries `batch`, so the view can undo it as its own (AP-UNDO-19), and a continuous run merges only into a
    /// step of the same batch.
    pub fn set_value_in(
        &mut self,
        id: RecordId,
        key: &str,
        value: Option<&str>,
        continuous: bool,
        batch: Option<BatchId>,
        now: Timestamp,
    ) -> EditOutcome {
        self.capture_baseline(id);
        let unowned = self.unowned_value(id, key).to_owned();
        let rec = &self.records[id.index()];
        let in_baseline = rec.contents.baseline.as_ref().is_some_and(|b| b.contains_key(key));
        let write = match value {
            Some(v) if rec.parent.is_some() && !in_baseline && v == unowned => None,
            other => other,
        };
        let current = self.values(id).get(key).map(String::as_str);
        if current == write {
            return EditOutcome::Unchanged;
        }
        let (rec, reader) = self.split(id);
        let before = rec.contents.set(key, write, &|b| reader.read(b));
        let shown_after = value.unwrap_or(&unowned);
        let recorded = before.as_deref().unwrap_or(&unowned) != shown_after;
        if recorded {
            let change = PropertyChange::new(key, before.clone(), write.map(str::to_owned));
            rec.history.record_edit_in(change, continuous, batch, now);
            self.placement.clear_redo();
        }
        self.recount([id]);
        self.touch();
        EditOutcome::Written { before, stored: write.map(str::to_owned), recorded }
    }

    /// Writes several keys as one undo step that never merges (C# `RecordStep`: compare's ◀, a deffile button, the
    /// table's bulk apply with a `batch`). `None` removes a key. Returns the changes recorded.
    pub fn apply_step(
        &mut self,
        id: RecordId,
        writes: &[(String, Option<String>)],
        batch: Option<BatchId>,
        now: Timestamp,
    ) -> Vec<PropertyChange> {
        self.capture_baseline(id);
        let (rec, reader) = self.split(id);
        let mut changes = Vec::new();
        for (key, value) in writes {
            let before = rec.contents.set(key, value.as_deref(), &|b| reader.read(b));
            if before != *value {
                changes.push(PropertyChange::new(key.clone(), before, value.clone()));
            }
        }
        rec.history.record_step(changes.clone(), batch, now);
        if !changes.is_empty() {
            self.placement.clear_redo();
        }
        self.recount([id]);
        self.touch();
        changes
    }

    /// Remove all overrides (issue #1): a derived asset gives up every value of its own and inherits all of them from
    /// its parent again, as one undo step. Returns how many values went; 0 for an asset with no parent.
    pub fn remove_overrides(&mut self, id: RecordId, now: Timestamp) -> usize {
        if self.records[id.index()].parent.is_none() {
            return 0;
        }
        let writes: Vec<(String, Option<String>)> = self.values(id).keys().map(|k| (k.to_owned(), None)).collect();
        if writes.is_empty() {
            return 0;
        }
        self.apply_step(id, &writes, None, now).len()
    }

    /// Reset to defaults (issue #1): every property its type's deffile defines goes to the deffile's default, as one
    /// undo step. Only values that differ change (one inherited that already equals the default stays inherited).
    /// Returns how many values changed; 0 for a type with no schema.
    pub fn reset_to_defaults(&mut self, id: RecordId, now: Timestamp) -> usize {
        let type_name = self.records[id.index()].type_name().to_owned();
        let Some(schema) = self.schema(&type_name).cloned() else { return 0 };
        let effective = self.effective_values(id);
        let writes: Vec<(String, Option<String>)> = schema
            .properties
            .iter()
            .filter(|p| effective.get(&p.key).map_or(!p.default.is_empty(), |v| *v != p.default))
            .map(|p| (p.key.clone(), Some(p.default.clone())))
            .collect();
        if writes.is_empty() {
            return 0;
        }
        self.apply_step(id, &writes, None, now).len()
    }

    /// Undo all changes on an asset (AP-UNDO-07): every changed key and extension value back to its session baseline,
    /// as one undo step. Returns how many values went back.
    pub fn undo_all(&mut self, id: RecordId, now: Timestamp) -> usize {
        let mut changes = Vec::new();
        for c in self.changes(id) {
            let (rec, reader) = self.split(id);
            let before = rec.contents.set(&c.key, c.was.as_deref(), &|b| reader.read(b));
            changes.push(PropertyChange::new(c.key, before, c.was));
        }
        for (extension, c) in self.extension_changes(id) {
            let before = self.write_extension(id, &extension, &c.key, c.was.as_deref());
            let mut change = PropertyChange::new(c.key, before, c.was);
            change.extension = Some(extension);
            changes.push(change);
        }
        let n = changes.len();
        if n > 0 {
            self.records[id.index()].history.record_step(changes, None, now);
            self.placement.clear_redo();
            self.recount([id]);
            self.touch();
        }
        n
    }

    /// One of `id`'s extension values (its block in its GDT's `.gdtx`).
    pub fn extension_value(&self, id: RecordId, extension: &str, key: &str) -> Option<String> {
        let rec = &self.records[id.index()];
        let x = self.gdts[rec.gdt.index()].sidecar.as_ref()?;
        let reader = self.sidecar_reader(rec.gdt);
        x.get(&rec.name, extension, key, &|b| reader.read(b))
    }

    /// `id`'s values for one extension (empty when it has none).
    pub fn extension_values(&self, id: RecordId, extension: &str) -> crate::record::Values {
        let rec = &self.records[id.index()];
        let Some(x) = self.gdts[rec.gdt.index()].sidecar.as_ref() else { return Default::default() };
        let reader = self.sidecar_reader(rec.gdt);
        x.find(&rec.name, extension)
            .map(|i| x.blocks[i].contents.values(&|b| reader.read(b)).clone())
            .unwrap_or_default()
    }

    /// The type whose deffile declares `key` for `id`, or `None` (C# `ExtensionSidecar.CoreType`): such a key is the
    /// GDT's and never goes in a sidecar.
    pub fn core_type(&self, id: RecordId, key: &str) -> Option<&str> {
        let rec = &self.records[id.index()];
        self.schema(&rec.type_name).and_then(|s| s.find(key)).map(|_| &*rec.type_name)
    }

    /// Sets one extension value as the editor does: `None`, or a value equal to `default`, removes the key (a missing
    /// key already means the default). Recorded in the record's history (AP-UNDO-11). `Err` with the reason when the
    /// key belongs to the GDT.
    pub fn set_extension_value(
        &mut self,
        id: RecordId,
        write: ExtensionWrite<'_>,
        continuous: bool,
        now: Timestamp,
    ) -> Result<EditOutcome, String> {
        let ExtensionWrite { extension, key, value, default } = write;
        if let Some(t) = self.core_type(id, key) {
            return Err(format!("{key} is a {t} key: it belongs in the GDT, not in {extension}'s data."));
        }
        let gdt = self.records[id.index()].gdt;
        let name = self.records[id.index()].name.clone();
        self.sidecar_mut(gdt);
        let path = crate::placement::reader_path(&self.sidecar_reader(gdt));
        let reader = super::Reader::new(&*self.source, self.enc, path.as_deref());
        let Some(x) = self.gdts[gdt.index()].sidecar.as_mut() else { return Ok(EditOutcome::Unchanged) };
        let Ok(before) = x.set(&name, extension, key, value, default, &|b| reader.read(b)) else {
            return Ok(EditOutcome::Unchanged);
        };
        let stored =
            x.find(&name, extension).and_then(|i| x.blocks[i].contents.values(&|b| reader.read(b)).get(key).cloned());
        let mut change = PropertyChange::new(key, before.clone(), stored.clone());
        change.extension = Some(extension.to_owned());
        let rec = &mut self.records[id.index()];
        rec.history.record_edit(change, continuous, now);
        self.placement.clear_redo();
        self.recount([id]);
        self.touch();
        Ok(EditOutcome::Written { before, stored, recorded: true })
    }

    /// Writes several keys of one extension as one edit (a record table's rows, a bulk on/off): `None` removes a key.
    /// One change is recorded as a single-key edit, which a `continuous` run in one cell coalesces into (within one
    /// `batch`); several are one step that never merges. A `batch` ties the step to an operation over many records
    /// (AP-UNDO-08). Returns the changes recorded. `Err` when a key belongs to the GDT (nothing is written then).
    pub fn apply_extension_step(
        &mut self,
        id: RecordId,
        extension: &str,
        writes: &[(String, Option<String>)],
        continuous: bool,
        batch: Option<BatchId>,
        now: Timestamp,
    ) -> Result<Vec<PropertyChange>, String> {
        if let Some((key, t)) = writes.iter().find_map(|(k, _)| self.core_type(id, k).map(|t| (k, t))) {
            return Err(format!("{key} is a {t} key: it belongs in the GDT, not in {extension}'s data."));
        }
        let mut changes = Vec::new();
        for (key, value) in writes {
            let before = self.extension_value(id, extension, key);
            if before.as_deref() == value.as_deref() {
                continue;
            }
            self.write_extension(id, extension, key, value.as_deref());
            let mut change = PropertyChange::new(key.clone(), before, value.clone());
            change.extension = Some(extension.to_owned());
            changes.push(change);
        }
        if changes.is_empty() {
            return Ok(changes);
        }
        let history = &mut self.records[id.index()].history;
        match (changes.as_slice(), batch) {
            ([one], batch) => history.record_edit_in(one.clone(), continuous, batch, now),
            _ => history.record_step(changes.clone(), batch, now),
        }
        self.placement.clear_redo();
        self.recount([id]);
        self.touch();
        Ok(changes)
    }

    /// Writes an extension value in `id`'s current GDT's sidecar, no default and no history (undo, redo, Undo all).
    pub(crate) fn write_extension(
        &mut self,
        id: RecordId,
        extension: &str,
        key: &str,
        value: Option<&str>,
    ) -> Option<String> {
        let gdt = self.records[id.index()].gdt;
        let name = self.records[id.index()].name.clone();
        self.sidecar_mut(gdt);
        let path = crate::placement::reader_path(&self.sidecar_reader(gdt));
        let reader = super::Reader::new(&*self.source, self.enc, path.as_deref());
        let x = self.gdts[gdt.index()].sidecar.as_mut()?;
        x.set(&name, extension, key, value, None, &|b| reader.read(b)).ok().flatten()
    }

    fn write_change(&mut self, id: RecordId, change: &PropertyChange, value: Option<&str>) {
        match &change.extension {
            Some(extension) => {
                self.write_extension(id, extension, &change.key, value);
            }
            None => {
                let (rec, reader) = self.split(id);
                rec.contents.set(&change.key, value, &|b| reader.read(b));
            }
        }
    }

    /// Undoes `id`'s newest step (its changes newest first). Does not consult placement: see
    /// [`AssetStore::undo`] for Ctrl+Z's routing.
    pub fn undo_record(&mut self, id: RecordId, now: Timestamp) -> Option<UndoOutcome> {
        let step: EditStep = self.records[id.index()].history.take_undo(now)?;
        for c in step.changes.iter().rev() {
            self.write_change(id, c, c.before.as_deref());
        }
        let changes = step.changes.clone();
        self.records[id.index()].history.push_redo(step);
        self.recount([id]);
        self.touch();
        Some(UndoOutcome { record: id, changes })
    }

    /// Redoes `id`'s newest undone step.
    pub fn redo_record(&mut self, id: RecordId) -> Option<UndoOutcome> {
        let step = self.records[id.index()].history.take_redo()?;
        for c in &step.changes {
            self.write_change(id, c, c.after.as_deref());
        }
        let changes = step.changes.clone();
        self.records[id.index()].history.push_undone(step);
        self.recount([id]);
        self.touch();
        Some(UndoOutcome { record: id, changes })
    }

    /// Undoes, on each of `ids`, the newest step when it belongs to `batch` (a table's bulk apply as a whole,
    /// AP-UNDO-08). Returns the records undone.
    pub fn undo_batch(&mut self, ids: &[RecordId], batch: BatchId, now: Timestamp) -> Vec<RecordId> {
        let mut done = Vec::new();
        for &id in ids {
            if self.records[id.index()].history.next_undo().is_some_and(|s| s.batch == Some(batch))
                && self.undo_record(id, now).is_some()
            {
                done.push(id);
            }
        }
        done
    }

    /// Redoes, on each of `ids`, the newest undone step when it belongs to `batch`. Returns the records redone.
    pub fn redo_batch(&mut self, ids: &[RecordId], batch: BatchId) -> Vec<RecordId> {
        let mut done = Vec::new();
        for &id in ids {
            if self.records[id.index()].history.next_redo().is_some_and(|s| s.batch == Some(batch))
                && self.redo_record(id).is_some()
            {
                done.push(id);
            }
        }
        done
    }

    /// Discard all changes (AP-UNDO-10, AP-SESS-11): structural edits reversed newest first, every touched record back
    /// to its baseline with its history cleared, extension edits dropped, placement history cleared. Returns how many
    /// changes were discarded.
    pub fn discard_all(&mut self) -> usize {
        let count = self.session_change_count();
        while let Some(op) = self.ops.pop() {
            self.reverse_op(op);
        }
        for i in 0..self.records.len() {
            let rec = &mut self.records[i];
            if let Some(baseline) = rec.contents.baseline.clone() {
                if rec.contents.is_materialized() {
                    rec.contents.replace(baseline);
                }
                rec.session_edits = false;
            }
            rec.history.clear();
        }
        for g in &mut self.gdts {
            if let Some(x) = &mut g.sidecar {
                x.discard_edits();
            }
        }
        self.changed.clear();
        self.placement.clear();
        self.touch();
        count
    }

    /// Whether a value of `id` is the one it would show anyway: equal ignoring case and number spelling to its unowned
    /// value. For views deciding "off-default".
    pub fn is_unowned_value(&self, id: RecordId, key: &str, value: &str) -> bool {
        crate::record::values_equal(value, self.unowned_value(id, key))
    }

    /// The baseline value of `key` on `id` (what "Undo change (was X)" offers).
    pub fn baseline_value(&self, id: RecordId, key: &str) -> Option<&str> {
        let b = self.records[id.index()].contents.baseline.as_ref()?;
        b.iter().find(|(k, _)| eq_ignore_case(k, key)).map(|(_, v)| v.as_str())
    }
}
