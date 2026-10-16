//! What the save's conflict dialog does to the session (C# `MainViewModel.Save.cs` `ResolveConflicts`,
//! `TakeFileVersion`, `UndoDelete`, AP-SAVE-21): after the changed files are re-read, an asset the user takes the
//! file's version of drops this session's value changes, one they keep that the file no longer has is written back as
//! new, and a delete they let the file win is undone.

use super::{AssetStore, OpKind};
use crate::record::RecordId;

impl AssetStore {
    /// Take the file's: `id` drops this session's value changes and reads as its file holds it now (its body after the
    /// reload). Its undo history stays, as in C#.
    pub fn take_file_version(&mut self, id: RecordId) {
        let (rec, reader) = self.split(id);
        let now = match rec.contents.body {
            Some(body) => reader.read(body),
            None => return, // a record with no body has nothing in a file to take
        };
        rec.contents.replace(now.clone());
        rec.contents.touched = false;
        rec.contents.baseline = Some(now);
        self.recount([id]);
        self.touch();
    }

    /// Keep mine on an asset the file no longer has: it is written back as a new asset.
    pub fn forget_disk(&mut self, id: RecordId) {
        let rec = &mut self.records[id.index()];
        rec.disk = None;
        rec.session_edits = true;
        self.touch();
    }

    /// Take the file's on an asset deleted this session that was changed on disk: the delete is undone (the asset
    /// comes back as the file now has it). False when no delete of `id` is pending.
    pub fn undo_delete(&mut self, id: RecordId) -> bool {
        let Some(at) = self.ops.iter().position(|op| matches!(op.kind, OpKind::Delete { record, .. } if record == id))
        else {
            return false;
        };
        let op = self.ops.remove(at);
        self.reverse_op(op);
        self.touch();
        true
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use ap_gdt::encoding::GdtEncoding;
    use ap_gdt::index::index;
    use ap_gdt::stamp::Stamp;

    use crate::record::Timestamp;
    use crate::store::{AssetStore, GdtLoad, MemorySource};

    const GDT: &[u8] = b"{\r\n\t\"a\" ( \"weapon.gdf\" )\r\n\t{\r\n\t\t\"damage\" \"40\"\r\n\t}\r\n}\r\n";

    fn store() -> AssetStore {
        let mut source = MemorySource::new();
        source.insert("a.gdt", GDT);
        let enc = GdtEncoding::for_code_page(1252);
        let mut store = AssetStore::new(Arc::new(source), enc);
        store.add_gdts(vec![GdtLoad {
            name: "source_data/a.gdt".into(),
            path: Some("a.gdt".into()),
            stamp: Some(Stamp::of(GDT)),
            assets: index(GDT, enc),
            sidecar: None,
        }]);
        store
    }

    #[test]
    fn ap_save_21_take_the_files_drops_the_sessions_changes() {
        let mut s = store();
        let a = s.find("a").unwrap();
        s.set_value(a, "damage", Some("45"), false, Timestamp(1));
        assert_eq!(s.change_count(a), 1);
        s.take_file_version(a);
        assert_eq!(s.change_count(a), 0);
        assert_eq!(s.value(a, "damage"), Some("40"));
        assert!(s.plan_save(None, &[]).is_empty());
    }

    #[test]
    fn ap_save_21_keep_mine_on_a_missing_asset_writes_it_back_new() {
        let mut s = store();
        let a = s.find("a").unwrap();
        s.set_value(a, "damage", Some("45"), false, Timestamp(1));
        s.forget_disk(a);
        let plan = s.plan_save(Some(std::path::Path::new("C:\\bo3")), &[]);
        let edit = &plan.files[0].edits[0];
        assert!(edit.disk.is_none() && edit.full.is_some());
    }
}
