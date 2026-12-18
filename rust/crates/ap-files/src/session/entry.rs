//! One record of the session journal, and the JSON it is written as (C# `JournalEntry`, `JournalChange`,
//! `JournalTab`).
//!
//! Apex 0.4.4 writes these with `System.Text.Json` and the default encoder, and a journal it leaves behind must
//! restore in this port (and the other way round), so the JSON is the C# shape to the byte: properties in
//! declaration order, nulls left out, every non-ASCII character and every HTML-sensitive one (`<` `>` `&` `'` `+`
//! and the backtick) as an upper-case `\uXXXX` escape, and a quote as `"`. Reading accepts any valid JSON
//! with those property names, escaped or not.

use std::io;

use serde::de::{MapAccess, Visitor};
use serde::ser::SerializeMap;
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use serde_json::ser::{CharEscape, Formatter};

/// `head`: format version and environment.
pub const OP_HEAD: &str = "head";
/// `gdt`: a new GDT.
pub const OP_GDT: &str = "gdt";
/// `add`: a new or duplicated asset with all its values.
pub const OP_ADD: &str = "add";
/// `ren`: a rename.
pub const OP_REN: &str = "ren";
/// `del`: a delete.
pub const OP_DEL: &str = "del";
/// `mov`: moved from GDT `gdt` to `to`.
pub const OP_MOV: &str = "mov";
/// `flat`: Underive.
pub const OP_FLAT: &str = "flat";
/// `set`: an asset's changed values.
pub const OP_SET: &str = "set";
/// `xset`: an asset's changed extension values.
pub const OP_XSET: &str = "xset";
/// `tabs`: the open tabs.
pub const OP_TABS: &str = "tabs";
/// `cls`: Change weapon class.
pub const OP_CLS: &str = "cls";
/// `bye`: Apex closed normally.
pub const OP_BYE: &str = "bye";

/// A string-keyed map that keeps its keys in the order they were added, which is what `System.Text.Json` writes a
/// `Dictionary<string, T>` in. Keys compare exactly (the C# reader's dictionary is ordinal); a repeated key keeps
/// its first place and takes the last value, as the C# indexer does.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OrderedMap<V>(Vec<(String, V)>);

impl<V> Default for OrderedMap<V> {
    fn default() -> Self {
        Self(Vec::new())
    }
}

impl<V> OrderedMap<V> {
    /// An empty map.
    pub fn new() -> Self {
        Self::default()
    }

    /// Sets `key`, keeping its place if it is already there.
    pub fn insert(&mut self, key: impl Into<String>, value: V) {
        let key = key.into();
        match self.0.iter_mut().find(|(k, _)| *k == key) {
            Some(slot) => slot.1 = value,
            None => self.0.push((key, value)),
        }
    }

    /// The value for `key`.
    pub fn get(&self, key: &str) -> Option<&V> {
        self.0.iter().find(|(k, _)| k == key).map(|(_, v)| v)
    }

    /// The entries in order.
    pub fn iter(&self) -> impl Iterator<Item = (&str, &V)> {
        self.0.iter().map(|(k, v)| (k.as_str(), v))
    }

    /// How many keys.
    pub fn len(&self) -> usize {
        self.0.len()
    }

    /// True when there are none.
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

impl<K: Into<String>, W: Into<V>, V> FromIterator<(K, W)> for OrderedMap<V> {
    fn from_iter<I: IntoIterator<Item = (K, W)>>(iter: I) -> Self {
        let mut map = Self::new();
        for (k, v) in iter {
            map.insert(k, v.into());
        }
        map
    }
}

impl<V: Serialize> Serialize for OrderedMap<V> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut map = serializer.serialize_map(Some(self.0.len()))?;
        for (k, v) in &self.0 {
            map.serialize_entry(k, v)?;
        }
        map.end()
    }
}

impl<'de, V: Deserialize<'de>> Deserialize<'de> for OrderedMap<V> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct MapVisitor<V>(std::marker::PhantomData<V>);

        impl<'de, V: Deserialize<'de>> Visitor<'de> for MapVisitor<V> {
            type Value = OrderedMap<V>;

            fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str("an object")
            }

            fn visit_map<A: MapAccess<'de>>(self, mut access: A) -> Result<Self::Value, A::Error> {
                let mut map = OrderedMap::new();
                while let Some((k, v)) = access.next_entry::<String, V>()? {
                    map.insert(k, v);
                }
                Ok(map)
            }
        }

        deserializer.deserialize_map(MapVisitor(std::marker::PhantomData))
    }
}

/// One changed key of a `set` or `xset`: its baseline and current value, `None` meaning the key is absent.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct JournalChange {
    /// The key.
    #[serde(rename = "k", default)]
    pub key: String,
    /// The baseline value.
    #[serde(rename = "o", default, skip_serializing_if = "Option::is_none")]
    pub old: Option<String>,
    /// The current value.
    #[serde(rename = "n", default, skip_serializing_if = "Option::is_none")]
    pub new: Option<String>,
}

/// One open tab of a `tabs` record.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct JournalTab {
    /// The asset's GDT.
    #[serde(default)]
    pub gdt: String,
    /// The asset's name.
    #[serde(default)]
    pub name: String,
    /// Whether the tab was a preview tab. Always written, as C# writes it.
    #[serde(default)]
    pub preview: bool,
}

