//! `<field[, default]>` references inside quoted techsetdef expressions (the C# `GdtRefRx`,
//! `<\s*([A-Za-z_][A-Za-z0-9_]*)\s*(?:,\s*([^>]+?))?\s*>`), matched by hand with the same results.

/// One reference found in a string.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct GdtRef {
    /// Byte range of the whole `<...>`.
    pub start: usize,
    pub end: usize,
    pub field: String,
    /// The default as matched (untrimmed); `None` when the reference has none.
    pub default: Option<String>,
}

fn ws(c: char) -> bool {
    c.is_whitespace()
}

/// Every reference in `text`, left to right, not overlapping.
pub(crate) fn gdt_refs(text: &str) -> Vec<GdtRef> {
    let mut out = Vec::new();
    let mut from = 0;
    while let Some(i) = text[from..].find('<') {
        let start = from + i;
        match match_at(text, start) {
            Some(r) => {
                from = r.end;
                out.push(r);
            }
            None => from = start + 1,
        }
    }
    out
}

fn match_at(text: &str, start: usize) -> Option<GdtRef> {
    let mut it = text[start + 1..].char_indices().map(|(o, c)| (start + 1 + o, c)).peekable();
    let skip_ws = |it: &mut std::iter::Peekable<_>| {
        while it.next_if(|&(_, c): &(usize, char)| ws(c)).is_some() {}
    };
    skip_ws(&mut it);
    let (field_start, first) = it.next()?;
    if !(first.is_ascii_alphabetic() || first == '_') {
        return None;
    }
    let mut field_end = field_start + 1;
    while let Some((o, _)) = it.next_if(|&(_, c)| c.is_ascii_alphanumeric() || c == '_') {
        field_end = o + 1;
    }
    let field = text[field_start..field_end].to_owned();
    skip_ws(&mut it);
    let (at, c) = it.next()?;
    match c {
        '>' => Some(GdtRef { start, end: at + 1, field, default: None }),
        ',' => {
            // `\s*([^>]+?)\s*>`: the default runs to the first '>', its trailing white space left out; it is at least
            // one character, so `<a, >` defaults to one space and `<a,>` doesn't match.
            let after = at + 1;
            let close = after + text[after..].find('>')?;
            let inner = &text[after..close];
            if inner.is_empty() {
                return None;
            }
            let lead = inner.len() - inner.trim_start_matches(ws).len();
            let content = if lead == inner.len() {
                // All white space: the lazy group takes the last character.
                let last = inner.char_indices().next_back().map_or(0, |(o, _)| o);
                &inner[last..]
            } else {
                inner[lead..].trim_end_matches(ws)
            };
            Some(GdtRef { start, end: close + 1, field, default: Some(content.to_owned()) })
        }
        _ => None,
    }
}
