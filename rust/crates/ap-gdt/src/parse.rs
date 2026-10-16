//! Reading one asset's property body into a case-insensitive, ordered property set (C# `GdtParser.ParseBody` and
//! `ParseProperties`). The byte rules live in `lex`; this layer decodes keys and values with the GDT code page and
//! applies the dictionary semantics of the C# reader: keys compare ignoring case, the first spelling and position
//! of a key are kept, and a later duplicate replaces the value only.
//!
//! Difference from the data layer's whole-file reader (`Apex.Render.Data.Gdt.GdtFile`, AP-DATA-13), which this
//! module deliberately does not copy: there a key without a value reads as an empty value and parsing carries on,
//! stray bytes between pairs are skipped rather than stopping the body, field names are case-sensitive, and nested
//! `{` is junk while the first `}` ends the body. The editor parser (this one) stops at the first thing that isn't
//! a quoted pair.

use std::borrow::Cow;
use std::collections::HashMap;

use crate::encoding::GdtEncoding;
use crate::lex::PropertyReader;

/// The comparison form of a property or asset name: what .NET's `StringComparer.OrdinalIgnoreCase` treats as equal.
/// It upper-cases each character with its simple (one-to-one) mapping; a character whose upper case is several
/// characters (`ß`) is left alone, as .NET leaves it. ASCII takes a fast path.
pub fn fold_key(key: &str) -> Cow<'_, str> {
    if key.is_ascii() {
        if key.bytes().any(|b| b.is_ascii_lowercase()) {
            return Cow::Owned(key.to_ascii_uppercase());
        }
        return Cow::Borrowed(key);
    }
    Cow::Owned(
        key.chars()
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

/// An asset's properties in file order, looked up ignoring case (C# `Dictionary<string, string>` over
/// `OrdinalIgnoreCase`). Setting a key that is already present replaces its value and keeps the first-seen spelling
/// and position, so the last value in the file wins without reordering the asset.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Props {
    entries: Vec<(String, String)>,
    lookup: HashMap<String, usize>,
}

impl Props {
    pub fn new() -> Props {
        Props::default()
    }

    /// Sets `key` to `value`: appends it, or replaces the value of the same key in another case.
    pub fn insert(&mut self, key: &str, value: String) {
        let folded = fold_key(key);
        if let Some(&at) = self.lookup.get(folded.as_ref()) {
            self.entries[at].1 = value;
        } else {
            self.lookup.insert(folded.into_owned(), self.entries.len());
            self.entries.push((key.to_string(), value));
        }
    }

    /// The value of `key`, ignoring case.
    pub fn get(&self, key: &str) -> Option<&str> {
        let at = *self.lookup.get(fold_key(key).as_ref())?;
        Some(self.entries[at].1.as_str())
    }

    /// The first-seen spelling of `key` and its value, ignoring case.
    pub fn get_entry(&self, key: &str) -> Option<(&str, &str)> {
        let at = *self.lookup.get(fold_key(key).as_ref())?;
        let (k, v) = &self.entries[at];
        Some((k.as_str(), v.as_str()))
    }

    pub fn contains_key(&self, key: &str) -> bool {
        self.lookup.contains_key(fold_key(key).as_ref())
    }

    /// Distinct keys (case-insensitively).
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// `(key, value)` in first-seen order, with each key as first spelled.
    pub fn iter(&self) -> impl Iterator<Item = (&str, &str)> {
        self.entries.iter().map(|(k, v)| (k.as_str(), v.as_str()))
    }
}

/// Parses a body slice (the content between an asset's braces) into properties. It stops at the first token that
/// isn't a quoted pair, including a key with no value, and keeps what it had (AP-DATA-09).
pub fn parse_body(body: &[u8], enc: GdtEncoding) -> Props {
    let mut props = Props::new();
    for (key, value) in PropertyReader::new(body) {
        props.insert(&enc.decode(key), enc.decode(value).into_owned());
    }
    props
}

