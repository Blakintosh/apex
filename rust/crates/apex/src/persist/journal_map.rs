//! The session as journal records (C# `MainViewModel.Session.cs` `SetEntryFor`, `ExtensionEntriesFor`, `TabsEntry`,
//! `BuildCompactJournal`, and the entries each op wrote when it was made). Pure: it reads the store and builds
//! [`JournalEntry`]s; [`super::session`] writes them.
//!
//! The store keeps ops as they are now, so an op's record is named as it was when the op was made by looking at the
//! ops after it: a later rename's old name, a later underive's old parent, a later rename of the parent.
//!
//! What has been journaled is kept in [`Journaled`]; [`Journaled::diff`] gives what a flush appends (new ops at once,
//! then each asset whose whole difference changed, then the tabs), or `None` when ops were taken back (an undo, a save
//! pruning them): the journal is then rewritten whole with [`compact`].

use std::collections::{HashMap, HashSet};

use ap_files::session::{
    JournalChange, JournalEntry, JournalTab, OP_ADD, OP_CLS, OP_DEL, OP_FLAT, OP_GDT, OP_MOV, OP_REN, OP_SET, OP_TABS, OP_XSET,
    OrderedMap,
};
use ap_model::record::{KeyChange, RecordId, Values};
use ap_model::sidecar::ExtensionValues;
use ap_model::store::{AssetStore, OpId, OpKind, SessionOp};

pub fn values_map(values: &Values) -> OrderedMap<String> {
    values.iter().map(|(k, v)| (k, v.clone())).collect()
}

pub fn extension_map(x: &ExtensionValues) -> OrderedMap<OrderedMap<String>> {
    x.iter().map(|(id, values)| (id, values_map(values))).collect()
}

fn change(c: KeyChange) -> JournalChange {
    JournalChange { key: c.key, old: c.was, new: c.now }
}

/// `record`'s name when `ops[at]` was made.
fn name_at(store: &AssetStore, ops: &[SessionOp], at: usize, record: RecordId) -> String {
    for later in &ops[at + 1..] {
        if let OpKind::Rename { record: r, old, .. } = &later.kind
            && *r == record
        {
            return old.clone();
        }
    }
    store.record(record).name().to_owned()
}

/// `record`'s parent when `ops[at]` was made.
fn parent_at(store: &AssetStore, ops: &[SessionOp], at: usize, record: RecordId) -> Option<String> {
    for later in &ops[at + 1..] {
        match &later.kind {
            OpKind::Underive { record: r, old_parent, .. } if *r == record => return Some(old_parent.clone()),
            OpKind::Rename { reparented, old, .. } if reparented.contains(&record) => return Some(old.clone()),
            _ => {}
        }
    }
    store.record(record).parent().map(str::to_owned)
}

/// The record `ops[at]` wrote when it was made.
pub fn op_entry(store: &AssetStore, ops: &[SessionOp], at: usize) -> JournalEntry {
    match &ops[at].kind {
        OpKind::NewGdt { gdt } => JournalEntry { gdt: Some(store.gdt(*gdt).name().to_owned()), ..JournalEntry::new(OP_GDT) },
        OpKind::Add { record, gdt_name, from, values, extension } => JournalEntry {
            gdt: Some(gdt_name.clone()),
            name: Some(name_at(store, ops, at, *record)),
            type_: Some(store.record(*record).type_name().to_owned()),
            parent: parent_at(store, ops, at, *record),
            from: from.clone(),
            props: Some(values_map(values)),
            extension_props: extension.as_ref().map(extension_map),
            ..JournalEntry::new(OP_ADD)
        },
        OpKind::Rename { gdt_name, old, new, .. } => JournalEntry {
            gdt: Some(gdt_name.clone()),
            name: Some(old.clone()),
            to: Some(new.clone()),
            ..JournalEntry::new(OP_REN)
        },
        OpKind::Delete { gdt_name, name, .. } => {
            JournalEntry { gdt: Some(gdt_name.clone()), name: Some(name.clone()), ..JournalEntry::new(OP_DEL) }
        }
        OpKind::Move { record, from_name, to_name, values, extension, .. } => JournalEntry {
            gdt: Some(from_name.clone()),
            name: Some(name_at(store, ops, at, *record)),
            to: Some(to_name.clone()),
            type_: Some(store.record(*record).type_name().to_owned()),
            parent: parent_at(store, ops, at, *record),
            props: Some(values_map(values)),
            extension_props: extension.as_ref().map(extension_map),
            ..JournalEntry::new(OP_MOV)
        },
        OpKind::Underive { record, gdt_name, old_parent, flat, .. } => JournalEntry {
            gdt: Some(gdt_name.clone()),
            name: Some(name_at(store, ops, at, *record)),
            parent: Some(old_parent.clone()),
            props: Some(values_map(flat)),
            ..JournalEntry::new(OP_FLAT)
        },
        OpKind::Retype { record, gdt_name, from, to, keep, .. } => JournalEntry {
            gdt: Some(gdt_name.clone()),
            name: Some(name_at(store, ops, at, *record)),
            type_: Some(to.clone()),
            from: Some(from.clone()),
            keep: keep.then_some(true),
            ..JournalEntry::new(OP_CLS)
        },
    }
}

