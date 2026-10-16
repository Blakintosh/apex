//! Putting last session back at launch (C# `MainViewModel.Session.cs` `Replay`, `RestoreSession`'s messages,
//! AP-SESS-09): structural records replay in order, then each asset's newest `set` (its whole difference) and each of
//! its extensions' newest `xset` go over what the GDTs hold now. Records that can't apply are kept for the next launch,
//! never dropped. Pure over the store.

use std::collections::{BTreeMap, HashMap};

use ap_files::session::{
    JournalEntry, OP_ADD, OP_CLS, OP_DEL, OP_FLAT, OP_GDT, OP_MOV, OP_REN, OP_SET, OP_TABS, OP_XSET, OrderedMap,
};
use ap_gdt::edits::fold_key;
use ap_model::record::{RecordId, Values};
use ap_model::sidecar::ExtensionValues;
use ap_model::query::group_thousands;
use ap_model::store::{AssetStore, JournalChange};

/// What a replay did, for the status line, the notices and the tabs.
#[derive(Debug, Default)]
pub struct Restored {
    /// "{asset} · {key}: yours X, GDT now Y, was Z", one per value whose GDT changed since it was edited.
    pub conflicts: Vec<String>,
    /// Records that couldn't apply, kept in the journal for the next launch.
    pub unapplied: Vec<JournalEntry>,
    /// The assets those records name, sorted ignoring case.
    pub unapplied_assets: Vec<String>,
    /// The newest `tabs` record.
    pub tabs: Option<JournalEntry>,
}

fn values_of(map: Option<&OrderedMap<String>>) -> Option<Values> {
    map.map(|m| m.iter().map(|(k, v)| (k, v.clone())).collect())
}

fn extension_of(map: Option<&OrderedMap<OrderedMap<String>>>) -> Option<ExtensionValues> {
    map.map(|m| m.iter().map(|(id, v)| (id, values_of(Some(v)).unwrap_or_default())).collect())
}

fn changes_of(e: &JournalEntry) -> Vec<JournalChange> {
    e.changes
        .iter()
        .flatten()
        .map(|c| JournalChange { key: c.key.clone(), old: c.old.clone(), new: c.new.clone() })
        .collect()
}

fn find_in(store: &AssetStore, gdt: Option<&str>, name: Option<&str>) -> Option<RecordId> {
    let (gdt, name) = (gdt?, name?);
    store.find_in_gdt(store.find_gdt(gdt)?, name)
}

/// An `xset`'s asset: the record, or (no asset by that name) the GDT and name it was written for.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
enum ExtOwner {
    Record(RecordId),
    Orphan(String),
}

/// Insertion-ordered map: what C#'s `Dictionary` iterates in, so conflicts come out in journal order.
struct Latest<K> {
    order: Vec<K>,
    map: HashMap<K, JournalEntry>,
}

impl<K: Clone + Eq + std::hash::Hash> Latest<K> {
    fn new() -> Self {
        Latest { order: Vec::new(), map: HashMap::new() }
    }
    fn set(&mut self, key: K, e: JournalEntry) {
        if self.map.insert(key.clone(), e).is_none() {
            self.order.push(key);
        }
    }
    fn remove_where(&mut self, f: impl Fn(&K) -> bool) {
        self.order.retain(|k| !f(k));
        self.map.retain(|k, _| !f(k));
    }
    fn into_ordered(mut self) -> Vec<(K, JournalEntry)> {
        self.order.into_iter().filter_map(|k| self.map.remove(&k).map(|e| (k, e))).collect()
    }
}

/// Where a replay stands: each asset's newest `set` and `xset`, what couldn't apply, what an underive flattened.
struct Replay {
    out: Restored,
    latest: Latest<RecordId>,
    latest_ext: Latest<(ExtOwner, String)>,
    unapplied_sets: Latest<String>,
    flattened: Vec<RecordId>,
    assets: BTreeMap<Vec<u16>, String>,
}

