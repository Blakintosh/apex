//! What a save asks of one GDT (C# `GdtEdits.cs`): per asset, only what the session changed, plus what Apex read so a
//! change made on disk meanwhile shows up as a conflict instead of being overwritten. Also APE's key order, which new
//! keys and new assets are written in, and the `.gdtx` variant of it.

use std::borrow::Cow;
use std::cmp::Ordering;
use std::collections::HashMap;

/// Which asset in a GDT an edit is about: its name and body offset in the bytes Apex last read. The offset tells
/// apart two assets with the same name in one file; the name finds the asset again after the file changed underneath
/// (offsets moved). `gdf_type` is a root asset's type there (`None` for a derived one), which tells a save that Change
/// weapon class gave it another.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DiskRef {
    pub name: String,
    pub parent: Option<String>,
    pub body_offset: usize,
    pub gdf_type: Option<String>,
}

/// One asset's part in a save. An existing asset (`disk` set) carries only what the session changed: its header
/// (name, parent, type) and `set`, the keys whose value changed (`None`: removed). Everything else in its body stays
/// as the file has it, including changes other programs made. A new asset carries all its values in `full`.
#[derive(Clone, Debug, Default)]
pub struct AssetEdit {
    pub disk: Option<DiskRef>,
    pub delete: bool,
    /// The asset's name after the save.
    pub name: String,
    /// gdf type (without `.gdf`) of a root asset; in a `.gdtx`, the block's extension id. Empty when unknown.
    pub gdf_type: String,
    /// Derivation parent; `None` for a root asset.
    pub parent: Option<String>,
    /// Existing asset: changed keys and their new values (`None`: remove the key).
    pub set: Option<ValueMap<Option<String>>>,
    /// Existing asset: the values the session's changes were made against (the asset as Apex read it). A changed key
    /// whose value on disk no longer matches is a conflict. `None` when unknown (the asset was never read).
    pub baseline: Option<ValueMap<String>>,
    /// New asset: every value, written in APE's key order.
    pub full: Option<ValueMap<String>>,
}

impl AssetEdit {
    pub fn is_new(&self) -> bool {
        self.disk.is_none() && !self.delete
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum AssetConflictKind {
    /// A value the session changed was also changed on disk, to something else.
    ValuesChanged,
    /// The asset the session changed is no longer in the file.
    MissingOnDisk,
    /// The file now has several assets by this name, so Apex can't tell which one was edited.
    Ambiguous,
    /// A new or renamed asset's name is already used in the file.
    NameTaken,
    /// An asset deleted in the session was changed on disk since Apex read it.
    ChangedBeforeDelete,
}

/// A key in conflict: the value Apex read (`was`), the file's now, and the session's.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct KeyConflict {
    pub key: String,
    pub was: Option<String>,
    pub on_disk: Option<String>,
    pub mine: Option<String>,
}

/// An asset in conflict. `edit` is the index of its edit in the slice given to the splice; `asset` is the name the
/// file has it under (the edit's disk name, else its name), as C#'s `AssetConflict.Asset`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AssetConflict {
    pub edit: usize,
    pub asset: String,
    pub kind: AssetConflictKind,
    pub keys: Vec<KeyConflict>,
}

impl AssetConflict {
    pub(crate) fn new(edit: usize, e: &AssetEdit, kind: AssetConflictKind, keys: Vec<KeyConflict>) -> Self {
        let asset = e.disk.as_ref().map_or_else(|| e.name.clone(), |d| d.name.clone());
        AssetConflict { edit, asset, kind, keys }
    }
}

// ── Key order ───────────────────────────────────────────────────────────────

/// The order a file's keys are kept in: APE's for a GDT, the numeric-aware one for a `.gdtx`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KeyOrder {
    Ape,
    Extension,
}

impl KeyOrder {
    pub fn compare(self, x: &str, y: &str) -> Ordering {
        match self {
            KeyOrder::Ape => ape_key_cmp(x, y),
            KeyOrder::Extension => extension_key_cmp(x, y),
        }
    }
}

/// C#'s `ApeKeyComparer.Lower`: only ASCII A-Z is lowered, so `_` sorts before letters, as APE's GDTs show.
fn lower(c: u16) -> u16 {
    if (u16::from(b'A')..=u16::from(b'Z')).contains(&c) { c + 32 } else { c }
}

fn is_digit(c: u16) -> bool {
    (u16::from(b'0')..=u16::from(b'9')).contains(&c)
}

/// APE's key order: case-insensitive by lowering ASCII, then by UTF-16 unit, the shorter key first on a tie. C#
/// compares `char`s (UTF-16 units), so this does too: lexicographic over the lowered units is exactly that.
pub fn ape_key_cmp(x: &str, y: &str) -> Ordering {
    x.encode_utf16().map(lower).cmp(y.encode_utf16().map(lower))
}

