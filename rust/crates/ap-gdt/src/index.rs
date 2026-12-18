//! Indexing a GDT file in one forward pass (C# `GdtIndexer.Index`, AP-DATA-08): each asset's name, whether it is a
//! root (`"name" ( "type.gdf" )`) or derived (`"name" [ "parent" ]`), and where its body sits in the file, without
//! reading any property. The ranges let a caller parse one asset's body later with `parse::parse_at`.
//!
//! Scanning is over raw bytes and tolerant: a malformed header is skipped to the next quote rather than failing the
//! file. Differences from the data layer's whole-file reader (`GdtFile`, AP-DATA-13): that one keeps `.gdf` in the
//! type, adds an entry even for a header with no body or no brackets, doesn't skip to the closing bracket, and ends
//! a body at the first `}` instead of counting depth; the indexer skips such headers and counts nested braces.

use std::ops::Range;

use crate::encoding::GdtEncoding;
use crate::lex::{QUOTE, SLASH, is_comment, read_quoted, skip_comment, skip_whitespace};

/// What an asset's header says it is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Header {
    /// A root asset, `"name" ( "material.gdf" )`: the type with `.gdf` removed (`material`; empty if the header
    /// had no string).
    Type(String),
    /// A derived asset, `"name" [ "parent" ]`: the parent's name (empty if the header had no string).
    Parent(String),
}

impl Header {
    pub fn is_derived(&self) -> bool {
        matches!(self, Header::Parent(_))
    }

    /// The type of a root or the parent name of a derived asset (C# `TypeOrParent`).
    pub fn type_or_parent(&self) -> &str {
        match self {
            Header::Type(s) | Header::Parent(s) => s,
        }
    }
}

/// One indexed asset.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IndexedAsset {
    pub name: String,
    pub kind: Header,
    /// From the name's opening quote to just past the closing bracket (or where the bracket scan stopped).
    pub header: Range<usize>,
    /// The bytes between the body's braces. C# offset and length are `body.start` and `body.len()`.
    pub body: Range<usize>,
}

/// Indexes a whole file image, names and types decoded with `enc`. Never fails: an empty file, a file with no `{`
/// or a mangled one just gives fewer assets.
pub fn index(file: &[u8], enc: GdtEncoding) -> Vec<IndexedAsset> {
    let n = file.len();
    let mut out = Vec::new();

    // Enter the single outer `{`: the first one anywhere, even inside a comment or quote before the real one.
    // Empty stubs (`{\r\n}\r\n`) fall straight through.
    let Some(open) = file.iter().position(|&b| b == b'{') else {
        return out;
    };
    let mut pos = open + 1;

    while pos < n {
        skip_whitespace(file, &mut pos);
        if pos >= n {
            break;
        }
        match file[pos] {
            b'}' => break, // the outer close
            QUOTE => {}
            _ => {
                pos += 1; // an unexpected byte: skip it
                continue;
            }
        }

        let header_start = pos;
        let name = enc.decode(read_quoted(file, &mut pos)).into_owned();

        skip_whitespace(file, &mut pos);
        if pos >= n {
            break;
        }

        let kind = match file[pos] {
            b'(' => {
                pos += 1;
                let gdf = optional_quoted(file, &mut pos, enc);
                skip_past(file, &mut pos, b')');
                Header::Type(strip_gdf(gdf))
            }
            b'[' => {
                pos += 1;
                let parent = optional_quoted(file, &mut pos, enc);
                skip_past(file, &mut pos, b']');
                Header::Parent(parent)
            }
            _ => continue, // a malformed header: resync on the next quote
        };
        let header_end = pos;

        skip_whitespace(file, &mut pos);
        if pos >= n {
            break;
        }
        if file[pos] != b'{' {
            continue; // no body: resync
        }

        pos += 1;
        let body_start = pos;
        skip_body(file, &mut pos);

        // `pos` is just past the matching close, so the close is at pos - 1. When the body never closes, `pos` is
        // the end of the file and this drops the file's last byte from the body (as C# does).
        let body_end = pos - 1;
        let body_len = body_end.saturating_sub(body_start);

        out.push(IndexedAsset {
            name,
            kind,
            header: header_start..header_end,
            body: body_start..body_start + body_len,
        });
    }
    out
}

