//! A GDT's extension data (C# `ExtensionSidecar`): `name.gdtx` beside `name.gdt`. APE drops every key its deffile
//! doesn't declare when it saves a GDT, so extension keys live here instead, in GDT syntax, one block per asset and
//! extension id with the id where a GDT has its gdf (`"ar_foo_zm" ( "weapon-tech" ) { … }`). APE ignores the file.
//! The save treats it like any GDT (splice, backup, replace, verify, conflicts); its blocks are records whose name is
//! the asset and whose type is the extension id (AP-EXT-11, AP-EXT-17).
//!
//! Blocks follow their asset: a rename renames them, a delete or move takes them out (a saved one is then deleted
//! from the file by the next save), Discard all puts everything back. Blocks whose asset isn't in the GDT (renamed or
//! deleted outside Apex) are orphans and are kept byte for byte.

use std::path::{Path, PathBuf};

use ap_gdt::edits::{DiskRef, ValueMap, eq_ignore_case};
use ap_gdt::index::{Header, IndexedAsset};
use ap_gdt::stamp::Stamp;

use crate::record::{BodyRef, Contents, Load, Values};

/// The sidecar's file extension.
pub const EXTENSION: &str = ".gdtx";

/// Where a GDT's sidecar lives: the GDT's path plus `x`.
pub fn path_for(gdt_path: &Path) -> PathBuf {
    let mut p = gdt_path.as_os_str().to_owned();
    p.push("x");
    PathBuf::from(p)
}

/// An asset's extension values by extension id (case-insensitive).
pub type ExtensionValues = ValueMap<Values>;

/// A block within one sidecar.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct BlockId(pub(crate) u32);

/// One asset's data for one extension.
#[derive(Clone, Debug)]
pub struct Block {
    pub(crate) id: BlockId,
    /// The asset's name.
    pub(crate) asset: String,
    /// The extension id (empty for a `[ "parent" ]` block, which Apex keeps but never reads as data).
    pub(crate) extension: String,
    /// Set only for a `[ "parent" ]` block.
    pub(crate) parent: Option<String>,
    pub(crate) disk: Option<DiskRef>,
    pub(crate) contents: Contents,
    pub(crate) session_edits: bool,
}

impl Block {
    pub fn id(&self) -> BlockId {
        self.id
    }

    pub fn asset(&self) -> &str {
        &self.asset
    }

    pub fn extension(&self) -> &str {
        &self.extension
    }

    pub fn disk(&self) -> Option<&DiskRef> {
        self.disk.as_ref()
    }

    pub fn contents(&self) -> &Contents {
        &self.contents
    }

    fn is_data(&self) -> bool {
        self.parent.is_none()
    }
}

/// A GDT's extension data. Present once the GDT has a `.gdtx` or a value was set this session; it counts as absent
/// again ([`Sidecar::is_absent`]) when it has no file and no blocks.
#[derive(Clone, Debug, Default)]
pub struct Sidecar {
    /// The file; `None` until a save creates it, and again after a save removes it.
    pub(crate) path: Option<PathBuf>,
    pub(crate) stamp: Option<Stamp>,
    pub(crate) blocks: Vec<Block>,
    /// Saved blocks taken out with their asset (deleted, or moved to another GDT): the next save deletes them.
    pub(crate) removed: Vec<Block>,
    /// Loading found the file only as the temp file of a removal that didn't finish, and put it back.
    pub recovered: bool,
    next_id: u32,
}

impl Sidecar {
    pub fn path(&self) -> Option<&Path> {
        self.path.as_deref()
    }

    pub fn stamp(&self) -> Option<Stamp> {
        self.stamp
    }

    pub fn blocks(&self) -> &[Block] {
        &self.blocks
    }

    pub fn removed(&self) -> &[Block] {
        &self.removed
    }

    /// No file and nothing in memory: the GDT has no extension data.
    pub fn is_absent(&self) -> bool {
        self.path.is_none() && self.blocks.is_empty() && self.removed.is_empty()
    }