impl Replay {
    /// Kept for the next launch (a `set`: only its newest per asset).
    fn unapplied(&mut self, e: &JournalEntry) {
        if e.op == OP_SET {
            let key = format!("{}|{}", e.gdt.as_deref().unwrap_or(""), e.name.as_deref().unwrap_or("")).to_lowercase();
            self.unapplied_sets.set(key, e.clone());
        } else {
            self.out.unapplied.push(e.clone());
        }
        if let Some(n) = &e.name {
            self.assets.entry(fold_key(n).encode_utf16().collect()).or_insert_with(|| n.clone());
        }
    }

    /// One record, in journal order: structural ones apply now, values are kept for [`Replay::finish`].
    fn entry(&mut self, store: &mut AssetStore, e: &JournalEntry) {
        let (gdt, name) = (e.gdt.as_deref(), e.name.as_deref());
        let applied = match e.op.as_str() {
            OP_GDT => {
                if let Some(g) = gdt {
                    store.replay_new_gdt(g);
                }
                true
            }
            OP_ADD => match (gdt, name, e.type_.as_deref()) {
                (Some(g), Some(n), Some(t)) => {
                    let values = values_of(e.props.as_ref()).unwrap_or_default();
                    let ext = extension_of(e.extension_props.as_ref());
                    store.replay_add(g, n, t, e.parent.as_deref(), e.from.as_deref(), values, ext).is_some()
                }
                _ => true,
            },
            OP_REN => match e.to.as_deref() {
                Some(to) => gdt.zip(name).and_then(|(g, n)| store.replay_rename(g, n, to)).is_some(),
                None => true,
            },
            OP_DEL => {
                // Already gone: nothing left to delete.
                if let Some(id) = gdt.zip(name).and_then(|(g, n)| store.replay_delete(g, n)) {
                    self.latest.remove_where(|r| *r == id);
                    self.latest_ext.remove_where(|(o, _)| *o == ExtOwner::Record(id));
                }
                true
            }
            OP_MOV => self.moved(store, e),
            OP_FLAT => {
                let found = find_in(store, gdt, name).filter(|id| store.record(*id).parent().is_some());
                match (found, values_of(e.props.as_ref()), gdt, name) {
                    (Some(id), Some(flat), Some(g), Some(n)) => {
                        // Its values carry everything up to the underive; a set from before it is already in them.
                        self.latest.remove_where(|r| *r == id);
                        store.replay_underive(g, n, flat);
                        self.flattened.push(id);
                        true
                    }
                    _ => false,
                }
            }
            OP_SET => match find_in(store, gdt, name) {
                Some(id) => {
                    self.latest.set(id, e.clone());
                    let key = format!("{}|{}", gdt.unwrap_or(""), name.unwrap_or("")).to_lowercase();
                    self.unapplied_sets.remove_where(|k| *k == key);
                    true
                }
                None => false,
            },
            OP_XSET => {
                if let (Some(g), Some(n), Some(ext)) = (gdt, name, e.type_.as_deref()) {
                    let owner = find_in(store, Some(g), Some(n))
                        .map_or_else(|| ExtOwner::Orphan(format!("{g}|{n}").to_lowercase()), ExtOwner::Record);
                    self.latest_ext.set((owner, ext.to_lowercase()), e.clone());
                }
                true
            }
            OP_TABS => {
                self.out.tabs = Some(e.clone());
                true
            }
            // The class and the keys it dropped: the family's other values come back with their sets (AP-SAVE-29).
            OP_CLS => match (gdt, name, e.type_.as_deref()) {
                (Some(g), Some(n), Some(t)) => store.replay_retype(g, n, t, e.keep == Some(true)).is_some(),
                _ => true,
            },
            _ => true,
        };
        if !applied {
            self.unapplied(e);
        }
    }

