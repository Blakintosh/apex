//! Text rules shared by the interpreter, the hosts and the schema: titles as labels, keys as labels, and the string
//! operations a script sees. C# strings are UTF-16, so lengths and positions a script can observe (`Length`,
//! `Find`, `Left`) count UTF-16 units here too; deffiles are ASCII in practice, and that path is a plain slice.

use crate::ci::{lower_char, upper_char};

/// `GdfRuntime.CleanTitle`: a deffile title as a label. APE's layout padding, `<markup>` and trailing colons go
/// ("Script Type:" → "Script Type", "Turn Rate <small>(degrees / sec)</small>" → "Turn Rate (degrees / sec)",
/// " Gibbable Character" → "Gibbable Character"). Runs of white space become one space. `None` when nothing is
/// left (a " " title), so the caller falls back to the key.
pub fn clean_title(raw: Option<&str>) -> Option<String> {
    let raw = raw?;
    if raw.is_empty() {
        return None;
    }
    let text = if raw.contains('<') { strip_markup(raw) } else { raw.to_owned() };
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        if c.is_whitespace() {
            if !out.is_empty() && !out.ends_with(' ') {
                out.push(' ');
            }
        } else {
            out.push(c);
        }
    }
    let clean = out.trim().trim_end_matches(':').trim_end();
    if clean.is_empty() { None } else { Some(clean.to_owned()) }
}

/// Removes every `<...>` (regex `<[^>]*>`): a `<` with no closing `>` stays.
fn strip_markup(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(open) = rest.find('<') {
        match rest[open..].find('>') {
            Some(close) => {
                out.push_str(&rest[..open]);
                rest = &rest[open + close + 1..];
            }
            None => break,
        }
    }
    out.push_str(rest);
    out
}

/// `SchemaMapper.Humanize`: a key as a label when the deffile gives no title. The first character is upper-cased; a
/// space goes before an upper-case letter or digit that follows a non-space character, unless an upper-case letter
/// precedes it (a digit after a letter still gets one); `_` becomes a space. So `fireTime` → "Fire Time",
/// `cg00_x` → "Cg 0 0 x" (every digit after a lower-case letter or digit gets its own space, as in the C#).
pub fn humanize(key: &str) -> String {
    let chars: Vec<char> = key.chars().collect();
    let mut out = String::with_capacity(key.len() + 8);
    for (i, &c) in chars.iter().enumerate() {
        if i == 0 {
            out.push(upper_char(c));
            continue;
        }
        let prev = chars[i - 1];
        let c_upper = is_upper(c);
        let c_digit = is_digit(c);
        if (c_upper || c_digit) && !prev.is_whitespace() && (!is_upper(prev) || (c_digit && !is_digit(prev))) {
            out.push(' ');
        } else if c == '_' {
            out.push(' ');
            continue;
        }
        out.push(c);
    }
    out
}

/// `char.IsUpper`: an upper-case letter.
fn is_upper(c: char) -> bool {
    c.is_uppercase()
}

/// `char.IsDigit`, for the ASCII digits deffile keys use (other scripts' decimal digits are not told apart).
fn is_digit(c: char) -> bool {
    c.is_ascii_digit()
}

/// A string's length in UTF-16 units (C# `string.Length`).
pub fn utf16_len(s: &str) -> usize {
    if s.is_ascii() { s.len() } else { s.encode_utf16().count() }
}

/// The first `n` UTF-16 units of `s` (`Substring(0, n)`, `n` already clamped to the length).
pub fn utf16_left(s: &str, n: usize) -> String {
    if s.is_ascii() {
        return s[..n.min(s.len())].to_owned();
    }
    let units: Vec<u16> = s.encode_utf16().collect();
    String::from_utf16_lossy(&units[..n.min(units.len())])
}

/// `s` from UTF-16 unit `start` on (`Substring(start)`, `start` within the length).
pub fn utf16_from(s: &str, start: usize) -> String {
    if s.is_ascii() {
        return s[start.min(s.len())..].to_owned();
    }
    let units: Vec<u16> = s.encode_utf16().collect();
    String::from_utf16_lossy(&units[start.min(units.len())..])
}

/// `s.IndexOf(needle, start, StringComparison.Ordinal)` in UTF-16 units; `start` within the length. An empty
/// needle is found at `start`.
pub fn utf16_find(s: &str, needle: &str, start: usize) -> i64 {
    if s.is_ascii() && needle.is_ascii() {
        return s[start..].find(needle).map_or(-1, |i| (start + i) as i64);
    }
    let hay: Vec<u16> = s.encode_utf16().collect();
    let pin: Vec<u16> = needle.encode_utf16().collect();
    if pin.is_empty() {
        return start as i64;
    }
    if pin.len() > hay.len() {
        return -1;
    }
    (start..=hay.len() - pin.len()).find(|&i| hay[i..i + pin.len()] == pin[..]).map_or(-1, |i| i as i64)
}