    fn new_id(&mut self) -> BlockId {
        self.next_id += 1;
        BlockId(self.next_id)
    }

    fn new_block(&mut self, asset: &str, extension: &str, contents: Contents) -> Block {
        Block {
            id: self.new_id(),
            asset: asset.to_owned(),
            extension: extension.to_owned(),
            parent: None,
            disk: None,
            contents,
            session_edits: false,
        }
    }

    /// The index of `asset`'s block for `extension`. With several, one that came with the asset this session (made,
    /// copied or renamed to this name) wins over one the file has under the name, which then belonged to no asset;
    /// else the first.
    pub fn find(&self, asset: &str, extension: &str) -> Option<usize> {
        let mut first = None;
        for (i, b) in self.blocks.iter().enumerate() {
            if !b.is_data() || !eq_ignore_case(&b.asset, asset) || !eq_ignore_case(&b.extension, extension) {
                continue;
            }
            match &b.disk {
                Some(d) if eq_ignore_case(&d.name, &b.asset) => {
                    first.get_or_insert(i);
                }
                _ => return Some(i),
            }
        }
        first
    }

    pub fn block(&self, id: BlockId) -> Option<&Block> {
        self.blocks.iter().find(|b| b.id == id)
    }

    pub(crate) fn block_mut(&mut self, id: BlockId) -> Option<&mut Block> {
        self.blocks.iter_mut().find(|b| b.id == id)
    }

    /// One extension value of `asset`.
    pub(crate) fn get(&self, asset: &str, extension: &str, key: &str, load: Load<'_>) -> Option<String> {
        let i = self.find(asset, extension)?;
        self.blocks[i].contents.values(load).get(key).cloned()
    }

    /// Sets one extension value; `None`, or a value equal to `default` (C# `ValuesEqual`), removes the key, because a
    /// missing key already means the default. A block is made for the first value and dropped again if it empties
    /// before it was ever saved; a saved block that empties is deleted from the file by the next save. Returns the
    /// value before, or `Err(())` when nothing changed. The caller has checked the key isn't the deffile's.
    pub(crate) fn set(
        &mut self,
        asset: &str,
        extension: &str,
        key: &str,
        value: Option<&str>,
        default: Option<&str>,
        load: Load<'_>,
    ) -> Result<Option<String>, ()> {
        let value = match (value, default) {
            (Some(v), Some(d)) if crate::record::values_equal(v, d) => None,
            (v, _) => v,
        };
        let i = match self.find(asset, extension) {
            Some(i) => i,
            None => {
                if value.is_none() {
                    return Err(());
                }
                let block = self.new_block(asset, extension, Contents::in_memory(Values::new()));
                self.blocks.push(block);
                self.blocks.len() - 1
            }
        };
        let block = &mut self.blocks[i];
        block.contents.capture_baseline(load);
        let before = block.contents.values(load).get(key).cloned();
        if before.as_deref() == value {
            return Err(());
        }
        block.contents.set(key, value, load);
        block.session_edits = true;
        if block.disk.is_none() && block.contents.values(load).is_empty() {
            self.blocks.remove(i);
        }
        Ok(before)
    }

    /// Every block of `asset` (one per extension), by index.
    pub fn blocks_of(&self, asset: &str) -> Vec<usize> {
        (0..self.blocks.len())
            .filter(|&i| self.blocks[i].is_data() && eq_ignore_case(&self.blocks[i].asset, asset))
            .collect()
    }

    /// Whether any data block is under `name`.
    pub fn has_blocks_of(&self, name: &str) -> bool {
        self.blocks.iter().any(|b| b.is_data() && eq_ignore_case(&b.asset, name))
    }

