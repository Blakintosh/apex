//! The store's two name indexes (records by name, derived records by parent name), ignoring case as
//! `ap_gdt::edits::fold_key` does. A full install has 170,000 assets and the index is built at every launch, so it
//! keeps no copy of a name: a bucket is keyed by the folded name's 128-bit hash and holds the ids in the order they
//! were added, without a list of its own while there is only one (most names).

use std::collections::HashMap;
use std::hash::{BuildHasherDefault, Hasher};

use ap_gdt::edits::fold_hash;

use crate::record::RecordId;

/// The keys are already hashes: the table takes their low 64 bits.
#[derive(Default)]
pub(crate) struct KeyHasher(u64);

impl Hasher for KeyHasher {
    fn finish(&self) -> u64 {
        self.0
    }

    fn write(&mut self, bytes: &[u8]) {
        let mut low = [0u8; 8];
        let n = bytes.len().min(8);
        low[..n].copy_from_slice(&bytes[..n]);
        self.0 = u64::from_le_bytes(low);
    }

    fn write_u128(&mut self, key: u128) {
        self.0 = key as u64;
    }
}

#[derive(Debug)]
enum Ids {
    One(RecordId),
    Many(Vec<RecordId>),
}

impl Ids {
    fn as_slice(&self) -> &[RecordId] {
        match self {
            Ids::One(id) => std::slice::from_ref(id),
            Ids::Many(ids) => ids,
        }
    }
}

/// Record ids by a name, ignoring case, each name's in the order added.
#[derive(Default)]
pub(crate) struct NameIndex {
    map: HashMap<u128, Ids, BuildHasherDefault<KeyHasher>>,
}

impl std::fmt::Debug for NameIndex {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("NameIndex").field("names", &self.map.len()).finish()
    }
}

impl NameIndex {
    pub(crate) fn reserve(&mut self, more: usize) {
        self.map.reserve(more);
    }

    /// The ids under `name`, first added first.
    pub(crate) fn get(&self, name: &str) -> &[RecordId] {
        self.map.get(&fold_hash(name)).map_or(&[], Ids::as_slice)
    }

    /// Adds `id` under `name` unless it is there.
    pub(crate) fn add(&mut self, name: &str, id: RecordId) {
        match self.map.entry(fold_hash(name)) {
            std::collections::hash_map::Entry::Vacant(v) => {
                v.insert(Ids::One(id));
            }
            std::collections::hash_map::Entry::Occupied(mut o) => match o.get_mut() {
                Ids::One(first) if *first == id => {}
                Ids::One(first) => {
                    let both = vec![*first, id];
                    *o.get_mut() = Ids::Many(both);
                }
                Ids::Many(ids) => {
                    if !ids.contains(&id) {
                        ids.push(id);
                    }
                }
            },
        }
    }

    /// Takes `id` out from under `name`.
    pub(crate) fn remove(&mut self, name: &str, id: RecordId) {
        let key = fold_hash(name);
        let empty = match self.map.get_mut(&key) {
            Some(Ids::One(only)) => *only == id,
            Some(Ids::Many(ids)) => {
                ids.retain(|&r| r != id);
                ids.is_empty()
            }
            None => false,
        };
        if empty {
            self.map.remove(&key);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn id(n: usize) -> RecordId {
        RecordId::from_index(n)
    }

    #[test]
    fn names_are_found_ignoring_case_in_the_order_added() {
        let mut index = NameIndex::default();
        index.add("Weapon_A", id(3));
        index.add("weapon_a", id(1));
        index.add("WEAPON_A", id(2));
        index.add("weapon_b", id(9));
        assert_eq!(index.get("weapon_A"), [id(3), id(1), id(2)]);
        assert_eq!(index.get("WEAPON_B"), [id(9)]);
        assert!(index.get("weapon_c").is_empty());
        // A name outside ASCII folds one character at a time, as the lookups elsewhere do.
        index.add("caf\u{e9}", id(4));
        assert_eq!(index.get("CAF\u{c9}"), [id(4)]);
    }

    #[test]
    fn an_id_is_under_a_name_once_and_leaves_alone() {
        let mut index = NameIndex::default();
        index.add("a", id(1));
        index.add("A", id(1));
        assert_eq!(index.get("a"), [id(1)]);
        index.add("a", id(2));
        index.add("a", id(2));
        assert_eq!(index.get("a"), [id(1), id(2)]);
        index.remove("A", id(1));
        assert_eq!(index.get("a"), [id(2)]);
        index.remove("a", id(7));
        assert_eq!(index.get("a"), [id(2)]);
        index.remove("a", id(2));
        assert!(index.get("a").is_empty());
        index.remove("a", id(2));
        index.remove("never", id(2));
        // A name longer than the stack buffer folds the same way.
        let long = "x".repeat(600);
        index.add(&long, id(5));
        assert_eq!(index.get(&long.to_uppercase()), [id(5)]);
    }
}
