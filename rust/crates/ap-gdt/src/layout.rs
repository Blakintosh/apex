//! The byte layout of a GDT as the save sees it (C# `GdtLayout`): where each asset's name, type (or parent) and body
//! are, the whole block from the start of its header line to the end of its closing brace's line, and the file's
//! conventions (line ending, indentation) that new text copies. Assets are found with exactly the indexer's rules, so
//! an asset here is the asset the loader indexed, at the same body offset. Offsets are byte indices into the file.

use crate::edits::ValueMap;
use crate::encoding::GdtEncoding;
use crate::lex::{self, PropertyReader, QUOTE};

const OPEN_BRACE: u8 = b'{';
const CLOSE_BRACE: u8 = b'}';

/// One asset as it sits in a GDT's bytes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AssetSpan {
    pub name: String,
    /// The root's type without `.gdf` (a `.gdtx`'s extension id as written), or the derived asset's parent. Empty when
    /// the header's brackets hold no quoted string.
    pub type_or_parent: String,
    pub is_derived: bool,
    /// The name's contents, between its quotes.
    pub name_start: usize,
    pub name_end: usize,
    /// The type's or parent's contents, between its quotes; `None` when it isn't quoted.
    pub type_range: Option<(usize, usize)>,
    /// Between the braces: just past `{` to the closing `}`.
    pub body_start: usize,
    pub body_end: usize,
    /// From the start of the header's line (or the name's quote, when other text precedes it there) to just past the
    /// line ending after the closing brace (or just past the brace, when other text follows it).
    pub block_start: usize,
    pub block_end: usize,
    /// The body's closing brace was found (a truncated file's last body isn't closed).
    pub closed: bool,
}

impl AssetSpan {
    pub fn body_len(&self) -> usize {
        self.body_end.saturating_sub(self.body_start)
    }

    pub fn body<'a>(&self, file: &'a [u8]) -> &'a [u8] {
        &file[self.body_start..self.body_start + self.body_len()]
    }

    pub fn block<'a>(&self, file: &'a [u8]) -> &'a [u8] {
        &file[self.block_start..self.block_end]
    }
}

/// A property inside a body: its key and value (contents between the quotes) and the line it sits on.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PropSpan {
    pub key: String,
    pub value: String,
    /// The key's opening quote.
    pub key_quote: usize,
    /// The value's contents, between its quotes.
    pub value_start: usize,
    pub value_end: usize,
    /// The start of the key's line, or the key's quote when other text precedes it there.
    pub line_start: usize,
    /// The pair is all its line holds (indentation aside) and the line ends with a line ending.
    pub line_has_only_this: bool,
    /// Just past the line ending after the value (or a trailing comment); where the value ends when there is none.
    pub line_end: usize,
    /// The spaces and tabs before the key.
    pub indent: String,
    /// The line ending after the pair: `"\r\n"`, `"\n"` or `""`.
    pub eol: &'static str,
}

/// A GDT's assets and conventions.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Layout {
    pub assets: Vec<AssetSpan>,
    /// The file's outer closing brace, or `None` when it has none.
    pub outer_close: Option<usize>,
    /// The file's line ending: CRLF unless bare LF is the majority.
    pub eol: &'static str,
    /// Indentation of new text, taken from the first asset only (its header line, its `{` and `}` lines) and from the
    /// first property that has a line of its own. Defaults are APE's: a tab, a tab, a tab, two tabs.
    pub asset_indent: String,
    pub brace_indent: String,
    pub close_indent: String,
    pub prop_indent: String,
}