/// After a header's opening bracket: skips whitespace, then reads a quoted string if one is there, else gives "".
fn optional_quoted(file: &[u8], pos: &mut usize, enc: GdtEncoding) -> String {
    skip_whitespace(file, pos);
    if file.get(*pos) == Some(&QUOTE) { enc.decode(read_quoted(file, pos)).into_owned() } else { String::new() }
}

/// Moves `pos` just past the next `target` byte (or to the end). Raw: quotes and comments don't hide it.
fn skip_past(file: &[u8], pos: &mut usize, target: u8) {
    match file.get(*pos..).and_then(|rest| rest.iter().position(|&b| b == target)) {
        Some(i) => *pos += i + 1,
        None => *pos = file.len().max(*pos),
    }
}

/// From just inside a body's `{`, moves `pos` just past its matching `}` (or to the end). Quoted strings and `//`
/// comments are skipped whole, so a brace inside either doesn't count.
fn skip_body(file: &[u8], pos: &mut usize) {
    let mut depth = 1usize;
    while *pos < file.len() && depth > 0 {
        match file[*pos] {
            QUOTE => {
                read_quoted(file, pos);
                continue;
            }
            SLASH if is_comment(file, *pos) => {
                skip_comment(file, pos);
                continue;
            }
            b'{' => depth += 1,
            b'}' => depth -= 1,
            _ => {}
        }
        *pos += 1;
    }
}

/// `material.gdf` -> `material`; the suffix is matched ignoring case.
fn strip_gdf(mut gdf: String) -> String {
    let b = gdf.as_bytes();
    if b.len() >= 4 && b[b.len() - 4..].eq_ignore_ascii_case(b".gdf") {
        gdf.truncate(gdf.len() - 4);
    }
    gdf
}

#[cfg(test)]
mod tests {
    use super::*;

    fn idx(text: &[u8]) -> Vec<IndexedAsset> {
        index(text, GdtEncoding::western())
    }