/// `ToUpperInvariant`, one character at a time.
pub fn to_upper(s: &str) -> String {
    if s.is_ascii() { s.to_ascii_uppercase() } else { s.chars().map(upper_char).collect() }
}

/// `ToLowerInvariant`, one character at a time.
pub fn to_lower(s: &str) -> String {
    if s.is_ascii() { s.to_ascii_lowercase() } else { s.chars().map(lower_char).collect() }
}

/// Decodes a deffile as `File.ReadAllText` does: a UTF-8, UTF-16 or UTF-32 byte-order mark picks the encoding
/// (and is dropped); otherwise UTF-8, invalid bytes becoming U+FFFD.
pub fn decode_text(bytes: &[u8]) -> String {
    let utf16 = |rest: &[u8], le: bool| {
        let units: Vec<u16> = rest
            .chunks(2)
            .map(|p| match (p, le) {
                ([a, b], true) => u16::from_le_bytes([*a, *b]),
                ([a, b], false) => u16::from_be_bytes([*a, *b]),
                _ => 0xFFFD,
            })
            .collect();
        String::from_utf16_lossy(&units)
    };
    let utf32 = |rest: &[u8], le: bool| {
        rest.chunks(4)
            .map(|p| match p {
                [a, b, c, d] => {
                    let v =
                        if le { u32::from_le_bytes([*a, *b, *c, *d]) } else { u32::from_be_bytes([*a, *b, *c, *d]) };
                    char::from_u32(v).unwrap_or('\u{FFFD}')
                }
                _ => '\u{FFFD}',
            })
            .collect::<String>()
    };
    match bytes {
        [0xEF, 0xBB, 0xBF, rest @ ..] => String::from_utf8_lossy(rest).into_owned(),
        [0xFF, 0xFE, 0x00, 0x00, rest @ ..] => utf32(rest, true),
        [0x00, 0x00, 0xFE, 0xFF, rest @ ..] => utf32(rest, false),
        [0xFF, 0xFE, rest @ ..] => utf16(rest, true),
        [0xFE, 0xFF, rest @ ..] => utf16(rest, false),
        _ => String::from_utf8_lossy(bytes).into_owned(),
    }
}

/// Splits text into lines as `File.ReadLines` does: at CRLF, LF or CR, with no empty line after a final break.
pub fn lines(text: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let bytes = text.as_bytes();
    let mut start = 0;
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'\r' => {
                out.push(&text[start..i]);
                i += if bytes.get(i + 1) == Some(&b'\n') { 2 } else { 1 };
                start = i;
            }
            b'\n' => {
                out.push(&text[start..i]);
                i += 1;
                start = i;
            }
            _ => i += 1,
        }
    }
    if start < bytes.len() {
        out.push(&text[start..]);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clean_title_drops_markup_padding_and_colons() {
        // Apex.Shots EditorReviewChecks E2.
        assert_eq!(
            clean_title(Some("Turn Rate <small>(degrees / sec)</small>")).as_deref(),
            Some("Turn Rate (degrees / sec)")
        );
        assert_eq!(clean_title(Some("Script Type:")).as_deref(), Some("Script Type"));
        assert_eq!(clean_title(Some(" ")), None);
        assert_eq!(clean_title(Some("")), None);
        assert_eq!(clean_title(None), None);
        assert_eq!(clean_title(Some(" Gibbable  \t Character")).as_deref(), Some("Gibbable Character"));
        assert_eq!(clean_title(Some("Edit: :")).as_deref(), Some("Edit:"));
        assert_eq!(clean_title(Some("a <b")).as_deref(), Some("a <b"));
    }

    #[test]
    fn humanize_keys() {
        assert_eq!(humanize("fireTime"), "Fire Time");
        assert_eq!(humanize("cg00_x"), "Cg 0 0 x");
        assert_eq!(humanize("LODBiasPercent"), "LODBias Percent");
        assert_eq!(humanize("lod4File"), "Lod 4 File");
        assert_eq!(humanize("a_b"), "A b");
        assert_eq!(humanize(""), "");
    }

    #[test]
    fn utf16_positions() {
        assert_eq!(utf16_len("a😀b"), 4);
        assert_eq!(utf16_find("a😀b", "b", 0), 3);
        assert_eq!(utf16_find("abc", "", 2), 2);
        assert_eq!(utf16_find("abc", "z", 0), -1);
        assert_eq!(utf16_left("hello", 2), "he");
        assert_eq!(utf16_from("hello", 3), "lo");
    }

    #[test]
    fn decode_and_split() {
        assert_eq!(decode_text(b"\xEF\xBB\xBFab"), "ab");
        assert_eq!(decode_text(&[0xFF, 0xFE, b'h', 0, b'i', 0]), "hi");
        assert_eq!(decode_text(b"a\xFFb"), "a\u{FFFD}b");
        assert_eq!(lines("a\r\nb\rc\n\nd\n"), ["a", "b", "c", "", "d"]);
    }
}
