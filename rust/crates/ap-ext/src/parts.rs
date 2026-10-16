//! A value made of named parts joined by commas (a field's `parts`; C# `PartsCodec` and the pure half of
//! `PartsPropertyViewModel`): one stored value, edited a part at a time. Only the part edited is written again; every
//! other field keeps its text byte for byte (spaces, an empty field, a trailing comma, values past the last part).

use ap_gdf::{PropertyDef, PropertyKind};
use ap_model::validate::{Lookup, check, parse_number};

use crate::text::trim;

/// The value's fields as written (no value: none).
pub fn split(value: &str) -> Vec<&str> {
    if value.is_empty() { Vec::new() } else { value.split(',').collect() }
}

/// Part `index` as its editor shows it: trimmed (a switch reads `" 1"` as on), empty when the value stops before it.
pub fn cell<'v>(fields: &[&'v str], index: usize) -> &'v str {
    fields.get(index).map_or("", |f| trim(f))
}

/// `value` with part `index` set to `part`. Parts the value stopped short of are written as their defaults (else
/// empty); a part emptied with nothing set after it ends the value there.
pub fn set(value: &str, index: usize, part: &str, parts: &[PropertyDef]) -> String {
    let mut fields: Vec<String> = split(value).into_iter().map(str::to_owned).collect();
    if index >= fields.len() && part.is_empty() {
        return value.to_owned();
    }
    while fields.len() <= index {
        let fill = parts.get(fields.len()).map_or(String::new(), |p| p.default.clone());
        fields.push(fill);
    }
    // Unchanged but for spaces: the field keeps its spelling.
    if trim(&fields[index]) == part {
        return value.to_owned();
    }
    fields[index] = part.to_owned();
    if part.is_empty() && fields[index + 1..].iter().all(|f| trim(f).is_empty()) {
        fields.truncate(index);
    }
    fields.join(",")
}

/// What is wrong with a value, each with the part it is about (`None`: the value as a whole). An empty value is the
/// field left unset and has nothing wrong; otherwise a part with no default may not be missing or empty.
pub fn problems(parts: &[PropertyDef], value: &str, env: &dyn Lookup) -> Vec<(Option<usize>, String)> {
    let mut out = Vec::new();
    if value.is_empty() {
        return out;
    }
    let fields = split(value);
    for (i, def) in parts.iter().enumerate() {
        let c = cell(&fields, i);
        if c.is_empty() {
            if def.default.is_empty() {
                out.push((Some(i), format!("{} is empty.", def.label)));
            }
            continue;
        }
        if def.kind == PropertyKind::Number && def.is_integer && parse_number(c).is_some_and(|n| n != n.floor()) {
            out.push((Some(i), format!("{}: {c} isn't a whole number.", def.label)));
        } else if let Some(problem) = check(def, c, env, false, None) {
            out.push((Some(i), format!("{}: {problem}.", def.label)));
        }
    }
    let extra = fields.iter().skip(parts.len()).filter(|f| !trim(f).is_empty()).count();
    if extra > 0 {
        let last = parts.last().map_or("", |p| p.label.as_str());
        out.push((
            None,
            if extra == 1 {
                format!("There is a value after {last} that isn't one of its parts; it is kept as written.")
            } else {
                format!("There are {extra} values after {last} that aren't its parts; they are kept as written.")
            },
        ));
    }
    out
}

/// The field's problem as its row shows it: the first part's, and how many more.
pub fn summary(problems: &[(Option<usize>, String)]) -> Option<String> {
    match problems {
        [] => None,
        [one] => Some(one.1.clone()),
        [first, rest @ ..] => Some(format!("{} ({} more)", first.1, rest.len())),
    }
}

/// The parts that differ between two values, by label ("Stiffness", "Stiffness and Max climb", "3 parts").
pub fn changed(parts: &[PropertyDef], before: &str, after: &str) -> Option<String> {
    let (a, b) = (split(before), split(after));
    let n = parts.len().max(a.len()).max(b.len());
    let changed: Vec<String> = (0..n)
        .filter(|&i| cell(&a, i) != cell(&b, i))
        .map(|i| parts.get(i).map_or_else(|| format!("value {}", i + 1), |p| p.label.clone()))
        .collect();
    match changed.as_slice() {
        [] => None,
        [one] => Some(one.clone()),
        [x, y] => Some(format!("{x} and {y}")),
        many => Some(format!("{} parts", many.len())),
    }
}

/// What a comma-separated list typed or pasted into part `index` does.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Fill {
    /// The new value (one undo step); it may equal the old one.
    Value(String),
    /// The list doesn't fit: nothing changes, and this is said on the part.
    Refused(String),
}

/// A comma-separated list typed or pasted into part `index` (C# `PartsPropertyViewModel.FillFrom`): a whole value (as
/// many fields as there are parts) lands from the first part whichever part it went into, a shorter run fills on from
/// the part it went into. Each field is trimmed.
pub fn fill_from(value: &str, index: usize, text: &str, parts: &[PropertyDef], label: &str) -> Fill {
    let fields: Vec<&str> = text.split(',').map(trim).collect();
    let start = if fields.len() >= parts.len() { 0 } else { index };
    if start + fields.len() > parts.len() {
        return Fill::Refused(if fields.len() > parts.len() {
            format!("That's {} values; {label} has {} parts.", fields.len(), parts.len())
        } else {
            format!(
                "That's {} values; only {} parts from {} on.",
                fields.len(),
                parts.len() - index,
                parts.get(index).map_or("", |p| p.label.as_str())
            )
        });
    }
    let mut next = value.to_owned();
    for (i, f) in fields.iter().enumerate() {
        next = set(&next, start + i, f, parts);
    }
    Fill::Value(next)
}

/// A change between two values in words: which part, and from what to what when it is one ("Return speed: 1.5", "2");
/// else the values as they are. `(empty)` for nothing.
pub fn describe(parts: &[PropertyDef], before: &str, after: &str) -> (String, String) {
    let show = |v: &str| if v.is_empty() { "(empty)".to_owned() } else { v.to_owned() };
    let (a, b) = (split(before), split(after));
    let changed: Vec<usize> = (0..parts.len()).filter(|&i| cell(&a, i) != cell(&b, i)).collect();
    if let [i] = changed.as_slice() {
        return (format!("{}: {}", parts[*i].label, show(cell(&a, *i))), show(cell(&b, *i)));
    }
    (show(before), show(after))
}

/// Whether typed or pasted text in a number part is a comma-separated list to fill the parts with, rather than one
/// number written with thousands separators (`1,234`, `-12,345.5`), which is still one number.
pub fn is_list_paste(text: &str) -> bool {
    text.contains(',') && !is_thousands(text)
}

/// `^[+-]?\d{1,3}(,\d{3})+(\.\d+)?$`.
fn is_thousands(text: &str) -> bool {
    let t = text.strip_prefix(['+', '-']).unwrap_or(text);
    let (int, frac) = match t.split_once('.') {
        Some((i, f)) => (i, Some(f)),
        None => (t, None),
    };
    if frac.is_some_and(|f| f.is_empty() || !f.bytes().all(|b| b.is_ascii_digit())) {
        return false;
    }
    let mut groups = int.split(',');
    let first = groups.next().unwrap_or("");
    if first.is_empty() || first.len() > 3 || !first.bytes().all(|b| b.is_ascii_digit()) {
        return false;
    }
    let mut rest = 0;
    for g in groups {
        if g.len() != 3 || !g.bytes().all(|b| b.is_ascii_digit()) {
            return false;
        }
        rest += 1;
    }
    rest > 0
}