    fn body_of<'a>(file: &'a [u8], a: &IndexedAsset) -> &'a [u8] {
        &file[a.body.clone()]
    }

    const TWO: &[u8] = b"{\r\n\t\"w_ar\" ( \"weapon.gdf\" )\r\n\t{\r\n\t\t\"a\" \"1\"\r\n\t}\r\n\t\"w_ar_up\" [ \"w_ar\" ]\r\n\t{\r\n\t\t\"b\" \"2\"\r\n\t}\r\n}\r\n";

    #[test]
    fn ap_data_08_root_and_derived_headers_with_body_ranges() {
        let a = idx(TWO);
        assert_eq!(a.len(), 2);
        assert_eq!(a[0].name, "w_ar");
        assert_eq!(a[0].kind, Header::Type("weapon".into()));
        assert!(!a[0].kind.is_derived());
        assert_eq!(body_of(TWO, &a[0]), b"\r\n\t\t\"a\" \"1\"\r\n\t");
        assert_eq!(a[1].name, "w_ar_up");
        assert_eq!(a[1].kind, Header::Parent("w_ar".into()));
        assert_eq!(a[1].kind.type_or_parent(), "w_ar");
        assert_eq!(body_of(TWO, &a[1]), b"\r\n\t\t\"b\" \"2\"\r\n\t");
        assert_eq!(&TWO[a[0].header.clone()], b"\"w_ar\" ( \"weapon.gdf\" )");
        assert_eq!(&TWO[a[1].header.clone()], b"\"w_ar_up\" [ \"w_ar\" ]");
    }

    #[test]
    fn ap_data_08_the_gdf_suffix_is_stripped_ignoring_case() {
        let a = idx(b"{ \"a\" ( \"Material.GDF\" ) { } \"b\" ( \"xmodel\" ) { } \"c\" ( \".gdf\" ) { } }");
        let types: Vec<_> = a.iter().map(|x| x.kind.type_or_parent()).collect();
        assert_eq!(types, vec!["Material", "xmodel", ""]);
    }

    #[test]
    fn ap_data_08_empty_and_brace_free_files_give_nothing() {
        assert!(idx(b"").is_empty());
        assert!(idx(b"no braces at all").is_empty());
        assert!(idx(b"{\r\n}\r\n").is_empty());
        assert!(idx(b"{").is_empty());
    }

    #[test]
    fn ap_data_08_braces_inside_quoted_values_do_not_count() {
        let file = b"{ \"a\" ( \"t.gdf\" ) { \"k\" \"}}{\" \"j\" \"1\" } \"b\" ( \"t.gdf\" ) { } }";
        let a = idx(file);
        assert_eq!(a.len(), 2);
        assert_eq!(body_of(file, &a[0]), b" \"k\" \"}}{\" \"j\" \"1\" ");
        assert_eq!(a[1].name, "b");
    }

    #[test]
    fn ap_data_08_braces_and_quotes_inside_comments_do_not_count() {
        let file = b"{ \"a\" ( \"t.gdf\" ) {\r\n// } \" {\r\n\"k\" \"1\"\r\n} \"b\" ( \"t.gdf\" ) { } }";
        let a = idx(file);
        assert_eq!(a.len(), 2);
        assert_eq!(body_of(file, &a[0]), b"\r\n// } \" {\r\n\"k\" \"1\"\r\n");
    }

    #[test]
    fn ap_data_08_nested_braces_are_counted() {
        let file = b"{ \"a\" ( \"t.gdf\" ) { \"k\" { x } \"j\" \"1\" } \"b\" ( \"t.gdf\" ) { } }";
        let a = idx(file);
        assert_eq!(a.len(), 2);
        assert_eq!(body_of(file, &a[0]), b" \"k\" { x } \"j\" \"1\" ");
    }

    #[test]
    fn ap_data_08_a_comment_with_a_lone_slash_is_not_a_comment() {
        let file = b"{ \"a\" ( \"t.gdf\" ) { / } \"b\" ( \"t.gdf\" ) { } }";
        let a = idx(file);
        assert_eq!(a.len(), 2);
    }

    #[test]
    fn ap_data_08_a_header_without_brackets_resyncs_at_the_next_quote() {
        let file = b"{ \"junk\" \"b\" ( \"t.gdf\" ) { \"k\" \"1\" } }";
        let a = idx(file);
        // `"junk"` has no bracket after it and is dropped; `"b"` then reads as a name, but is followed by `(`.
        assert_eq!(a.len(), 1);
        assert_eq!(a[0].name, "b");
    }

    #[test]
    fn ap_data_08_a_header_without_a_body_resyncs() {
        let file = b"{ \"a\" ( \"t.gdf\" ) \"b\" ( \"t.gdf\" ) { \"k\" \"1\" } }";
        let a = idx(file);
        assert_eq!(a.len(), 1);
        assert_eq!(a[0].name, "b");
    }

    #[test]
    fn ap_data_08_stray_bytes_between_assets_are_skipped_one_at_a_time() {
        let file = b"{ ??? \"a\" ( \"t.gdf\" ) { } ; \"b\" [ \"a\" ] { } }";
        let a = idx(file);
        assert_eq!(a.iter().map(|x| x.name.as_str()).collect::<Vec<_>>(), vec!["a", "b"]);
    }

    #[test]
    fn ap_data_08_the_bracket_scan_ignores_quotes_and_runs_to_the_close() {
        // The scan after the string goes to the first `)`, wherever it is.
        let file = b"{ \"a\" ( \"t.gdf\" junk ) { \"k\" \"1\" } }";
        let a = idx(file);
        assert_eq!(a.len(), 1);
        assert_eq!(a[0].kind, Header::Type("t".into()));
    }

    #[test]
    fn ap_data_08_a_header_with_no_string_has_an_empty_type_or_parent() {
        let a = idx(b"{ \"a\" ( ) { } \"b\" [ ] { } }");
        assert_eq!(a[0].kind, Header::Type(String::new()));
        assert_eq!(a[1].kind, Header::Parent(String::new()));
    }

    #[test]
    fn ap_data_08_the_first_brace_anywhere_opens_the_file() {
        let file = b"// {\r\n{ \"a\" ( \"t.gdf\" ) { } }";
        // The `{` inside the leading comment is taken as the outer brace; the comment's remainder then
        // reads as an asset list that is skipped, and `a` is still found.
        let a = idx(file);
        assert_eq!(a.len(), 1);
        assert_eq!(a[0].name, "a");
    }

    #[test]
    fn ap_data_08_the_outer_close_ends_the_scan() {
        let file = b"{ \"a\" ( \"t.gdf\" ) { } } \"b\" ( \"t.gdf\" ) { }";
        assert_eq!(idx(file).len(), 1);
    }

    #[test]
    fn ap_data_08_an_unclosed_body_loses_the_files_last_byte() {
        let file = b"{ \"a\" ( \"t.gdf\" ) { \"k\" \"1\"";
        let a = idx(file);
        assert_eq!(a.len(), 1);
        assert_eq!(body_of(file, &a[0]), b" \"k\" \"1");
        assert_eq!(a[0].body.end, file.len() - 1);
    }

    #[test]
    fn ap_data_08_a_body_opened_at_the_last_byte_is_empty() {
        let file = b"{ \"a\" ( \"t.gdf\" ) {";
        let a = idx(file);
        assert_eq!(a.len(), 1);
        assert!(a[0].body.is_empty());
        assert_eq!(a[0].body.start, file.len());
    }

    #[test]
    fn ap_data_08_a_file_that_stops_inside_a_header_stops_cleanly() {
        for file in [&b"{ \"a\""[..], b"{ \"a\" (", b"{ \"a\" ( \"t.gdf", b"{ \"a\" ( \"t.gdf\" )", b"{ \"a"] {
            assert!(idx(file).is_empty(), "{:?}", String::from_utf8_lossy(file));
        }
    }

    #[test]
    fn ap_data_08_comments_between_header_and_body_are_skipped() {
        let file = b"{ \"a\" ( \"t.gdf\" ) // note\r\n { \"k\" \"1\" } }";
        let a = idx(file);
        assert_eq!(a.len(), 1);
        assert_eq!(body_of(file, &a[0]), b" \"k\" \"1\" ");
    }

    #[test]
    fn ap_data_08_duplicate_names_are_all_kept_in_file_order() {
        let a = idx(b"{ \"a\" ( \"t.gdf\" ) { } \"A\" [ \"a\" ] { } }");
        assert_eq!(a.len(), 2);
        assert_eq!((a[0].name.as_str(), a[1].name.as_str()), ("a", "A"));
    }

    #[test]
    fn ap_data_11_names_decode_in_the_code_page() {
        let a = idx(b"{ \"caf\xE9\" ( \"t.gdf\" ) { } }");
        assert_eq!(a[0].name, "caf\u{e9}");
    }

    #[test]
    fn index_ranges_feed_parse_at() {
        let a = idx(TWO);
        let enc = GdtEncoding::western();
        let p = crate::parse::parse_at(TWO, a[1].body.start, a[1].body.len(), enc);
        assert_eq!(p.get("b"), Some("2"));
        assert_eq!(p.len(), 1);
    }
}
