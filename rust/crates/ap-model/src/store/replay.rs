//! Replaying a session journal at launch (the model half of C# `MainViewModel.Session.cs` `Replay`,
//! `ApplyRestoredValues`, `ApplyRestoredExtension`). The journal (`ap-files`) reads entries and calls these in order;
//! each finds the asset by the GDT and name the entry has, makes the same structural op the original edit made, and
//! records no undo history (AP-UNDO-21). `None` means the entry couldn't be applied (its GDT or asset isn't loaded,
//! or its name is taken): the journal keeps it for the next launch.
//!
//! Values come back last, newest `set` per asset: the user's value wins over the file's, and a value the GDT changed
//! since the user edited it is reported (AP-SESS-09).

use super::{AssetStore, GdtFile, OpKind};
use crate::record::{Contents, GdtId, Record, RecordId, Values};
use crate::sidecar::ExtensionValues;

/// One journaled value change: the key, the value the user started from and theirs (`None`: absent).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct JournalChange {
    pub key: String,
    pub old: Option<String>,
    pub new: Option<String>,
}

fn show(v: Option<&str>) -> &str {
    match v {
        None => "(unset)",
        Some("") => "(empty)",
        Some(v) => v,
    }
}

impl AssetStore {
    /// `gdt`: a GDT made last session. Already loaded (it was saved): nothing to do.
    pub fn replay_new_gdt(&mut self, name: &str) -> GdtId {
        if let Some(g) = self.find_gdt(name) {
            return g;
        }
        let mut g = GdtFile::new(name.to_owned(), None, None);
        g.created = true;
        self.gdts.push(g);
        let id = GdtId((self.gdts.len() - 1) as u32);
        self.push_op(OpKind::NewGdt { gdt: id });
        self.touch();
        id
    }

    /// `add`: an asset made, duplicated, copied or derived last session, with the values it was made with.
    #[allow(clippy::too_many_arguments, reason = "one argument per journal field")]
    pub fn replay_add(
        &mut self,
        gdt_name: &str,
        name: &str,
        type_name: &str,
        parent: Option<&str>,
        from: Option<&str>,
        values: Values,
        extension: Option<ExtensionValues>,
    ) -> Option<RecordId> {
        let gdt = self.find_gdt(gdt_name)?;
        if self.find(name).is_some() {
            return None;
        }
        let ty = self.intern(type_name);
        let mut contents = Contents::in_memory(values.clone());
        contents.baseline = Some(values.clone());
        let id = self.push_record(Record::new(name.to_owned(), ty, parent.map(str::to_owned), gdt, contents));
        self.attach(id);
        if let Some(ext) = &extension {
            self.sidecar_mut(gdt);
            let path = crate::placement::reader_path(&self.sidecar_reader(gdt));
            let reader = super::Reader::new(&*self.source, self.enc, path.as_deref());
            if let Some(x) = self.gdts[gdt.index()].sidecar.as_mut() {
                x.add_replayed(name, ext, &|b| reader.read(b));
            }
        }
        let gdt_name = self.gdts[gdt.index()].name.clone();
        self.push_op(OpKind::Add { record: id, gdt_name, from: from.map(str::to_owned), values, extension });
        self.touch();
        Some(id)
    }

    /// `ren`: a rename. Values that referenced the old name come back as those assets' own `set` entries.
    pub fn replay_rename(&mut self, gdt_name: &str, name: &str, to: &str) -> Option<RecordId> {
        let gdt = self.find_gdt(gdt_name)?;
        let id = self.find_in_gdt(gdt, name)?;
        if self.find(to).is_some() {
            return None;
        }
        self.rename_core(id, to);
        Some(id)
    }

    /// `del`: a delete. An asset already gone has nothing left to delete (`None`).
    pub fn replay_delete(&mut self, gdt_name: &str, name: &str) -> Option<RecordId> {
        let gdt = self.find_gdt(gdt_name)?;
        let id = self.find_in_gdt(gdt, name)?;
        self.delete_now(id);
        Some(id)
    }