/// Parses the `length`-byte body at `offset` out of a whole-file buffer (C# `ParseProperties(buffer, offset,
/// length)`), as the indexer's ranges describe it. A slice that falls outside the buffer, because the file changed
/// since it was indexed, gives no properties rather than an error; one that runs past the end is cut at it
/// (AP-DATA-10).
pub fn parse_at(file: &[u8], offset: usize, length: usize, enc: GdtEncoding) -> Props {
    if length == 0 || offset >= file.len() {
        return Props::new();
    }
    let end = offset.saturating_add(length).min(file.len());
    parse_body(&file[offset..end], enc)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(body: &[u8]) -> Props {
        parse_body(body, GdtEncoding::western())
    }

    fn pairs(p: &Props) -> Vec<(&str, &str)> {
        p.iter().collect()
    }

    #[test]
    fn ap_data_09_duplicate_key_last_wins_in_first_position() {
        let p = parse(b"\"Name\" \"a\" \"other\" \"x\" \"NAME\" \"b\"");
        assert_eq!(pairs(&p), vec![("Name", "b"), ("other", "x")]);
        assert_eq!(p.len(), 2);
    }

    #[test]
    fn ap_data_09_keys_are_looked_up_ignoring_case() {
        let p = parse(b"\"minDamage\" \"10\"");
        assert_eq!(p.get("MINDAMAGE"), Some("10"));
        assert_eq!(p.get("mindamage"), Some("10"));
        assert_eq!(p.get_entry("mindamage"), Some(("minDamage", "10")));
        assert!(p.contains_key("MinDamage"));
        assert_eq!(p.get("maxDamage"), None);
    }

    #[test]
    fn ap_data_09_backslashes_are_literal() {
        let p = parse(br#""path" "model_export\a\\b.xmodel_bin""#);
        assert_eq!(p.get("path"), Some(r"model_export\a\\b.xmodel_bin"));
    }

    #[test]
    fn ap_data_09_crlf_written_as_text_stays_text() {
        let p = parse(br#""skinOverride" "a\r\nb""#);
        assert_eq!(p.get("skinOverride"), Some(r"a\r\nb"));
    }

    #[test]
    fn ap_data_09_a_real_line_break_inside_a_value_is_kept() {
        let p = parse(b"\"k\" \"a\r\nb\"");
        assert_eq!(p.get("k"), Some("a\r\nb"));
    }

    #[test]
    fn ap_data_09_comments_between_tokens_are_skipped() {
        let p = parse(b"// head\r\n\"a\" // why\r\n\"1\"\r\n// tail\r\n\"b\" \"2\"");
        assert_eq!(pairs(&p), vec![("a", "1"), ("b", "2")]);
    }

    #[test]
    fn ap_data_09_slashes_inside_a_value_are_not_a_comment() {
        let p = parse(b"\"url\" \"http://x//y\" \"b\" \"2\"");
        assert_eq!(pairs(&p), vec![("url", "http://x//y"), ("b", "2")]);
    }

    #[test]
    fn ap_data_09_a_key_without_a_value_stops_and_keeps_earlier_pairs() {
        let p = parse(b"\"a\" \"1\" \"b\" }");
        assert_eq!(pairs(&p), vec![("a", "1")]);
        // `"b"` takes `"c"` as its value, leaving `"3"` as a key with no value.
        let p = parse(b"\"a\" \"1\" \"b\"   \"c\" \"3\"");
        assert_eq!(pairs(&p), vec![("a", "1"), ("b", "c")]);
    }

    #[test]
    fn ap_data_09_a_stray_token_stops_the_body() {
        let p = parse(b"\"a\" \"1\" junk \"b\" \"2\"");
        assert_eq!(pairs(&p), vec![("a", "1")]);
    }

    #[test]
    fn ap_data_09_an_unclosed_value_runs_to_the_end() {
        let p = parse(b"\"a\" \"1\" \"b\" \"never closed\r\n}");
        assert_eq!(pairs(&p), vec![("a", "1"), ("b", "never closed\r\n}")]);
    }

    #[test]
    fn ap_data_09_an_unclosed_key_has_no_value() {
        let p = parse(b"\"a\" \"1\" \"b");
        assert_eq!(pairs(&p), vec![("a", "1")]);
    }

    #[test]
    fn ap_data_09_control_bytes_count_as_whitespace() {
        let p = parse(b"\x01\t\"a\"\x00\x1f\"1\"\x02");
        assert_eq!(pairs(&p), vec![("a", "1")]);
    }

    #[test]
    fn ap_data_09_an_empty_value_is_kept() {
        let p = parse(b"\"a\" \"\" \"b\" \"2\"");
        assert_eq!(pairs(&p), vec![("a", ""), ("b", "2")]);
    }

    #[test]
    fn an_empty_or_blank_body_has_no_properties() {
        assert!(parse(b"").is_empty());
        assert!(parse(b" \r\n\t ").is_empty());
        assert!(parse(b"// only a comment").is_empty());
    }

    #[test]
    fn ap_data_11_values_decode_in_the_code_page() {
        let p = parse(b"\"displayName\" \"Caf\xE9\"");
        assert_eq!(p.get("displayName"), Some("Caf\u{e9}"));
    }

    #[test]
    fn non_ascii_keys_fold_with_the_simple_upper_case_mapping() {
        let p = parse(b"\"caf\xE9\" \"1\" \"CAF\xC9\" \"2\"");
        assert_eq!(p.len(), 1);
        assert_eq!(p.get("CAF\u{c9}"), Some("2"));
        // `ß` has no one-character upper case, so it only matches itself.
        assert_eq!(fold_key("stra\u{df}e"), "STRA\u{df}E");
    }

    #[test]
    fn ap_data_10_a_slice_outside_the_buffer_gives_nothing() {
        let file = b"{ \"a\" \"1\" }";
        let enc = GdtEncoding::western();
        assert!(parse_at(file, 0, 0, enc).is_empty());
        assert!(parse_at(file, file.len(), 5, enc).is_empty());
        assert!(parse_at(file, 999, 5, enc).is_empty());
    }

    #[test]
    fn ap_data_10_a_slice_running_past_the_end_is_cut() {
        let file = b"{ \"a\" \"1\" \"b\" \"2\" }";
        let enc = GdtEncoding::western();
        let p = parse_at(file, 1, 1000, enc);
        assert_eq!(p.get("b"), Some("2"));
        let p = parse_at(file, 1, 8, enc);
        assert_eq!(pairs(&p), vec![("a", "1")]);
        assert_eq!(parse_at(file, 1, usize::MAX, enc).len(), 2);
    }
}