/// Whether a structural edit not yet saved is filed under GDT `gdt` (Restore previous version refuses then).
pub fn ops_touch_gdt(store: &AssetStore, gdt: &str) -> bool {
    let ops = store.ops();
    (0..ops.len()).any(|i| op_entry(store, ops, i).gdt.as_deref().is_some_and(|g| g.eq_ignore_ascii_case(gdt)))
}

/// `id`'s whole difference from its baseline, compared exactly (an empty list: back to it).
pub fn set_changes(store: &AssetStore, id: RecordId) -> Vec<JournalChange> {
    store.changes(id).into_iter().map(change).collect()
}

/// `id`'s extension values' differences, per extension id, in the order first seen.
pub fn extension_changes(store: &AssetStore, id: RecordId) -> Vec<(String, Vec<JournalChange>)> {
    let mut out: Vec<(String, Vec<JournalChange>)> = Vec::new();
    for (ext, c) in store.extension_changes(id) {
        match out.iter_mut().find(|(e, _)| e.eq_ignore_ascii_case(&ext)) {
            Some((_, list)) => list.push(change(c)),
            None => out.push((ext, vec![change(c)])),
        }
    }
    out
}

fn gdt_name(store: &AssetStore, id: RecordId) -> String {
    store.gdt(store.record(id).gdt()).name().to_owned()
}

pub fn set_entry(store: &AssetStore, id: RecordId, changes: Vec<JournalChange>) -> JournalEntry {
    JournalEntry {
        gdt: Some(gdt_name(store, id)),
        name: Some(store.record(id).name().to_owned()),
        changes: Some(changes),
        ..JournalEntry::new(OP_SET)
    }
}

pub fn xset_entry(store: &AssetStore, id: RecordId, extension: &str, changes: Vec<JournalChange>) -> JournalEntry {
    JournalEntry {
        gdt: Some(gdt_name(store, id)),
        name: Some(store.record(id).name().to_owned()),
        type_: Some(extension.to_owned()),
        changes: Some(changes),
        ..JournalEntry::new(OP_XSET)
    }
}

/// The open tabs (stock tabs are never journaled; Apex has none yet) and the active one's index, `-1` for none.
pub fn tabs_entry(store: &AssetStore, tabs: &[(RecordId, bool)], active: Option<usize>) -> JournalEntry {
    let kept: Vec<JournalTab> = tabs
        .iter()
        .filter(|(id, _)| store.record(*id).is_live())
        .map(|(id, preview)| JournalTab { gdt: gdt_name(store, *id), name: store.record(*id).name().to_owned(), preview: *preview })
        .collect();
    let active = active.and_then(|i| tabs.get(i)).and_then(|(a, _)| {
        tabs.iter().filter(|(id, _)| store.record(*id).is_live()).position(|(id, _)| id == a)
    });
    JournalEntry {
        tabs: Some(kept),
        active: Some(active.and_then(|i| i32::try_from(i).ok()).unwrap_or(-1)),
        ..JournalEntry::new(OP_TABS)
    }
}

fn sorted_changed(store: &AssetStore) -> Vec<RecordId> {
    let mut ids: Vec<RecordId> = store.changed_records().collect();
    ids.sort_unstable();
    ids
}

