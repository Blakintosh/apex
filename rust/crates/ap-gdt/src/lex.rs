//! The byte-level rules every GDT reader and the splice share (C# `GdtParser`'s helpers). GDT is structurally ASCII:
//! the significant bytes (`" ( ) [ ] { }` and `//`) are the same in every ANSI code page, so scanning is over raw
//! bytes and only quoted contents are decoded. Values are raw, as APE reads them: a backslash is a literal character
//! and a value ends at the next quote. There is no escape for a quote.

pub const QUOTE: u8 = b'"';
pub const SLASH: u8 = b'/';

/// Advances `pos` past whitespace and control bytes (anything ≤ space) and `//` comments between tokens.
pub fn skip_whitespace(s: &[u8], pos: &mut usize) {
    while *pos < s.len() {
        if s[*pos] <= b' ' {
            *pos += 1;
        } else if is_comment(s, *pos) {
            skip_comment(s, pos);
        } else {
            return;
        }
    }
}

/// A `//` comment starts at `pos`: two slashes where a token could start. It runs to the end of its line. APE never
/// writes one; a hand edit can.
pub fn is_comment(s: &[u8], pos: usize) -> bool {
    s.get(pos) == Some(&SLASH) && s.get(pos + 1) == Some(&SLASH)
}

/// Moves `pos` from a comment's first slash to just past its line's LF (or the end).
pub fn skip_comment(s: &[u8], pos: &mut usize) {
    *pos = match s[*pos..].iter().position(|&b| b == b'\n') {
        Some(lf) => *pos + lf + 1,
        None => s.len(),
    };
}

/// Reads a quoted string whose opening quote is at `pos`, returning the raw content up to the next quote and leaving
/// `pos` just past the close (or at the end, when the quote never closes).
pub fn read_quoted<'a>(s: &'a [u8], pos: &mut usize) -> &'a [u8] {
    let start = (*pos + 1).min(s.len());
    let end = s[start..].iter().position(|&b| b == QUOTE).map_or(s.len(), |i| start + i);
    *pos = if end < s.len() { end + 1 } else { s.len() };
    &s[start..end]
}

/// Walks an asset body (the bytes between its braces), yielding each raw `(key, value)` pair. It stops cleanly at
/// the first thing that isn't a quoted pair, including a key with no value (C# `GdtPropertyReader`).
pub struct PropertyReader<'a> {
    body: &'a [u8],
    pos: usize,
}

impl<'a> PropertyReader<'a> {
    pub fn new(body: &'a [u8]) -> Self {
        PropertyReader { body, pos: 0 }
    }

    /// Where reading stopped (after the last pair, or at what stopped it).
    pub fn position(&self) -> usize {
        self.pos
    }
}

impl<'a> Iterator for PropertyReader<'a> {
    type Item = (&'a [u8], &'a [u8]);

    fn next(&mut self) -> Option<Self::Item> {
        let s = self.body;
        let mut pos = self.pos;
        skip_whitespace(s, &mut pos);
        if s.get(pos) != Some(&QUOTE) {
            self.pos = pos;
            return None;
        }
        let key = read_quoted(s, &mut pos);
        skip_whitespace(s, &mut pos);
        if s.get(pos) != Some(&QUOTE) {
            self.pos = pos;
            return None;
        }
        let value = read_quoted(s, &mut pos);
        self.pos = pos;
        Some((key, value))
    }
}

/// Case-insensitive ASCII substring test over raw bytes; `needle_lower` must already be lowercase ASCII.
pub fn ascii_contains_ignore_case(haystack: &[u8], needle_lower: &[u8]) -> bool {
    needle_lower.is_empty()
        || haystack
            .windows(needle_lower.len())
            .any(|w| w.iter().zip(needle_lower).all(|(h, n)| h.to_ascii_lowercase() == *n))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn values_are_raw_and_end_at_the_next_quote() {
        let body = br#" "path" "model_export\a\b.xmodel_bin" "lines" "a\r\nb" "#;
        let pairs: Vec<_> = PropertyReader::new(body).collect();
        assert_eq!(pairs, vec![(&b"path"[..], &br"model_export\a\b.xmodel_bin"[..]), (&b"lines"[..], &br"a\r\nb"[..])]);
    }

    #[test]
    fn comments_between_tokens_are_skipped() {
        let body = b"// hand edit\r\n\t\"a\" // why\r\n \"1\"\r\n";
        let pairs: Vec<_> = PropertyReader::new(body).collect();
        assert_eq!(pairs, vec![(&b"a"[..], &b"1"[..])]);
    }

    #[test]
    fn a_key_without_a_value_stops_cleanly() {
        let mut r = PropertyReader::new(b"\"a\" \"1\" \"b\" }");
        assert_eq!(r.next(), Some((&b"a"[..], &b"1"[..])));
        assert_eq!(r.next(), None);
        assert_eq!(r.position(), 12); // at the brace
    }

    #[test]
    fn an_unclosed_quote_runs_to_the_end() {
        let mut pos = 0;
        assert_eq!(read_quoted(b"\"abc", &mut pos), b"abc");
        assert_eq!(pos, 4);
    }

    #[test]
    fn contains_ignores_ascii_case() {
        assert!(ascii_contains_ignore_case(b"minDamage", b"damage"));
        assert!(!ascii_contains_ignore_case(b"minDam", b"damage"));
    }
}
