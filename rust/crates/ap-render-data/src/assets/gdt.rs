//! The data layer's own small GDT reader (C# `Apex.Render.Data.Gdt.GdtFile`) and the lookup the preview resolves SSIs,
//! xmodels, materials and images through. It is not the editor's parser (`ap-gdt`): field names are case-sensitive, a
//! key without a value reads as empty and parsing carries on, and the first `}` ends a body. The number parsing the
//! scene data does on GDT values (`float.TryParse` with `NumberStyles.Float`, invariant) lives here too.

use std::collections::HashMap;

/// One GDT asset entry.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GdtEntry {
    pub name: String,
    /// The type file (`material.gdf`), or `None` for a derived entry.
    pub gdf: Option<String>,
    /// The parent of a derived entry (`"name" [ "parent" ]`).
    pub parent: Option<String>,
    /// Field values exactly as written (no escape processing).
    pub fields: HashMap<String, String>,
    /// The `.gdt` the entry came from.
    pub source_file: String,
}

impl GdtEntry {
    /// True when `gdf` (`material.gdf`) names GDF type `type_` (`material`), ignoring case.
    pub fn is_type(gdf: &str, type_: &str) -> bool {
        let g = gdf.trim();
        let stem = match g.rfind('.') {
            Some(dot) => &g[..dot],
            None => g,
        };
        let stem = stem.rsplit(['\\', '/']).next().unwrap_or(stem);
        stem.eq_ignore_ascii_case(type_)
    }
}

/// Asset lookup by name: the index of the install's GDTs, or a host's own (the editor's, so unsaved edits preview).
pub trait GdtLookup {
    /// The asset named `name` with its parent chain merged, if any.
    fn find(&self, name: &str) -> Option<GdtEntry>;

    /// The asset named `name` of GDF type `type_` (`material`, `xmodel`, `image`, ...), or `None` when missing or of
    /// another type. Entries without a known GDF are accepted.
    fn find_typed(&self, name: &str, type_: &str) -> Option<GdtEntry> {
        let e = self.find(name)?;
        match &e.gdf {
            Some(g) if !GdtEntry::is_type(g, type_) => None,
            _ => Some(e),
        }
    }
}

/// Parses GDT text into entries, in file order (C# `GdtFile.Parse`).
pub fn parse_gdt(text: &str, source_file: &str) -> Vec<GdtEntry> {
    let c: Vec<char> = text.chars().collect();
    let mut i = 0usize;
    let mut entries = Vec::new();
    skip_ws(&c, &mut i);
    if i < c.len() && c[i] == '{' {
        i += 1;
    }
    loop {
        skip_ws(&c, &mut i);
        if i >= c.len() || c[i] == '}' {
            break;
        }
        if c[i] != '"' {
            i += 1;
            continue;
        }
        let name = read_string(&c, &mut i);
        skip_ws(&c, &mut i);
        let (mut gdf, mut parent) = (None, None);
        if i < c.len() && c[i] == '(' {
            i += 1;
            skip_ws(&c, &mut i);
            gdf = Some(read_string(&c, &mut i));
            skip_ws(&c, &mut i);
            if i < c.len() && c[i] == ')' {
                i += 1;
            }
        } else if i < c.len() && c[i] == '[' {
            i += 1;
            skip_ws(&c, &mut i);
            parent = Some(read_string(&c, &mut i));
            skip_ws(&c, &mut i);
            if i < c.len() && c[i] == ']' {
                i += 1;
            }
        }
        skip_ws(&c, &mut i);
        let mut fields = HashMap::new();
        if i < c.len() && c[i] == '{' {
            i += 1;
            loop {
                skip_ws(&c, &mut i);
                if i >= c.len() {
                    break;
                }
                if c[i] == '}' {
                    i += 1;
                    break;
                }
                if c[i] != '"' {
                    i += 1;
                    continue;
                }
                let key = read_string(&c, &mut i);
                skip_ws(&c, &mut i);
                let value = if i < c.len() && c[i] == '"' { read_string(&c, &mut i) } else { String::new() };
                fields.insert(key, value);
            }
        }
        entries.push(GdtEntry { name, gdf, parent, fields, source_file: source_file.to_string() });
    }
    entries
}

fn skip_ws(c: &[char], i: &mut usize) {
    while *i < c.len() {
        if c[*i].is_whitespace() {
            *i += 1;
        } else if c[*i] == '/' && *i + 1 < c.len() && c[*i + 1] == '/' {
            while *i < c.len() && c[*i] != '\n' {
                *i += 1;
            }
        } else {
            break;
        }
    }
}