    /// `mov`: a move, carrying the extension values it carried then. When the old file was saved without the asset and
    /// the new one wasn't, the entry's values bring it back, new in its new GDT.
    #[allow(clippy::too_many_arguments, reason = "one argument per journal field")]
    pub fn replay_move_entry(
        &mut self,
        gdt_name: &str,
        name: &str,
        to: &str,
        type_name: &str,
        parent: Option<&str>,
        values: Option<Values>,
        extension: Option<ExtensionValues>,
    ) -> Option<RecordId> {
        let dest = self.find_gdt(to)?;
        if let Some(moving) = self.find_gdt(gdt_name).and_then(|g| self.find_in_gdt(g, name)) {
            self.replay_move(moving, dest, extension);
            return Some(moving);
        }
        let values = values?;
        if self.find(name).is_some() {
            return None;
        }
        let ty = self.intern(type_name);
        let mut contents = Contents::in_memory(values.clone());
        contents.baseline = Some(values.clone());
        let id = self.push_record(Record::new(name.to_owned(), ty, parent.map(str::to_owned), dest, contents));
        self.attach(id);
        if let Some(ext) = &extension {
            self.sidecar_mut(dest);
            let path = crate::placement::reader_path(&self.sidecar_reader(dest));
            let reader = super::Reader::new(&*self.source, self.enc, path.as_deref());
            if let Some(x) = self.gdts[dest.index()].sidecar.as_mut() {
                x.add_replayed(name, ext, &|b| reader.read(b));
            }
        }
        let to_name = self.gdts[dest.index()].name.clone();
        self.push_op(OpKind::Move {
            record: id,
            from: None,
            from_name: gdt_name.to_owned(),
            to: dest,
            to_name,
            ghost: None,
            blocks: Vec::new(),
            values,
            extension,
        });
        self.touch();
        Some(id)
    }

    /// `flat`: an underive, with the values it flattened to (which already carry every edit before it: the journal
    /// then applies only newer `set`s, with [`AssetStore::restore_values`] `flattened`).
    pub fn replay_underive(&mut self, gdt_name: &str, name: &str, flat: Values) -> Option<RecordId> {
        let gdt = self.find_gdt(gdt_name)?;
        let id = self.find_in_gdt(gdt, name)?;
        self.records[id.index()].parent.as_ref()?;
        self.underive_now(id, flat);
        Some(id)
    }

    /// `set`: puts an asset's journaled values back (the newest `set` per asset is its whole difference). The user's
    /// value wins; one the GDT changed since the user edited it is listed in the returned conflicts ("{asset} · {key}:
    /// yours X, GDT now Y, was Z"). A key edited again since launch is left alone. `flattened`: the asset was underived
    /// by this replay, so its values are its whole truth and are set as they are.
    pub fn restore_values(&mut self, id: RecordId, changes: &[JournalChange], flattened: bool) -> Vec<String> {
        self.capture_baseline(id);
        let mut conflicts = Vec::new();
        let ty = self.records[id.index()].type_name.clone();
        for c in changes {
            let (rec, reader) = self.split(id);
            if flattened {
                rec.contents.set(&c.key, c.new.as_deref(), &|b| reader.read(b));
                continue;
            }
            let baseline = rec.contents.baseline.as_ref().and_then(|b| b.get(&c.key)).cloned();
            let current = rec.contents.values(&|b| reader.read(b)).get(&c.key).cloned();
            let def = self.default_of(&ty, &c.key).to_owned();
            let or_def = |v: &Option<String>| v.clone().unwrap_or_else(|| def.clone());
            if or_def(&current) != or_def(&baseline) {
                continue; // edited again since this launch
            }
            if or_def(&baseline) != or_def(&c.old) && or_def(&baseline) != or_def(&c.new) {
                conflicts.push(format!(
                    "{} · {}: yours {}, GDT now {}, was {}",
                    self.records[id.index()].name,
                    c.key,
                    show(c.new.as_deref()),
                    show(baseline.as_deref()),
                    show(c.old.as_deref())
                ));
            }
            let (rec, reader) = self.split(id);
            rec.contents.set(&c.key, c.new.as_deref(), &|b| reader.read(b));
        }
        self.recount([id]);
        self.touch();
        conflicts
    }

    /// `xset`: puts an asset's journaled extension values back into its block. Conflicts as for
    /// [`AssetStore::restore_values`]; a key the deffile now declares can't be extension data any more and is reported
    /// instead of restored.
    pub fn restore_extension_values(
        &mut self,
        id: RecordId,
        extension: &str,
        changes: &[JournalChange],
    ) -> Vec<String> {
        let mut conflicts = Vec::new();
        let rec = &self.records[id.index()];
        let (name, gdt) = (rec.name.clone(), rec.gdt);
        let file = format!("{}x", self.gdts[gdt.index()].file_name());
        for c in changes {
            if self.core_type(id, &c.key).is_some() {
                conflicts.push(format!(
                    "{name} · {} ({extension}): not restored: its type's deffile declares it now, so it belongs in the GDT",
                    c.key
                ));
                continue;
            }
            let now = self.extension_value(id, extension, &c.key);
            if now != c.old && now != c.new {
                conflicts.push(format!(
                    "{name} · {} ({extension}): yours {}, {file} now {}, was {}",
                    c.key,
                    show(c.new.as_deref()),
                    show(now.as_deref()),
                    show(c.old.as_deref())
                ));
            }
            self.write_extension(id, extension, &c.key, c.new.as_deref());
        }
        self.recount([id]);
        self.touch();
        conflicts
    }
}