/// A `.gdtx`'s key order: APE's, except that a run of digits compares as a number, so a record list's keys (wtKick1,
/// wtKick2 … wtKick10) sit in row order. weapon-tech keeps them in file order, and APE's order would put wtKick10
/// before wtKick2. The same number spelled with fewer digits (1 before 01) comes first, so the order stays total.
pub fn extension_key_cmp(x: &str, y: &str) -> Ordering {
    let x: Vec<u16> = x.encode_utf16().collect();
    let y: Vec<u16> = y.encode_utf16().collect();
    let (mut i, mut j) = (0, 0);
    while i < x.len() && j < y.len() {
        if is_digit(x[i]) && is_digit(y[j]) {
            let (si, sj) = (i, j);
            while i < x.len() && is_digit(x[i]) {
                i += 1;
            }
            while j < y.len() && is_digit(y[j]) {
                j += 1;
            }
            let a = trim_zeros(&x[si..i]);
            let b = trim_zeros(&y[sj..j]);
            let by_value = a.len().cmp(&b.len()).then_with(|| a.cmp(b));
            if by_value != Ordering::Equal {
                return by_value;
            }
            let by_spelling = (i - si).cmp(&(j - sj));
            if by_spelling != Ordering::Equal {
                return by_spelling;
            }
            continue;
        }
        let (l, r) = (lower(x[i]), lower(y[j]));
        if l != r {
            return l.cmp(&r);
        }
        i += 1;
        j += 1;
    }
    (x.len() - i).cmp(&(y.len() - j))
}

fn trim_zeros(s: &[u16]) -> &[u16] {
    let zeros = s.iter().take_while(|&&c| c == u16::from(b'0')).count();
    &s[zeros..]
}

// ── Case-insensitive values ────────────────────────────────────────────────

/// [`fold_key`]'s key as a 128-bit hash (XXH3), for an index over many names that keeps no copy of them: two names
/// have the same hash exactly when their keys are equal (as far as a 128-bit hash can say, which is what the content
/// stamp already rests on). ASCII names up to 256 bytes are folded on the stack.
pub fn fold_hash(s: &str) -> u128 {
    let bytes = s.as_bytes();
    let mut buffer = [0u8; 256];
    if s.is_ascii() && bytes.len() <= buffer.len() {
        let folded = &mut buffer[..bytes.len()];
        folded.copy_from_slice(bytes);
        folded.make_ascii_uppercase();
        return xxhash_rust::xxh3::xxh3_128(folded);
    }
    xxhash_rust::xxh3::xxh3_128(fold_key(s).as_bytes())
}

/// The key a case-insensitive lookup uses, as C#'s `StringComparer.OrdinalIgnoreCase`: each character upper-cased
/// on its own (a character whose upper case is several characters, like `ß`, stays itself).
pub fn fold_key(s: &str) -> Cow<'_, str> {
    if s.is_ascii() {
        if s.bytes().any(|b| b.is_ascii_lowercase()) {
            return Cow::Owned(s.to_ascii_uppercase());
        }
        return Cow::Borrowed(s);
    }
    Cow::Owned(
        s.chars()
            .map(|c| {
                let mut up = c.to_uppercase();
                match (up.next(), up.next()) {
                    (Some(u), None) => u,
                    _ => c,
                }
            })
            .collect(),
    )
}

/// Whether two names or keys are equal ignoring case, as C#'s `OrdinalIgnoreCase`.
pub fn eq_ignore_case(a: &str, b: &str) -> bool {
    a == b || fold_key(a) == fold_key(b)
}

/// Values by key, case-insensitive and in insertion order, as the C# `Dictionary<string, …>(OrdinalIgnoreCase)` the
/// save uses everywhere: setting a key that is already there keeps its first spelling and replaces the value.
#[derive(Clone, Debug)]
pub struct ValueMap<V> {
    entries: Vec<(String, V)>,
    index: HashMap<String, usize>,
}

impl<V> Default for ValueMap<V> {
    fn default() -> Self {
        ValueMap { entries: Vec::new(), index: HashMap::new() }
    }
}

impl<V> ValueMap<V> {
    pub fn new() -> Self {
        Self::default()
    }

    /// Sets `key`, keeping the spelling it already has here.
    pub fn insert(&mut self, key: impl Into<String>, value: V) {
        let key = key.into();
        let folded = fold_key(&key).into_owned();
        match self.index.get(&folded) {
            Some(&i) => self.entries[i].1 = value,
            None => {
                self.index.insert(folded, self.entries.len());
                self.entries.push((key, value));
            }
        }
    }

    pub fn get(&self, key: &str) -> Option<&V> {
        self.index.get(fold_key(key).as_ref()).map(|&i| &self.entries[i].1)
    }