/// Values are raw, as APE reads them: a backslash is a literal character and a value ends at the next quote.
fn read_string(c: &[char], i: &mut usize) -> String {
    *i += 1; // the opening quote
    let start = *i;
    let stop = c[start.min(c.len())..].iter().position(|&ch| ch == '"');
    match stop {
        Some(n) => {
            *i = start + n + 1;
            c[start..start + n].iter().collect()
        }
        None => {
            *i = c.len() + 1;
            c[start.min(c.len())..].iter().collect()
        }
    }
}

/// `double.TryParse(s, NumberStyles.Float, InvariantCulture)`: surrounding white space, an optional sign, digits with an
/// optional point, an optional exponent; `Infinity` and `NaN` by name. Rust's own parser also takes `inf`, which .NET
/// does not.
pub fn parse_f64(s: &str) -> Option<f64> {
    float_text(s)?.parse::<f64>().ok()
}

/// `float.TryParse` with the same rules (parsed straight to `f32`, not through `f64`).
pub fn parse_f32(s: &str) -> Option<f32> {
    float_text(s)?.parse::<f32>().ok()
}

fn float_text(s: &str) -> Option<&str> {
    let t = s.trim_matches(|c: char| matches!(c, '\t' | '\n' | '\u{b}' | '\u{c}' | '\r' | ' '));
    if t.is_empty() {
        return None;
    }
    let body = t.strip_prefix(['+', '-']).unwrap_or(t);
    let named = body.bytes().any(|b| b.is_ascii_alphabetic() && b != b'e' && b != b'E');
    if named {
        let ok = body.eq_ignore_ascii_case("infinity") || (body.eq_ignore_ascii_case("nan") && body.len() == t.len());
        return ok.then_some(t);
    }
    // Digits, one point, an optional exponent: nothing else gets to Rust's parser.
    let mut chars = body.chars().peekable();
    let (mut digits, mut point) = (0, false);
    while let Some(&ch) = chars.peek() {
        if ch.is_ascii_digit() {
            digits += 1;
        } else if ch == '.' && !point {
            point = true;
        } else {
            break;
        }
        chars.next();
    }
    if digits == 0 {
        return None;
    }
    if let Some(&ch) = chars.peek() {
        if ch != 'e' && ch != 'E' {
            return None;
        }
        chars.next();
        if matches!(chars.peek(), Some('+' | '-')) {
            chars.next();
        }
        let mut exp = 0;
        for ch in chars {
            if !ch.is_ascii_digit() {
                return None;
            }
            exp += 1;
        }
        if exp == 0 {
            return None;
        }
    }
    Some(t)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn floats_parse_like_net() {
        assert_eq!(parse_f64(" 12.5 "), Some(12.5));
        assert_eq!(parse_f64("-3"), Some(-3.0));
        assert_eq!(parse_f64(".5"), Some(0.5));
        assert_eq!(parse_f64("5."), Some(5.0));
        assert_eq!(parse_f64("1e2"), Some(100.0));
        assert_eq!(parse_f64("1E-2"), Some(0.01));
        assert_eq!(parse_f64("+7"), Some(7.0));
        assert_eq!(parse_f64("inf"), None);
        assert_eq!(parse_f64("1_0"), None);
        assert_eq!(parse_f64("1e"), None);
        assert_eq!(parse_f64(""), None);
        assert_eq!(parse_f64("0x10"), None);
        assert!(parse_f64("-Infinity").is_some_and(|v| v == f64::NEG_INFINITY));
        assert!(parse_f64("NaN").is_some_and(f64::is_nan));
        assert_eq!(parse_f32("1,5"), None);
    }

    #[test]
    fn gdt_text_reads_like_the_data_layer() {
        let text = "{\r\n\t\"a\" ( \"ssi.gdf\" )\r\n\t{\r\n\t\t\"yaw\" \"10\"\r\n\t\t\"p\" \"c:\\x\\y\"\r\n\t\t\"orphan\"\r\n\t}\r\n\t\"b\" [ \"a\" ]\r\n\t{\r\n\t}\r\n}\r\n";
        let e = parse_gdt(text, "t.gdt");
        assert_eq!(e.len(), 2);
        assert_eq!(e[0].gdf.as_deref(), Some("ssi.gdf"));
        assert_eq!(e[0].fields["yaw"], "10");
        assert_eq!(e[0].fields["orphan"], "");
        assert_eq!(e[0].fields["p"], "c:\\x\\y");
        assert_eq!(e[1].parent.as_deref(), Some("a"));
        assert!(GdtEntry::is_type("ssi.gdf", "SSI"));
        assert!(!GdtEntry::is_type("xmodel.gdf", "ssi"));
    }
}
