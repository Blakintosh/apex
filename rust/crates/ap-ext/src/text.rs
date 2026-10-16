//! Manifest text as Apex shows it, and the names a manifest may use (C# `ExtensionLoader.Displayable`, `Listed`,
//! `IdPattern`, `KeyPattern`).
//!
//! Fixed from 0.4.4: the id and key patterns were .NET regexes ending in `$`, which also matches before a final line
//! break, so `"id": "weapon-tech\n"` or a key `"wtA\n"` passed and the break was then written into the `.gdtx` (a key
//! with a line break in it is a broken file). Here a name is the characters the pattern lists and nothing else
//! (`ap_ext_fix_names_with_a_trailing_line_break`).

/// Whether `c` is left out of displayed text: a control character (a line break only where `lines` doesn't allow one)
/// or a format character (the bidi overrides and isolates, zero-width spaces and joiners, the BOM), which can make text
/// read as something it isn't.
pub fn hidden(c: char, lines: bool) -> bool {
    if c.is_control() {
        return !(lines && c == '\n');
    }
    is_format(c)
}

/// Unicode's Cf (format) characters in the Basic Multilingual Plane. The C# asked `char.GetUnicodeCategory` of each
/// UTF-16 unit, so a supplementary format character (two surrogates) was never one; neither is it here.
pub fn is_format(c: char) -> bool {
    matches!(c as u32,
        0x00AD | 0x0600..=0x0605 | 0x061C | 0x06DD | 0x070F | 0x0890..=0x0891 | 0x08E2 | 0x180E
        | 0x200B..=0x200F | 0x202A..=0x202E | 0x2060..=0x2064 | 0x2066..=0x206F | 0xFEFF | 0xFFF9..=0xFFFB)
}

/// `text` without hidden characters ([`hidden`]); a line break kept only where `lines` allows one. Values (defaults,
/// choices, prefixes) never pass through this: they stay raw.
pub fn displayable(text: &str, lines: bool) -> String {
    text.chars().filter(|&c| !hidden(c, lines)).collect()
}

/// Two characters equal as .NET's `OrdinalIgnoreCase` compares them: an ASCII character only ever equals an ASCII
/// character (so the dotless `ı` and the long `ſ`, whose upper cases are ASCII, never equal `i` or `s`), other
/// characters by their simple upper case.
pub fn same_char_ci(a: char, b: char) -> bool {
    if a.is_ascii() || b.is_ascii() {
        return a.eq_ignore_ascii_case(&b);
    }
    ap_gdf::ci::upper_char(a) == ap_gdf::ci::upper_char(b)
}

/// .NET's `string.Trim()`: white space off both ends (Unicode's White_Space, as `char.IsWhiteSpace` reads it).
pub fn trim(s: &str) -> &str {
    s.trim_matches(char::is_whitespace)
}

/// The first `max` lines, then how many more: one manifest can make thousands of notes, and a tooltip holding all of
/// them is unreadable.
pub fn listed(lines: &[String], max: usize, separator: &str) -> String {
    if lines.len() <= max {
        return lines.join(separator);
    }
    format!("{}{separator}…and {} more.", lines[..max].join(separator), thousands(lines.len() - max))
}

/// `n` with thousands separators (`{n:N0}`): `1,234`.
pub fn thousands(n: usize) -> String {
    let digits = n.to_string();
    let mut out = String::with_capacity(digits.len() + digits.len() / 3);
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

/// An extension id: `[A-Za-z0-9][A-Za-z0-9_.-]{0,63}`. It is written into every `.gdtx` block, so it is permanent.
pub fn is_id(s: &str) -> bool {
    let b = s.as_bytes();
    !b.is_empty()
        && b.len() <= 64
        && b[0].is_ascii_alphanumeric()
        && b[1..].iter().all(|&c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'.' | b'-'))
}

/// A GDT key name: `[A-Za-z_][A-Za-z0-9_]{0,127}`.
pub fn is_key(s: &str) -> bool {
    let b = s.as_bytes();
    !b.is_empty()
        && b.len() <= 128
        && (b[0].is_ascii_alphabetic() || b[0] == b'_')
        && b[1..].iter().all(|&c| c.is_ascii_alphanumeric() || c == b'_')
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn displayable_drops_controls_and_format_characters() {
        assert_eq!(displayable("Fix\u{202E}ture\u{7}", false), "Fixture");
        assert_eq!(displayable("line one\nline\u{202E}two\u{0}", true), "line one\nlinetwo");
        assert_eq!(displayable("a\nb", false), "ab");
    }

    #[test]
    fn listed_cuts_and_counts() {
        let lines: Vec<String> = (0..1300).map(|i| i.to_string()).collect();
        let s = listed(&lines, 100, "\n");
        assert!(s.ends_with("\n…and 1,200 more."));
        assert_eq!(s.split('\n').count(), 101);
        assert_eq!(listed(&lines[..2], 100, "\n"), "0\n1");
    }

    #[test]
    fn ap_ext_fix_names_with_a_trailing_line_break() {
        assert!(is_id("weapon-tech") && !is_id("weapon-tech\n") && !is_id("bad id") && !is_id("-x"));
        assert!(is_key("wtKick") && !is_key("wtKick\n") && !is_key("1a") && is_key("_a"));
        assert!(is_id(&"a".repeat(64)) && !is_id(&"a".repeat(65)));
        assert!(is_key(&"a".repeat(128)) && !is_key(&"a".repeat(129)));
    }
}