    pub fn contains_key(&self, key: &str) -> bool {
        self.index.contains_key(fold_key(key).as_ref())
    }

    /// The key as this map spells it.
    pub fn spelling(&self, key: &str) -> Option<&str> {
        self.index.get(fold_key(key).as_ref()).map(|&i| self.entries[i].0.as_str())
    }

    pub fn remove(&mut self, key: &str) -> Option<V> {
        let i = self.index.remove(fold_key(key).as_ref())?;
        let (_, value) = self.entries.remove(i);
        for at in self.index.values_mut() {
            if *at > i {
                *at -= 1;
            }
        }
        Some(value)
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn iter(&self) -> impl Iterator<Item = (&str, &V)> {
        self.entries.iter().map(|(k, v)| (k.as_str(), v))
    }

    pub fn keys(&self) -> impl Iterator<Item = &str> {
        self.entries.iter().map(|(k, _)| k.as_str())
    }
}

impl<K: Into<String>, V> FromIterator<(K, V)> for ValueMap<V> {
    fn from_iter<I: IntoIterator<Item = (K, V)>>(iter: I) -> Self {
        let mut map = ValueMap::new();
        for (k, v) in iter {
            map.insert(k, v);
        }
        map
    }
}

/// Same keys (ignoring case) with the same values (exactly), as C#'s `GdtSplicer.SameValues`.
pub fn same_values(a: &ValueMap<String>, b: &ValueMap<String>) -> bool {
    a.len() == b.len() && a.iter().all(|(k, v)| b.get(k) == Some(v))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sorted(keys: &[&str], order: KeyOrder) -> Vec<String> {
        let mut v: Vec<String> = keys.iter().map(|s| (*s).to_string()).collect();
        v.sort_by(|a, b| order.compare(a, b));
        v
    }

    #[test]
    fn ape_order_lowers_ascii_so_underscore_sorts_before_letters() {
        assert_eq!(
            sorted(&["zzLast", "damage", "_first", "clipSize", "A", "b"], KeyOrder::Ape),
            ["_first", "A", "b", "clipSize", "damage", "zzLast"]
        );
        // Upper-case letters sort as lower case, so `_` (0x5F) comes before them, unlike plain ordinal.
        assert_eq!(ape_key_cmp("_x", "Ax"), Ordering::Less);
    }

    #[test]
    fn ape_order_is_shorter_first_on_a_tie() {
        assert_eq!(ape_key_cmp("abc", "ab"), Ordering::Greater);
        assert_eq!(ape_key_cmp("ab", "AB"), Ordering::Equal);
        assert_eq!(ape_key_cmp("wtKick10", "wtKick2"), Ordering::Less);
    }

    #[test]
    fn extension_order_compares_digit_runs_as_numbers() {
        assert_eq!(extension_key_cmp("wtKick2", "wtKick10"), Ordering::Less);
        // As GdtxGrammarChecks: rows by number, one number spelled twice by fewer digits first.
        assert_eq!(
            sorted(&["wtKick001", "wtKick3", "wtKick01", "wtKick1", "wtKick0"], KeyOrder::Extension),
            ["wtKick0", "wtKick1", "wtKick01", "wtKick001", "wtKick3"]
        );
        assert_eq!(extension_key_cmp("wtKick", "wtKick1"), Ordering::Less);
        assert_eq!(extension_key_cmp("a1b", "A1B"), Ordering::Equal);
    }

    #[test]
    fn value_map_keeps_first_spelling_and_is_case_insensitive() {
        let mut m = ValueMap::new();
        m.insert("Damage", "1".to_string());
        m.insert("damage", "2".to_string());
        m.insert("clip", "3".to_string());
        assert_eq!(m.len(), 2);
        assert_eq!(m.get("DAMAGE").map(String::as_str), Some("2"));
        assert_eq!(m.keys().collect::<Vec<_>>(), ["Damage", "clip"]);
        assert_eq!(m.remove("DaMaGe"), Some("2".to_string()));
        assert_eq!(m.get("clip").map(String::as_str), Some("3"));
        assert!(!m.contains_key("damage"));
    }

    #[test]
    fn fold_matches_ordinal_ignore_case_for_accents() {
        assert!(eq_ignore_case("Benét", "BENÉT"));
        assert!(!eq_ignore_case("a", "b"));
    }

    #[test]
    fn same_values_ignores_key_case_but_not_value_case() {
        let a: ValueMap<String> = [("k", "v".to_string())].into_iter().collect();
        let b: ValueMap<String> = [("K", "v".to_string())].into_iter().collect();
        let c: ValueMap<String> = [("k", "V".to_string())].into_iter().collect();
        assert!(same_values(&a, &b));
        assert!(!same_values(&a, &c));
    }
}