    /// The asset was renamed: its blocks are known by the new name, and a save renames them in the file. A block
    /// already under the new name belongs to no asset; where the asset brings a block of the same extension, that one
    /// is replaced (taken out as a deleted asset's is) and returned for [`Sidecar::restore`]. Where it brings none, the
    /// block is kept and is the asset's from now on.
    pub(crate) fn rename(&mut self, from: &str, to: &str, load: Load<'_>) -> Vec<Block> {
        let own: Vec<BlockId> = self.blocks_of(from).into_iter().map(|i| self.blocks[i].id).collect();
        let mut replaced = Vec::new();
        if !eq_ignore_case(from, to) {
            let theirs: Vec<BlockId> = self.blocks_of(to).into_iter().map(|i| self.blocks[i].id).collect();
            for id in theirs {
                let Some(b) = self.block(id) else { continue };
                let ext = b.extension.clone();
                let clash = own.iter().any(|o| self.block(*o).is_some_and(|ob| eq_ignore_case(&ob.extension, &ext)));
                if clash && let Some(taken) = self.take(id, load) {
                    replaced.push(taken);
                }
            }
        }
        for id in own {
            if let Some(b) = self.block_mut(id) {
                b.asset = to.to_owned();
            }
        }
        replaced
    }

    /// Takes the asset's blocks out (it was deleted, or moved to another GDT) and returns them for
    /// [`Sidecar::restore`]. A saved block is deleted from the file by the next save; one never saved just goes.
    pub(crate) fn detach(&mut self, asset: &str, load: Load<'_>) -> Vec<Block> {
        let ids: Vec<BlockId> = self.blocks_of(asset).into_iter().map(|i| self.blocks[i].id).collect();
        let mut taken = Vec::with_capacity(ids.len());
        for id in ids {
            taken.extend(self.take(id, load));
        }
        taken
    }

    fn take(&mut self, id: BlockId, load: Load<'_>) -> Option<Block> {
        let at = self.blocks.iter().position(|b| b.id == id)?;
        let mut block = self.blocks.remove(at);
        if block.disk.is_some() {
            // What Apex read is what the save's delete is checked against, as for a moved asset's ghost.
            block.contents.capture_baseline(load);
            self.removed.push(block.clone());
        }
        Some(block)
    }

    /// Puts blocks [`Sidecar::detach`] took out back (the delete or move was undone).
    pub(crate) fn restore(&mut self, blocks: Vec<Block>) {
        for b in blocks {
            self.removed.retain(|r| r.id != b.id);
            if !self.blocks.iter().any(|x| x.id == b.id) {
                self.blocks.push(b);
            }
        }
    }

    /// A save deleted a removed block from the file: it leaves the session.
    pub(crate) fn forget(&mut self, id: BlockId) -> bool {
        let before = self.removed.len();
        self.removed.retain(|r| r.id != id);
        self.removed.len() != before
    }

    /// The asset's values per extension (its blocks' current values); `None` when it has no block with a value.
    pub(crate) fn values_of(&self, asset: &str, load: Load<'_>) -> Option<ExtensionValues> {
        let mut out: Option<ExtensionValues> = None;
        for i in self.blocks_of(asset) {
            let b = &self.blocks[i];
            let values = b.contents.values(load);
            if !values.is_empty() {
                out.get_or_insert_with(ValueMap::new).insert(b.extension.clone(), values.clone());
            }
        }
        out
    }

    /// New blocks for `asset` holding `values`, as a duplicate (or a moved asset) starts with them: they read as
    /// unchanged, and a save writes them as new blocks.
    pub(crate) fn add(&mut self, asset: &str, values: &ExtensionValues) {
        for (id, props) in values.iter() {
            if props.is_empty() {
                continue;
            }
            let mut contents = Contents::in_memory(props.clone());
            contents.baseline = Some(props.clone());
            let block = self.new_block(asset, id, contents);
            self.blocks.push(block);
        }
    }