/// The session as it stands, as the shortest journal that replays to it: head, every op, each changed asset's
/// difference and extension differences, what couldn't be applied last time, then the tabs.
pub fn compact(store: &AssetStore, head: JournalEntry, unapplied: &[JournalEntry], tabs: JournalEntry) -> Vec<JournalEntry> {
    let ops = store.ops();
    let mut list = vec![head];
    list.extend((0..ops.len()).map(|i| op_entry(store, ops, i)));
    for id in sorted_changed(store) {
        let ch = set_changes(store, id);
        if !ch.is_empty() {
            list.push(set_entry(store, id, ch));
        }
        for (ext, ch) in extension_changes(store, id) {
            if !ch.is_empty() {
                list.push(xset_entry(store, id, &ext, ch));
            }
        }
    }
    list.extend(unapplied.iter().cloned());
    list.push(tabs);
    list
}

/// What the journal holds of the session, to tell what a flush must add.
#[derive(Default, Debug)]
pub struct Journaled {
    ops: Vec<OpId>,
    sets: HashMap<RecordId, Vec<JournalChange>>,
    xsets: HashMap<(RecordId, String), Vec<JournalChange>>,
    tabs: Option<JournalEntry>,
}

impl Journaled {
    /// After a rewrite with [`compact`]: the journal holds the session as it stands.
    pub fn reset(&mut self, store: &AssetStore, tabs: JournalEntry) {
        *self = Journaled::default();
        self.ops = store.ops().iter().map(|o| o.id).collect();
        for id in store.changed_records() {
            let ch = set_changes(store, id);
            if !ch.is_empty() {
                self.sets.insert(id, ch);
            }
            for (ext, ch) in extension_changes(store, id) {
                if !ch.is_empty() {
                    self.xsets.insert((id, ext.to_ascii_lowercase()), ch);
                }
            }
        }
        self.tabs = Some(tabs);
    }

    /// The records a flush appends, oldest first: ops made since (at once, before any value, so a replay renames
    /// before it sets), each asset whose whole difference changed, then the tabs if they changed. `None`: an op the
    /// journal has was taken back, so only a rewrite says what the session is.
    pub fn diff(&mut self, store: &AssetStore, tabs: JournalEntry) -> Option<Vec<JournalEntry>> {
        let ops = store.ops();
        let ids: Vec<OpId> = ops.iter().map(|o| o.id).collect();
        if !ids.starts_with(&self.ops) {
            return None;
        }
        let mut out: Vec<JournalEntry> = (self.ops.len()..ops.len()).map(|i| op_entry(store, ops, i)).collect();
        self.ops = ids;

        let mut candidates: Vec<RecordId> = store.changed_records().collect();
        candidates.extend(self.sets.keys().copied());
        candidates.extend(self.xsets.keys().map(|(id, _)| *id));
        candidates.sort_unstable();
        candidates.dedup();
        for id in candidates {
            if !store.record(id).is_live() {
                // Deleted (its `del` says so) or dropped: nothing to set any more.
                self.sets.remove(&id);
                self.xsets.retain(|(r, _), _| *r != id);
                continue;
            }
            let ch = set_changes(store, id);
            let was = self.sets.get(&id);
            if was.map_or(!ch.is_empty(), |w| *w != ch) {
                out.push(set_entry(store, id, ch.clone()));
                if ch.is_empty() {
                    self.sets.remove(&id);
                } else {
                    self.sets.insert(id, ch);
                }
            }
            let now = extension_changes(store, id);
            let mut seen: HashSet<String> = HashSet::new();
            for (ext, ch) in now {
                let key = (id, ext.to_ascii_lowercase());
                seen.insert(key.1.clone());
                if self.xsets.get(&key).map_or(!ch.is_empty(), |w| *w != ch) {
                    out.push(xset_entry(store, id, &ext, ch.clone()));
                    if ch.is_empty() {
                        self.xsets.remove(&key);
                    } else {
                        self.xsets.insert(key, ch);
                    }
                }
            }
            // A block the journal last saw with values that has none now: back to its baseline.
            let gone: Vec<(RecordId, String)> =
                self.xsets.keys().filter(|(r, e)| *r == id && !seen.contains(e)).cloned().collect();
            for key in gone {
                out.push(xset_entry(store, id, &key.1, Vec::new()));
                self.xsets.remove(&key);
            }
        }
        if self.tabs.as_ref() != Some(&tabs) {
            out.push(tabs.clone());
            self.tabs = Some(tabs);
        }
        Some(out)
    }
}

#[cfg(test)]
#[path = "journal_map_tests.rs"]
mod tests;