/// One record in the session journal. Structural operations (`gdt`, `add`, `ren`, `del`) replay in order; a `set` is
/// an asset's whole difference from its baseline at the time it was written, so the newest one per asset wins.
/// Assets are named by GDT and asset name as they were when the record was written.
///
/// The field order is the C# declaration order, which is the order the JSON is written in.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct JournalEntry {
    /// The operation: one of the `OP_*` constants. Kept as text so an op this port doesn't know survives a round
    /// trip, as in C#.
    #[serde(default)]
    pub op: String,
    /// The GDT the record is about (`mov`: the one it left).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gdt: Option<String>,
    /// The asset's name (`cls`: the family root).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// `ren`: the new name. `mov`: the GDT it moved to.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub to: Option<String>,
    /// `add`: the asset's type. `xset`: the extension id. `cls`: the new class.
    #[serde(rename = "type", default, skip_serializing_if = "Option::is_none")]
    pub type_: Option<String>,
    /// `add`: the derivation parent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent: Option<String>,
    /// `add`: the asset it was duplicated from. `cls`: the class it had.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from: Option<String>,
    /// `add`, `flat`: every value the asset started with.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub props: Option<OrderedMap<String>>,
    /// `add`, `mov`: extension values it started with or took along, by extension id.
    #[serde(rename = "xprops", default, skip_serializing_if = "Option::is_none")]
    pub extension_props: Option<OrderedMap<OrderedMap<String>>>,
    /// `set`, `xset`: each changed key with its baseline and current value.
    #[serde(rename = "ch", default, skip_serializing_if = "Option::is_none")]
    pub changes: Option<Vec<JournalChange>>,
    /// `cls`: keys the new class has no field for were kept.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub keep: Option<bool>,
    /// `tabs`: the open tabs.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tabs: Option<Vec<JournalTab>>,
    /// `tabs`: the active tab's index.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active: Option<i32>,
    /// `head`: the format version.
    #[serde(rename = "v", default, skip_serializing_if = "Option::is_none")]
    pub version: Option<i32>,
    /// `head`: which install (or the mock data) the session belongs to.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub env: Option<String>,
}

impl JournalEntry {
    /// A record of `op` with nothing else set.
    pub fn new(op: impl Into<String>) -> Self {
        Self { op: op.into(), ..Self::default() }
    }

    /// The `head` record that opens a fresh journal: the format version and the session key.
    pub fn head(env: impl Into<String>) -> Self {
        Self { version: Some(super::FORMAT_VERSION), env: Some(env.into()), ..Self::new(OP_HEAD) }
    }

    /// The `bye` record a clean close ends the journal with.
    pub fn bye() -> Self {
        Self::new(OP_BYE)
    }

    /// The JSON bytes, exactly as `System.Text.Json` writes them (see the module docs).
    pub fn to_utf8(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(128);
        let mut ser = serde_json::Serializer::with_formatter(&mut out, CsFormatter);
        // A derived Serialize over strings and numbers into a Vec cannot fail.
        if self.serialize(&mut ser).is_err() {
            out.clear();
        }
        out
    }

    /// Reads a record from JSON. Fails on anything that isn't a JSON object of the right shapes (C#'s
    /// `JsonException`, or a `null`).
    pub fn from_utf8(utf8: &[u8]) -> Result<Self, serde_json::Error> {
        serde_json::from_slice(utf8)
    }
}

/// serde_json's formatter, taught the default `System.Text.Json` escaping.
struct CsFormatter;

impl Formatter for CsFormatter {
    fn write_string_fragment<W: ?Sized + io::Write>(&mut self, w: &mut W, fragment: &str) -> io::Result<()> {
        let mut run_start = 0;
        for (i, c) in fragment.char_indices() {
            let plain = (' '..='~').contains(&c) && !matches!(c, '<' | '>' | '&' | '\'' | '+' | '`');
            if plain {
                continue;
            }
            w.write_all(&fragment.as_bytes()[run_start..i])?;
            let mut units = [0u16; 2];
            for unit in c.encode_utf16(&mut units) {
                write!(w, "\\u{unit:04X}")?;
            }
            run_start = i + c.len_utf8();
        }
        w.write_all(&fragment.as_bytes()[run_start..])
    }

    fn write_char_escape<W: ?Sized + io::Write>(&mut self, w: &mut W, escape: CharEscape) -> io::Result<()> {
        match escape {
            CharEscape::Quote => w.write_all(b"\\u0022"),
            CharEscape::ReverseSolidus => w.write_all(b"\\\\"),
            CharEscape::Solidus => w.write_all(b"/"),
            CharEscape::Backspace => w.write_all(b"\\b"),
            CharEscape::FormFeed => w.write_all(b"\\f"),
            CharEscape::LineFeed => w.write_all(b"\\n"),
            CharEscape::CarriageReturn => w.write_all(b"\\r"),
            CharEscape::Tab => w.write_all(b"\\t"),
            CharEscape::AsciiControl(b) => write!(w, "\\u{b:04X}"),
        }
    }
}