    /// [`Sidecar::add`] for a journal replaying a copy or a move: a block the file already has under the asset's name
    /// is that asset's (a save wrote the `.gdtx` and stopped before the GDT), so it takes the values instead of a
    /// second block being made beside it.
    pub(crate) fn add_replayed(&mut self, asset: &str, values: &ExtensionValues, load: Load<'_>) {
        for (id, props) in values.iter() {
            let saved = self.blocks.iter().position(|b| {
                b.is_data()
                    && b.disk.as_ref().is_some_and(|d| eq_ignore_case(&d.name, asset))
                    && eq_ignore_case(&b.asset, asset)
                    && eq_ignore_case(&b.extension, id)
            });
            let Some(at) = saved else {
                let mut one = ValueMap::new();
                one.insert(id, props.clone());
                self.add(asset, &one);
                continue;
            };
            let block = &mut self.blocks[at];
            block.contents.capture_baseline(load);
            let stale: Vec<String> =
                block.contents.values(load).keys().filter(|k| !props.contains_key(k)).map(str::to_owned).collect();
            let mut changed = false;
            for key in stale {
                changed |= block.contents.set(&key, None, load).is_some();
            }
            for (key, value) in props.iter() {
                changed |= block.contents.set(key, Some(value), load).as_deref() != Some(value.as_str());
            }
            if changed {
                block.session_edits = true;
            }
        }
    }

    /// The session's edits are discarded: each block reads as it did before the session touched it, and blocks the
    /// session made go. The file is untouched.
    pub(crate) fn discard_edits(&mut self) {
        self.blocks.retain(|b| b.disk.is_some());
        let removed = std::mem::take(&mut self.removed);
        self.restore(removed);
        for b in &mut self.blocks {
            if let Some(d) = &b.disk {
                b.asset = d.name.clone();
            }
            if let Some(baseline) = b.contents.baseline.clone()
                && b.contents.is_materialized()
            {
                b.contents.replace(baseline);
            }
            b.session_edits = false;
        }
    }