impl Layout {
    pub fn scan(file: &[u8], enc: GdtEncoding) -> Layout {
        let mut layout = Layout {
            assets: Vec::new(),
            outer_close: None,
            eol: majority_eol(file),
            asset_indent: "\t".into(),
            brace_indent: "\t".into(),
            close_indent: "\t".into(),
            prop_indent: "\t\t".into(),
        };
        let n = file.len();

        // The first `{` anywhere opens the file, as the indexer finds it (even one inside a comment).
        let Some(open) = file.iter().position(|&b| b == OPEN_BRACE) else {
            return layout;
        };
        let mut pos = open + 1;

        while pos < n {
            lex::skip_whitespace(file, &mut pos);
            if pos >= n {
                break;
            }
            let c = file[pos];
            if c == CLOSE_BRACE {
                layout.outer_close = Some(pos);
                break;
            }
            if c != QUOTE {
                pos += 1;
                continue;
            }

            let name_quote = pos;
            let name_start = pos + 1;
            let name_raw = lex::read_quoted(file, &mut pos);
            let name_end = name_start + name_raw.len();
            let name = enc.decode(name_raw).into_owned();

            lex::skip_whitespace(file, &mut pos);
            if pos >= n {
                break;
            }
            let bracket = file[pos];
            if bracket != b'(' && bracket != b'[' {
                continue;
            }
            let is_derived = bracket == b'[';
            pos += 1;
            let (type_or_parent, type_range) = read_type_or_parent(file, &mut pos, is_derived, enc);

            lex::skip_whitespace(file, &mut pos);
            if pos >= n {
                break;
            }
            if file[pos] != OPEN_BRACE {
                continue;
            }

            let brace_at = pos;
            pos += 1;
            let body_start = pos;
            let closed = skip_body(file, &mut pos);
            // As the indexer: the body ends at its closing brace, or one byte short of the end of a truncated file.
            let body_end = body_start.max(pos.saturating_sub(1));

            let block_start = line_start_if_clean(file, name_quote).0.unwrap_or(name_quote);
            let block_end = if closed { end_of_line_after(file, body_end + 1) } else { n };

            if layout.assets.is_empty() {
                if let (Some(_), indent) = line_start_if_clean(file, name_quote) {
                    layout.asset_indent = indent;
                }
                if let (Some(_), indent) = line_start_if_clean(file, brace_at) {
                    layout.brace_indent = indent;
                }
                if closed && let (Some(_), indent) = line_start_if_clean(file, body_end) {
                    layout.close_indent = indent;
                }
            }

            layout.assets.push(AssetSpan {
                name,
                type_or_parent,
                is_derived,
                name_start,
                name_end,
                type_range,
                body_start,
                body_end,
                block_start,
                block_end,
                closed,
            });
        }

        for a in &layout.assets {
            let (props, _) = scan_props(file, a, enc);
            if let Some(first) = props.first()
                && first.line_has_only_this
            {
                layout.prop_indent = first.indent.clone();
                break;
            }
        }
        layout
    }
}

/// Reads a header's `( "type.gdf" )` or `[ "parent" ]` from just past its opening bracket to just past its closing
/// one: the quoted contents (a root's `.gdf` dropped) and where they are, or nothing when they aren't quoted.
fn read_type_or_parent(
    file: &[u8],
    pos: &mut usize,
    is_derived: bool,
    enc: GdtEncoding,
) -> (String, Option<(usize, usize)>) {
    let n = file.len();
    lex::skip_whitespace(file, pos);
    let mut type_or_parent = String::new();
    let mut type_range = None;
    if *pos < n && file[*pos] == QUOTE {
        let type_start = *pos + 1;
        let raw = lex::read_quoted(file, pos);
        type_range = Some((type_start, type_start + raw.len()));
        type_or_parent = enc.decode(raw).into_owned();
    }
    let close = if is_derived { b']' } else { b')' };
    while *pos < n && file[*pos] != close {
        *pos += 1;
    }
    if *pos < n {
        *pos += 1;
    }
    if !is_derived && ends_with_gdf(&type_or_parent) {
        type_or_parent.truncate(type_or_parent.len() - 4);
    }
    (type_or_parent, type_range)
}

/// Moves `pos` from just inside a body's `{` to just past its matching `}` (quotes and comments don't count), or to
/// the end of a truncated file. Returns whether the brace was found.
fn skip_body(file: &[u8], pos: &mut usize) -> bool {
    let mut depth = 1;
    while *pos < file.len() && depth > 0 {
        let b = file[*pos];
        if b == QUOTE {
            lex::read_quoted(file, pos);
            continue;
        }
        if lex::is_comment(file, *pos) {
            lex::skip_comment(file, pos);
            continue;
        }
        if b == OPEN_BRACE {
            depth += 1;
        } else if b == CLOSE_BRACE {
            depth -= 1;
        }
        *pos += 1;
    }
    depth == 0
}