    fn moved(&mut self, store: &mut AssetStore, e: &JournalEntry) -> bool {
        let (gdt, name) = (e.gdt.as_deref(), e.name.as_deref());
        let Some(to) = e.to.as_deref() else { return true };
        // What it held before the move is in the move's own record of its extension values.
        if let Some(moving) = find_in(store, gdt, name) {
            self.latest_ext.remove_where(|(o, _)| *o == ExtOwner::Record(moving));
        }
        gdt.zip(name)
            .and_then(|(g, n)| {
                store.replay_move_entry(
                    g,
                    n,
                    to,
                    e.type_.as_deref().unwrap_or(""),
                    e.parent.as_deref(),
                    if e.type_.is_some() { values_of(e.props.as_ref()) } else { None },
                    extension_of(e.extension_props.as_ref()),
                )
            })
            .is_some()
    }

    /// Each asset's newest values over what its GDT holds now.
    fn finish(mut self, store: &mut AssetStore) -> Restored {
        let sets = std::mem::replace(&mut self.unapplied_sets, Latest::new());
        self.out.unapplied.extend(sets.into_ordered().into_iter().map(|(_, e)| e));
        for (id, e) in std::mem::replace(&mut self.latest, Latest::new()).into_ordered() {
            if store.record(id).is_live() {
                let flat = self.flattened.contains(&id);
                self.out.conflicts.extend(store.restore_values(id, &changes_of(&e), flat));
            }
        }
        for ((owner, _), e) in std::mem::replace(&mut self.latest_ext, Latest::new()).into_ordered() {
            match owner {
                ExtOwner::Record(id) if store.record(id).is_live() => {
                    let ext = e.type_.clone().unwrap_or_default();
                    self.out.conflicts.extend(store.restore_extension_values(id, &ext, &changes_of(&e)));
                }
                // An orphan block (no asset by that name in its GDT) has no record to restore through.
                _ => self.unapplied(&e),
            }
        }
        self.out.unapplied_assets = self.assets.into_values().collect();
        self.out
    }
}

/// Applies `entries` to `store` as C#'s `Replay` does. Records no undo history (AP-UNDO-21).
pub fn replay(store: &mut AssetStore, entries: &[JournalEntry]) -> Restored {
    let mut r = Replay {
        out: Restored::default(),
        latest: Latest::new(),
        latest_ext: Latest::new(),
        unapplied_sets: Latest::new(),
        flattened: Vec::new(),
        assets: BTreeMap::new(),
    };
    for e in entries {
        r.entry(store, e);
    }
    r.finish(store)
}

/// The status line after a restore: "Restored N change(s) from your last session", or "…after Apex closed
/// unexpectedly" when the journal didn't end with `bye`; `None` with nothing restored.
pub fn restored_line(restored: usize, ended_cleanly: bool) -> Option<String> {
    if restored == 0 {
        return None;
    }
    let what = if restored == 1 { "1 change".to_owned() } else { format!("{} changes", group_thousands(restored)) };
    Some(if ended_cleanly {
        format!("Restored {what} from your last session")
    } else {
        format!("Restored {what} after Apex closed unexpectedly")
    })
}

/// The notice after a restore, if any: records that couldn't apply, else values whose GDT changed since. With its
/// detail (up to 40 lines) and whether it offers Review.
pub fn restore_notice(r: &Restored) -> Option<(String, String, bool)> {
    if let Some(first) = r.unapplied_assets.first() {
        let n = r.unapplied_assets.len();
        let who = if n == 1 { first.clone() } else { format!("{first} and {} more", group_thousands(n - 1)) };
        return Some((
            format!("Couldn't restore changes to {who}: not in any loaded GDT. Apex keeps them and tries again next launch."),
            r.unapplied_assets.iter().take(40).cloned().collect::<Vec<_>>().join("\n"),
            false,
        ));
    }
    if r.conflicts.is_empty() {
        return None;
    }
    let n = r.conflicts.len();
    let text = if n == 1 {
        "1 restored value changed in its GDT since you edited it. Your value is kept.".to_owned()
    } else {
        format!("{} restored values changed in their GDTs since you edited them. Your values are kept.", group_thousands(n))
    };
    Some((text, r.conflicts.iter().take(40).cloned().collect::<Vec<_>>().join("\n"), true))
}

#[cfg(test)]
#[path = "restore_tests.rs"]
mod tests;