    /// Blocks whose asset isn't in the GDT (`is_asset` says which names are): kept as they are until the user
    /// re-points or removes them.
    pub fn orphans<'a>(&'a self, is_asset: impl Fn(&str) -> bool + 'a) -> impl Iterator<Item = &'a Block> + 'a {
        self.blocks.iter().filter(move |b| !is_asset(&b.asset))
    }

    /// Brings the blocks in line with the indexed `.gdtx` (C# `GdtLoader.ApplySidecar`), as a reload does for a GDT:
    /// blocks are matched by the asset and extension id they have in the file, a block with unsaved edits keeps them,
    /// one seen but not edited reads as the file now, and blocks no longer in the file go unless they have edits.
    /// `load_new` reads a body of the new file.
    pub(crate) fn apply_file(
        &mut self,
        path: PathBuf,
        stamp: Option<Stamp>,
        entries: &[IndexedAsset],
        load_new: Load<'_>,
    ) {
        self.path = Some(path);
        self.stamp = stamp;
        // Every block the file had (removed ones too: they are still in the file until a save deletes them there),
        // in file order per (asset, id), so a file holding one block twice matches its blocks one to one.
        let mut pending: Vec<(bool, BlockId)> = Vec::new();
        for b in &self.blocks {
            if b.disk.is_some() {
                pending.push((false, b.id));
            }
        }
        for b in &self.removed {
            if b.disk.is_some() {
                pending.push((true, b.id));
            }
        }
        let mut matched: Vec<(bool, BlockId)> = Vec::new();
        for e in entries {
            let (extension, parent) = match &e.kind {
                Header::Type(t) => (t.clone(), None),
                Header::Parent(p) => (String::new(), Some(p.clone())),
            };
            let body = (!e.body.is_empty()).then(|| BodyRef { start: e.body.start, len: e.body.len() });
            let disk = stamp.map(|_| DiskRef {
                name: e.name.clone(),
                parent: parent.clone(),
                body_offset: e.body.start,
                gdf_type: None,
            });
            let hit = pending.iter().position(|&(rm, id)| {
                self.get_any(rm, id).is_some_and(|b| {
                    b.disk.as_ref().is_some_and(|d| eq_ignore_case(&d.name, &e.name))
                        && eq_ignore_case(&b.extension, &extension)
                })
            });
            let target = match hit {
                Some(at) => Some(pending.remove(at)),
                None => self
                    .blocks
                    .iter()
                    .find(|b| {
                        b.disk.is_none()
                            && b.parent == parent
                            && eq_ignore_case(&b.asset, &e.name)
                            && eq_ignore_case(&b.extension, &extension)
                    })
                    .map(|b| (false, b.id)),
            };
            if let Some((removed, id)) = target {
                matched.push((removed, id));
                let Some(b) = self.get_any_mut(removed, id) else { continue };
                b.disk = disk;
                b.contents.body = body;
                // Its values stay what Apex read, so the delete is checked against them ("changed before delete").
                if b.session_edits || removed {
                    continue;
                }
                if b.contents.baseline.is_some() && b.contents.is_materialized() {
                    let now = body.map_or_else(Values::new, load_new);
                    b.contents.replace(now.clone());
                    b.contents.rebase(Some(now));
                    b.session_edits = false;
                } else {
                    b.contents.drop_materialized();
                }
                continue;
            }
            let id = self.new_id();
            self.blocks.push(Block {
                id,
                asset: e.name.clone(),
                extension,
                parent,
                disk,
                contents: Contents::on_disk(body),
                session_edits: false,
            });
        }
        // Left in `pending`: blocks the file no longer has. One with unsaved edits stays (saving then asks).
        let gone: Vec<(bool, BlockId)> = pending;
        self.blocks.retain(|b| !gone.contains(&(false, b.id)) || b.session_edits);
        // A removed block the file no longer has leaves nothing to delete; undoing its delete writes it again, as new.
        for (removed, id) in gone {
            if removed {
                self.forget(id);
            }
        }
    }

    fn get_any(&self, removed: bool, id: BlockId) -> Option<&Block> {
        if removed { self.removed.iter().find(|b| b.id == id) } else { self.block(id) }
    }

    fn get_any_mut(&mut self, removed: bool, id: BlockId) -> Option<&mut Block> {
        if removed { self.removed.iter_mut().find(|b| b.id == id) } else { self.block_mut(id) }
    }

    /// The `.gdtx` is gone from disk (C# `GdtLoader.RemoveSidecar`): blocks without edits go; edited ones stay, as
    /// new, so the next save writes them to a new file rather than losing them.
    pub(crate) fn remove_file(&mut self) {
        self.path = None;
        self.stamp = None;
        self.blocks.retain(|b| b.disk.is_none() || b.session_edits);
        for b in &mut self.blocks {
            b.disk = None;
            b.contents.body = None;
        }
        self.removed.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn no_load() -> impl Fn(BodyRef) -> Values {
        |_| Values::new()
    }

    #[test]
    fn ap_ext_11_set_makes_a_block_and_an_unsaved_empty_block_goes() {
        let load = no_load();
        let mut x = Sidecar::default();
        assert_eq!(x.set("ar", "weapon-tech", "wtKick1", Some("1,2"), None, &load), Ok(None));
        assert_eq!(x.blocks().len(), 1);
        assert_eq!(x.get("AR", "WEAPON-TECH", "wtkick1", &load).as_deref(), Some("1,2"));
        // Same value: nothing changes.
        assert_eq!(x.set("ar", "weapon-tech", "wtKick1", Some("1,2"), None, &load), Err(()));
        // The default removes the key, and the never-saved block with it.
        assert_eq!(x.set("ar", "weapon-tech", "wtKick1", Some("0"), Some("0.0"), &load), Ok(Some("1,2".into())));
        assert!(x.blocks().is_empty());
        assert_eq!(x.set("ar", "weapon-tech", "wtKick1", None, None, &load), Err(()));
    }

    #[test]
    fn ap_ext_17_blocks_follow_rename_and_detach_restore() {
        let load = no_load();
        let mut x = Sidecar::default();
        x.set("a", "ext", "k", Some("1"), None, &load).unwrap();
        x.set("b", "ext", "k", Some("2"), None, &load).unwrap();
        // b's block is replaced by a's under the new name.
        let replaced = x.rename("a", "b", &load);
        assert_eq!(replaced.len(), 1);
        assert_eq!(x.get("b", "ext", "k", &load).as_deref(), Some("1"));
        let taken = x.detach("b", &load);
        assert_eq!(taken.len(), 1);
        assert!(x.removed().is_empty(), "never saved: nothing for the save to delete");
        x.restore(taken);
        assert_eq!(x.get("b", "ext", "k", &load).as_deref(), Some("1"));
    }

    #[test]
    fn ap_ext_17_add_copies_values_and_reads_unchanged() {
        let load = no_load();
        let mut x = Sidecar::default();
        let mut values: ExtensionValues = ValueMap::new();
        values.insert("ext", [("k", "1".to_owned())].into_iter().collect());
        values.insert("empty", Values::new());
        x.add("copy", &values);
        assert_eq!(x.blocks().len(), 1);
        assert!(x.blocks()[0].contents().changes(|_| None).is_empty());
        let back = x.values_of("COPY", &load).unwrap();
        assert_eq!(back.get("EXT").and_then(|v| v.get("k")).map(String::as_str), Some("1"));
    }

    #[test]
    fn ap_data_28_parent_blocks_are_kept_but_never_read_as_data_and_match_ignoring_case() {
        use ap_gdt::encoding::GdtEncoding;
        use ap_gdt::index::index;
        let text = b"{\r\n\"w\" ( \"weapon-tech\" ) {\r\n\"wtKick1\" \"1,2\"\r\n}\r\n\"W\" ( \"Weapon-Tech\" ) {\r\n\"wtKick2\" \"3\"\r\n}\r\n\"w\" [ \"base\" ] {\r\n\"k\" \"9\"\r\n}\r\n}\r\n";
        let entries = index(text, GdtEncoding::western());
        // The bodies are read from the file's bytes, as the store reads them.
        let load = |b: BodyRef| -> Values {
            ap_gdt::parse::parse_body(&text[b.start..b.start + b.len], GdtEncoding::western())
                .iter()
                .map(|(k, v)| (k.to_owned(), v.to_owned()))
                .collect()
        };
        let mut x = Sidecar::default();
        x.apply_file(PathBuf::from("w.gdtx"), Some(Stamp::of(text)), &entries, &load);
        assert_eq!(x.blocks().len(), 3, "the parent block is kept");
        assert!(x.blocks().iter().any(|b| b.parent.as_deref() == Some("base")));
        // Read as data it is nothing: no value of its appears under any extension, and it is never an extension.
        assert!(x.find("w", "").is_none());
        assert!(x.values_of("w", &load).is_some_and(|v| v.get("").is_none() && v.get("k").is_none()));
        // Asset and extension id match ignoring case, and the key too.
        assert_eq!(x.get("W", "WEAPON-TECH", "wtkick1", &load).as_deref(), Some("1,2"));
        assert!(x.find("W", "Weapon-Tech").is_some());
        // Reloading the same file matches its blocks one for one, the parent block included.
        x.apply_file(PathBuf::from("w.gdtx"), Some(Stamp::of(text)), &entries, &load);
        assert_eq!(x.blocks().len(), 3);
        assert!(x.blocks().iter().all(|b| b.disk.is_some()));
    }

    #[test]
    fn path_for_appends_x() {
        assert_eq!(path_for(Path::new(r"C:\bo3\source_data\a.gdt")), PathBuf::from(r"C:\bo3\source_data\a.gdtx"));
    }
}