/// CRLF unless bare LF is the majority (a tie is CRLF, APE's own).
fn majority_eol(file: &[u8]) -> &'static str {
    let mut crlf = 0usize;
    let mut i = 0;
    while i + 1 < file.len() {
        if file[i] == b'\r' && file[i + 1] == b'\n' {
            crlf += 1;
            i += 2;
        } else {
            i += 1;
        }
    }
    let lf = file.iter().filter(|&&b| b == b'\n').count() - crlf;
    if lf > crlf { "\n" } else { "\r\n" }
}

fn ends_with_gdf(s: &str) -> bool {
    s.len() >= 4 && s.as_bytes()[s.len() - 4..].eq_ignore_ascii_case(b".gdf")
}

/// The properties of `asset`, read with the loader's rules (so the values here are what the loader reads), and
/// whether the body is regular. It isn't when something the loader would stop at follows them (text that isn't a
/// pair or a `//` comment), or a key or value runs to the end of the body: such a body is only ever edited by hand.
pub fn scan_props(file: &[u8], asset: &AssetSpan, enc: GdtEncoding) -> (Vec<PropSpan>, bool) {
    let mut props = Vec::new();
    let body = asset.body(file);
    let body_end = asset.body_start + body.len();
    let mut pos = 0;
    let mut regular = true;
    loop {
        lex::skip_whitespace(body, &mut pos);
        if pos >= body.len() {
            break;
        }
        if body[pos] != QUOTE {
            regular = false;
            break;
        }
        let key_quote = pos;
        let key = lex::read_quoted(body, &mut pos);
        let key_closed = pos <= body.len() && body[pos - 1] == QUOTE && pos - 1 > key_quote;
        lex::skip_whitespace(body, &mut pos);
        if pos >= body.len() || body[pos] != QUOTE || !key_closed {
            regular = false;
            break;
        }
        let value_quote = pos;
        let value = lex::read_quoted(body, &mut pos);
        let value_end = value_quote + 1 + value.len();
        if value_end >= body.len() || body[value_end] != QUOTE {
            regular = false;
        }

        let abs_key = asset.body_start + key_quote;
        let abs_value_end = asset.body_start + value_end;
        let (line_start, indent) = line_start_if_clean(file, abs_key);
        let mut after = abs_value_end + 1;
        while after < body_end && matches!(file[after], b' ' | b'\t') {
            after += 1;
        }
        let mut eol = "";
        let mut line_end = after;
        // A comment after the value stays on its line: the line ends after it, and is never this key's alone.
        let trailing = after < body_end && lex::is_comment(&file[..body_end], after);
        if trailing && let Some(lf) = file[after..body_end].iter().position(|&b| b == b'\n') {
            after += lf;
            if lf > 0 && file[after - 1] == b'\r' {
                after -= 1;
            }
        }
        if after < body_end && file[after] == b'\n' {
            eol = "\n";
            line_end = after + 1;
        } else if after + 1 < body_end && file[after] == b'\r' && file[after + 1] == b'\n' {
            eol = "\r\n";
            line_end = after + 2;
        }

        props.push(PropSpan {
            key: enc.decode(key).into_owned(),
            value: enc.decode(value).into_owned(),
            key_quote: abs_key,
            value_start: asset.body_start + value_quote + 1,
            value_end: abs_value_end,
            line_start: line_start.unwrap_or(abs_key),
            line_has_only_this: line_start.is_some() && !eol.is_empty() && !trailing,
            line_end,
            indent,
            eol,
        });
    }
    (props, regular)
}

/// What the loader reads from a body (C# `GdtParser.ParseBody`): every pair up to the first thing that isn't one,
/// keys case-insensitive, the last occurrence of a key winning (under its first spelling).
pub fn read_values(body: &[u8], enc: GdtEncoding) -> ValueMap<String> {
    let mut values = ValueMap::new();
    for (k, v) in PropertyReader::new(body) {
        values.insert(enc.decode(k).into_owned(), enc.decode(v).into_owned());
    }
    values
}

/// The start of `at`'s line when only spaces and tabs precede it there (else `None`), and those spaces and tabs.
pub fn line_start_if_clean(s: &[u8], at: usize) -> (Option<usize>, String) {
    let mut i = at;
    while i > 0 && matches!(s[i - 1], b' ' | b'\t') {
        i -= 1;
    }
    let indent = s[i..at].iter().map(|&b| char::from(b)).collect();
    let start = (i == 0 || s[i - 1] == b'\n').then_some(i);
    (start, indent)
}

