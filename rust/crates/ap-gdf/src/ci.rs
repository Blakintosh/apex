//! Case-insensitive keys the way .NET's `StringComparer.OrdinalIgnoreCase` compares them: each character mapped to
//! its simple upper case, then compared by code point. Deffile keys, GDT keys and type names are all looked up this
//! way in the C#, so the port keeps one map type for them.

use std::cmp::Ordering;
use std::collections::HashMap;

/// A character's simple (one-to-one) upper case, as .NET's invariant `ToUpperInvariant` maps a `char`. A character
/// whose upper case is several characters (`ß` → `SS`) stays itself.
pub fn upper_char(c: char) -> char {
    if c.is_ascii() {
        return c.to_ascii_uppercase();
    }
    // .NET's ordinal casing keeps dotless ı and long ſ as they are: they're the only non-ASCII letters whose simple
    // upper case is an ASCII letter, and OrdinalIgnoreCase never folds non-ASCII onto ASCII.
    if matches!(c, '\u{131}' | '\u{17F}') {
        return c;
    }
    let mut up = c.to_uppercase();
    match (up.next(), up.next()) {
        (Some(u), None) => u,
        _ => c,
    }
}

/// A character's simple lower case (`ToLowerInvariant` on one `char`).
pub fn lower_char(c: char) -> char {
    if c.is_ascii() {
        return c.to_ascii_lowercase();
    }
    let mut low = c.to_lowercase();
    match (low.next(), low.next()) {
        (Some(l), None) => l,
        _ => c,
    }
}

/// The key `s` folds to: two strings fold to the same key exactly when OrdinalIgnoreCase calls them equal.
pub fn fold(s: &str) -> String {
    if s.is_ascii() { s.to_ascii_uppercase() } else { s.chars().map(upper_char).collect() }
}

/// OrdinalIgnoreCase equality.
pub fn eq_ignore_case(a: &str, b: &str) -> bool {
    if a.is_ascii() && b.is_ascii() {
        return a.eq_ignore_ascii_case(b);
    }
    a.chars().map(upper_char).eq(b.chars().map(upper_char))
}

/// OrdinalIgnoreCase ordering (LINQ `ThenBy(..., StringComparer.OrdinalIgnoreCase)`).
pub fn cmp_ignore_case(a: &str, b: &str) -> Ordering {
    a.chars().map(upper_char).cmp(b.chars().map(upper_char))
}

/// Natural order ignoring case, for lists people read (issue #1): runs of digits compare as numbers, so `a2` comes
/// before `a10`, and everything else as [`cmp_ignore_case`]. Equal numbers with different zero padding fall back to
/// the shorter run first. Names equal ignoring case are equal, so a stable sort keeps them in the order it was given
/// (a search's hit order).
pub fn cmp_natural_ignore_case(a: &str, b: &str) -> Ordering {
    let (mut x, mut y) = (a.chars().peekable(), b.chars().peekable());
    loop {
        match (x.peek().copied(), y.peek().copied()) {
            (None, None) => return Ordering::Equal,
            (None, Some(_)) => return Ordering::Less,
            (Some(_), None) => return Ordering::Greater,
            (Some(c), Some(d)) if c.is_ascii_digit() && d.is_ascii_digit() => {
                let take = |it: &mut std::iter::Peekable<std::str::Chars<'_>>| {
                    let mut run = String::new();
                    while let Some(ch) = it.peek().copied().filter(char::is_ascii_digit) {
                        run.push(ch);
                        it.next();
                    }
                    run
                };
                let (m, n) = (take(&mut x), take(&mut y));
                let (mt, nt) = (m.trim_start_matches('0'), n.trim_start_matches('0'));
                let by_value = mt.len().cmp(&nt.len()).then_with(|| mt.cmp(nt)).then_with(|| m.len().cmp(&n.len()));
                if by_value != Ordering::Equal {
                    return by_value;
                }
            }
            (Some(c), Some(d)) => {
                let by_char = upper_char(c).cmp(&upper_char(d));
                if by_char != Ordering::Equal {
                    return by_char;
                }
                x.next();
                y.next();
            }
        }
    }
}

/// A map keyed case-insensitively that remembers each key as first written and enumerates in insertion order, as a
/// .NET `Dictionary` with an OrdinalIgnoreCase comparer does when nothing is removed.
#[derive(Debug, Clone)]
pub struct CiMap<V> {
    entries: Vec<(String, V)>,
    index: HashMap<String, usize>,
}

/// A case-insensitive set (`HashSet<string>(StringComparer.OrdinalIgnoreCase)`).
pub type CiSet = CiMap<()>;

impl<V> Default for CiMap<V> {
    fn default() -> Self {
        CiMap { entries: Vec::new(), index: HashMap::new() }
    }
}

impl<V> CiMap<V> {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn contains(&self, key: &str) -> bool {
        self.index.contains_key(&fold(key))
    }

    pub fn get(&self, key: &str) -> Option<&V> {
        self.index.get(&fold(key)).map(|&i| &self.entries[i].1)
    }

    pub fn get_mut(&mut self, key: &str) -> Option<&mut V> {
        match self.index.get(&fold(key)) {
            Some(&i) => Some(&mut self.entries[i].1),
            None => None,
        }
    }