/// Just past the line ending that follows `from` (spaces and tabs allowed before it), else `from`.
pub fn end_of_line_after(s: &[u8], from: usize) -> usize {
    let mut i = from;
    while i < s.len() && matches!(s[i], b' ' | b'\t') {
        i += 1;
    }
    if i < s.len() && s[i] == b'\n' {
        return i + 1;
    }
    if i + 1 < s.len() && s[i] == b'\r' && s[i + 1] == b'\n' {
        return i + 2;
    }
    from
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scan(s: &str) -> Layout {
        Layout::scan(s.as_bytes(), GdtEncoding::western())
    }

    const BASE: &str =
        "{\r\n\t\"a\" ( \"x.gdf\" )\r\n\t{\r\n\t\t\"k\" \"1\"\r\n\t}\r\n\t\"b\" [ \"a\" ]\r\n\t{\r\n\t}\r\n}\r\n";

    #[test]
    fn assets_headers_bodies_and_blocks() {
        let l = scan(BASE);
        assert_eq!(l.assets.len(), 2);
        let a = &l.assets[0];
        assert_eq!((a.name.as_str(), a.type_or_parent.as_str(), a.is_derived, a.closed), ("a", "x", false, true));
        assert_eq!(&BASE[a.name_start..a.name_end], "a");
        let (ts, te) = a.type_range.unwrap();
        assert_eq!(&BASE[ts..te], "x.gdf");
        assert_eq!(&BASE[a.body_start..a.body_end], "\r\n\t\t\"k\" \"1\"\r\n\t");
        assert_eq!(&BASE[a.block_start..a.block_end], "\t\"a\" ( \"x.gdf\" )\r\n\t{\r\n\t\t\"k\" \"1\"\r\n\t}\r\n");
        let b = &l.assets[1];
        assert_eq!((b.type_or_parent.as_str(), b.is_derived), ("a", true));
        assert_eq!(l.outer_close, Some(BASE.len() - 3));
        assert_eq!(l.eol, "\r\n");
    }

    #[test]
    fn eol_is_crlf_unless_bare_lf_is_the_majority() {
        assert_eq!(scan("{\n}\n").eol, "\n");
        assert_eq!(scan("{\r\n}\n").eol, "\r\n"); // a tie is CRLF
        assert_eq!(scan("{\r\n\n\n}\r\n").eol, "\r\n");
        assert_eq!(scan("{\r\n\n\n\n}\r\n").eol, "\n");
        assert_eq!(scan("").eol, "\r\n");
    }

    #[test]
    fn indents_come_from_the_first_asset_only() {
        let s = "{\n  \"a\" ( \"x.gdf\" )\n   {\n    \"k\" \"1\"\n     }\n\t\"b\" ( \"x.gdf\" )\n\t{\n\t}\n}";
        let l = scan(s);
        assert_eq!((l.asset_indent.as_str(), l.brace_indent.as_str(), l.close_indent.as_str()), ("  ", "   ", "     "));
        assert_eq!(l.prop_indent, "    ");
        // Defaults when there's nothing to copy.
        let d = scan("{\r\n}\r\n");
        assert_eq!(
            (d.asset_indent.as_str(), d.brace_indent.as_str(), d.close_indent.as_str(), d.prop_indent.as_str()),
            ("\t", "\t", "\t", "\t\t")
        );
    }

    #[test]
    fn prop_indent_comes_from_the_first_asset_with_a_property_on_its_own_line() {
        let s = "{\r\n\t\"a\" ( \"x.gdf\" ) { \"k\" \"1\" }\r\n\t\"b\" ( \"x.gdf\" )\r\n\t{\r\n   \"k\" \"1\"\r\n\t}\r\n}\r\n";
        assert_eq!(scan(s).prop_indent, "   ");
    }

    #[test]
    fn a_header_not_alone_on_its_line_starts_its_block_at_the_quote() {
        let s = "{ \"a\" ( \"x.gdf\" ) { } }";
        let l = scan(s);
        let a = &l.assets[0];
        assert_eq!(a.block_start, 2);
        assert_eq!(&s[a.block_start..a.block_end], "\"a\" ( \"x.gdf\" ) { }");
    }

    #[test]
    fn a_truncated_body_ends_one_byte_short_and_is_not_closed() {
        let s = "{\r\n\t\"a\" ( \"x.gdf\" )\r\n\t{\r\n\t\t\"k\" \"1\"";
        let a = &scan(s).assets[0];
        assert!(!a.closed);
        assert_eq!(a.body_end, s.len() - 1);
        assert_eq!(a.block_end, s.len());
    }

    #[test]
    fn braces_in_quotes_and_comments_do_not_count() {
        let s = "{\r\n\t\"a\" ( \"x.gdf\" )\r\n\t{\r\n\t\t\"k\" \"{}}\" // } here\r\n\t}\r\n}\r\n";
        let l = scan(s);
        assert_eq!(l.assets.len(), 1);
        assert!(l.assets[0].closed);
        assert_eq!(l.outer_close, Some(s.len() - 3));
    }

    #[test]
    fn props_lines_and_line_endings() {
        let s = "{\r\n\t\"a\" ( \"x.gdf\" )\r\n\t{\r\n\t\t\"k\" \"1\"\r\n  \"j\"   \"2\" \t\n\t\"m\" \"3\" // c\r\n\"n\" \"4\" }\r\n}\r\n";
        let l = scan(s);
        let (p, regular) = scan_props(s.as_bytes(), &l.assets[0], GdtEncoding::western());
        assert!(regular);
        assert_eq!(p.len(), 4);
        assert_eq!((p[0].indent.as_str(), p[0].eol, p[0].line_has_only_this), ("\t\t", "\r\n", true));
        assert_eq!(&s[p[0].line_start..p[0].line_end], "\t\t\"k\" \"1\"\r\n");
        assert_eq!((p[1].indent.as_str(), p[1].eol, p[1].line_has_only_this), ("  ", "\n", true));
        assert_eq!(&s[p[1].value_start..p[1].value_end], "2");
        // A trailing comment keeps its line: the line ends after it, and isn't the key's alone.
        assert_eq!((p[2].eol, p[2].line_has_only_this), ("\r\n", false));
        assert_eq!(&s[p[2].line_start..p[2].line_end], "\t\"m\" \"3\" // c\r\n");
        // The last pair shares its line with the closing brace.
        assert_eq!((p[3].eol, p[3].line_has_only_this), ("", false));
        assert_eq!(p[3].line_end, p[3].value_end + 2);
    }

    #[test]
    fn irregular_bodies() {
        let enc = GdtEncoding::western();
        for body in ["\"k\" \"1\" # x", "\"k\"", "\"k\" \"1", "\"k\" \"1\" \"j\""] {
            let s = format!("{{\r\n\t\"a\" ( \"x.gdf\" )\r\n\t{{{body}}}\r\n}}\r\n");
            let l = scan(&s);
            let (_, regular) = scan_props(s.as_bytes(), &l.assets[0], enc);
            assert!(!regular, "{body}");
        }
        let s = "{\r\n\t\"a\" ( \"x.gdf\" )\r\n\t{ // c\r\n \"k\" // c\r\n \"1\" // c\r\n}\r\n}\r\n";
        let l = scan(s);
        assert!(scan_props(s.as_bytes(), &l.assets[0], enc).1);
    }

    #[test]
    fn read_values_is_last_wins_under_first_spelling() {
        let v = read_values(b"\"K\" \"1\" \"m\" \"0\" \"k\" \"2\"", GdtEncoding::western());
        assert_eq!(v.keys().collect::<Vec<_>>(), ["K", "m"]);
        assert_eq!(v.get("k").map(String::as_str), Some("2"));
    }

    #[test]
    fn line_helpers() {
        assert_eq!(line_start_if_clean(b"x\n \t\"a\"", 4), (Some(2), " \t".to_string()));
        assert_eq!(line_start_if_clean(b"x \"a\"", 2), (None, " ".to_string()));
        assert_eq!(line_start_if_clean(b"\"a\"", 0), (Some(0), String::new()));
        assert_eq!(end_of_line_after(b"} \t\r\nx", 1), 5);
        assert_eq!(end_of_line_after(b"}\nx", 1), 2);
        assert_eq!(end_of_line_after(b"} x", 1), 1);
        assert_eq!(end_of_line_after(b"}\r", 1), 1);
    }
}