    /// The key as it was first written, if present.
    pub fn key_of(&self, key: &str) -> Option<&str> {
        self.index.get(&fold(key)).map(|&i| self.entries[i].0.as_str())
    }

    /// `dict[key] = value`: replaces the value, keeping the key's first spelling.
    pub fn insert(&mut self, key: &str, value: V) {
        let folded = fold(key);
        match self.index.get(&folded) {
            Some(&i) => self.entries[i].1 = value,
            None => {
                self.index.insert(folded, self.entries.len());
                self.entries.push((key.to_owned(), value));
            }
        }
    }

    /// `TryAdd`: adds only when the key is new. True when it was added.
    pub fn try_add(&mut self, key: &str, value: V) -> bool {
        let folded = fold(key);
        if self.index.contains_key(&folded) {
            return false;
        }
        self.index.insert(folded, self.entries.len());
        self.entries.push((key.to_owned(), value));
        true
    }

    /// Removes a key, returning its value.
    pub fn remove(&mut self, key: &str) -> Option<V> {
        let i = self.index.remove(&fold(key))?;
        let (_, value) = self.entries.remove(i);
        for slot in self.index.values_mut() {
            if *slot > i {
                *slot -= 1;
            }
        }
        Some(value)
    }

    pub fn clear(&mut self) {
        self.entries.clear();
        self.index.clear();
    }

    /// Entries in insertion order, each key as first written.
    pub fn iter(&self) -> impl Iterator<Item = (&str, &V)> {
        self.entries.iter().map(|(k, v)| (k.as_str(), v))
    }

    pub fn keys(&self) -> impl Iterator<Item = &str> {
        self.entries.iter().map(|(k, _)| k.as_str())
    }

    pub fn values(&self) -> impl Iterator<Item = &V> {
        self.entries.iter().map(|(_, v)| v)
    }
}

impl CiSet {
    /// `HashSet.Add`: true when the key was new.
    pub fn add(&mut self, key: &str) -> bool {
        self.try_add(key, ())
    }
}

impl<K: AsRef<str>, V> FromIterator<(K, V)> for CiMap<V> {
    /// Later duplicates replace earlier values (indexer semantics).
    fn from_iter<I: IntoIterator<Item = (K, V)>>(iter: I) -> Self {
        let mut map = CiMap::new();
        for (k, v) in iter {
            map.insert(k.as_ref(), v);
        }
        map
    }
}

impl<V: PartialEq> PartialEq for CiMap<V> {
    /// Same keys (case-insensitively) with equal values, in any order.
    fn eq(&self, other: &Self) -> bool {
        self.len() == other.len() && self.iter().all(|(k, v)| other.get(k) == Some(v))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_compare_ignoring_case_and_keep_first_spelling() {
        let mut m = CiMap::new();
        m.insert("gunModel", 1);
        m.insert("GUNMODEL", 2);
        assert_eq!(m.len(), 1);
        assert_eq!(m.get("gunmodel"), Some(&2));
        assert_eq!(m.key_of("GunModel"), Some("gunModel"));
        assert!(!m.try_add("GUNmodel", 3));
        assert!(m.try_add("worldModel", 4));
        assert_eq!(m.keys().collect::<Vec<_>>(), ["gunModel", "worldModel"]);
        assert_eq!(m.remove("GUNMODEL"), Some(2));
        assert_eq!(m.get("worldmodel"), Some(&4));
    }

    #[test]
    fn simple_case_mapping_keeps_multi_char_uppercases_as_they_are() {
        assert_eq!(upper_char('ß'), 'ß');
        assert_eq!(upper_char('é'), 'É');
        assert!(eq_ignore_case("Straße", "STRAßE"));
        assert_eq!(cmp_ignore_case("abc", "ABD"), Ordering::Less);
    }
}

#[cfg(test)]
mod fix_tests {
    use super::*;

    #[test]
    fn ap_gdf_fix_dotless_i_and_long_s_are_not_ascii_letters() {
        assert!(!eq_ignore_case("\u{131}d", "id"));
        assert!(!eq_ignore_case("\u{17F}tep", "step"));
        assert!(eq_ignore_case("\u{E9}t\u{E9}", "\u{C9}T\u{C9}"));
        assert_ne!(fold("\u{131}"), fold("i"));
    }
}

#[cfg(test)]
mod natural_tests {
    use super::*;

    #[test]
    fn issue_1_numbers_sort_by_value_and_letters_ignore_case() {
        let mut names = vec!["wpn_10", "WPN_2", "wpn_1", "ar_an94", "Ar_AK47", "wpn_02", "zm_a"];
        names.sort_by(|a, b| cmp_natural_ignore_case(a, b));
        assert_eq!(names, ["Ar_AK47", "ar_an94", "wpn_1", "WPN_2", "wpn_02", "wpn_10", "zm_a"]);
        assert_eq!(cmp_natural_ignore_case("abc", "ABC"), Ordering::Equal, "case alone doesn't order: a stable sort keeps hit order");
        assert_eq!(cmp_natural_ignore_case("a", "a1"), Ordering::Less);
    }
}
