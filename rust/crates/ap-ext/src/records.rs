//! Reads and writes record lists (C# `RecordCodec`, AP-EXT-12, AP-EXT-13, AP-EXT-14, AP-TBL-49): the numbered keys of
//! a block in row order, and each record's columns. Fields are separated by commas with nothing escaped, as
//! weapon-tech splits them; values are raw (a backslash is a backslash). A record nobody edits is written back exactly
//! as read ([`format`] is only used for an edited one). Pure: the editor, the table and the tests use it alike.

use ap_gdf::ci::{CiMap, eq_ignore_case, lower_char};
use ap_gdf::{PropertyDef, PropertyKind};
use ap_model::validate::{Lookup, check, parse_number};

use crate::manifest::{DisplayColumn, RecordList};
use crate::text::trim;

/// One record split into its columns.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecordFields {
    /// Each column's value, without its prefix; empty when the record leaves it out.
    pub cells: Vec<String>,
    /// Fields past the last column, kept as written.
    pub extras: Vec<String>,
    /// A prefixed column whose field didn't start with its prefix (the cell holds the whole field).
    pub missing_prefix: Vec<bool>,
}

/// One row of a list in a block: its number, its key as the block spells it, its record.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Row {
    pub number: u32,
    pub key: String,
    pub value: String,
}

/// The list's rows in a block's values: by number, and one number spelled twice by fewer digits first (`wtKick1`,
/// `wtKick01`, `wtKick001`). Never by position: a block's order isn't the file's once an undo has put a key back.
pub fn rows<'a>(values: impl IntoIterator<Item = (&'a str, &'a String)>, list: &RecordList) -> Vec<Row> {
    let mut rows: Vec<Row> = values
        .into_iter()
        .filter_map(|(k, v)| list.number_of(k).map(|n| Row { number: n, key: k.to_owned(), value: v.clone() }))
        .collect();
    // Keys of one list share the stem, so the longer key has more digits.
    rows.sort_by(|a, b| a.number.cmp(&b.number).then(a.key.len().cmp(&b.key.len())));
    rows
}

/// The rows as one string, each ended by a line break (no rows: empty). A GDT value can't hold a line break, so this is
/// unambiguous, and an empty record still counts as a row. It is what the editor compares, undoes and journals.
pub fn join<S: AsRef<str>>(rows: impl IntoIterator<Item = S>) -> String {
    let mut out = String::new();
    for r in rows {
        out.push_str(r.as_ref());
        out.push('\n');
    }
    out
}

/// The rows of a joined value; a last row not ended by a break still counts.
pub fn split(joined: &str) -> Vec<String> {
    let mut rows: Vec<String> = joined.split('\n').map(str::to_owned).collect();
    if joined.is_empty() || joined.ends_with('\n') {
        rows.pop();
    }
    rows
}

/// The list's keys and values for `rows`, numbered 1..N in row order.
pub fn keys(list: &RecordList, rows: &[String]) -> Vec<(String, String)> {
    rows.iter().enumerate().map(|(i, r)| (list.key_of(i + 1), r.clone())).collect()
}

/// `s` without `prefix` at its start, compared as OrdinalIgnoreCase; `None` when it doesn't start with it.
pub(crate) fn strip_prefix_ci<'s>(s: &'s str, prefix: &str) -> Option<&'s str> {
    let mut chars = s.chars();
    for p in prefix.chars() {
        match chars.next() {
            Some(c) if crate::text::same_char_ci(c, p) => {}
            _ => return None,
        }
    }
    Some(chars.as_str())
}

/// Splits `record` into the list's columns.
pub fn parse(list: &RecordList, record: &str) -> RecordFields {
    let columns = &list.columns;
    let mut cells = vec![String::new(); columns.len()];
    let mut missing = vec![false; columns.len()];
    let mut fields: Vec<&str> = if record.is_empty() { Vec::new() } else { record.split(',').collect() };

    // Named fields (side:left) can sit anywhere after the fields every record has.
    let required = columns.iter().take_while(|c| !c.named && !c.optional).count();
    for (i, column) in columns.iter().enumerate() {
        if !column.named {
            continue;
        }
        for f in required..fields.len() {
            if let Some(rest) = strip_prefix_ci(fields[f], &column.prefix) {
                cells[i] = rest.to_owned();
                fields.remove(f);
                break;
            }
        }
    }

    let mut next = 0;
    for (i, column) in columns.iter().enumerate() {
        if next >= fields.len() {
            break;
        }
        if column.named {
            continue;
        }
        let field = fields[next];
        next += 1;
        match strip_prefix_ci(field, &column.prefix).filter(|_| !column.prefix.is_empty()) {
            Some(rest) => cells[i] = rest.to_owned(),
            None => {
                cells[i] = field.to_owned();
                missing[i] = !column.prefix.is_empty() && !field.is_empty();
            }
        }
    }
    let extras = fields[next..].iter().map(|s| (*s).to_owned()).collect();
    RecordFields { cells, extras, missing_prefix: missing }
}

/// The record for `cells`: positional fields in column order (a trailing run of empty optional ones left out), then
/// the extra fields as they were, then each named field that has a value.
pub fn format(list: &RecordList, cells: &[String], extras: &[String]) -> String {
    let columns = &list.columns;
    let mut positional: Vec<String> = Vec::new();
    let mut last: Option<usize> = None;
    for (i, c) in columns.iter().enumerate() {
        if c.named {
            continue;
        }
        positional.push(if cells[i].is_empty() && c.optional {
            String::new()
        } else {
            format!("{}{}", c.prefix, cells[i])
        });
        if !cells[i].is_empty() || !c.optional {
            last = Some(positional.len() - 1);
        }
    }
    let mut parts = if extras.is_empty() {
        positional.truncate(last.map_or(0, |l| l + 1));
        positional
    } else {
        // Extras follow the last column, so every column before them is written, empty or not.
        positional.extend(extras.iter().cloned());
        positional
    };
    for (i, c) in columns.iter().enumerate() {
        if c.named && !cells[i].is_empty() {
            parts.push(format!("{}{}", c.prefix, cells[i]));
        }
    }
    parts.join(",")
}

/// `record` with hidden columns filled with their defaults: all of them for a new row, else only a required one that is
/// empty (a field the format needs that nobody can see to fill). A stored or pasted hidden value is kept as written,
/// and a record with nothing to fill is returned as is.
pub fn fill_hidden(list: &RecordList, record: &str, new_row: bool) -> String {
    if !list.columns.iter().any(|c| c.hidden) {
        return record.to_owned();
    }
    let fields = parse(list, record);
    let mut cells = fields.cells.clone();
    let mut changed = false;
    for (i, c) in list.columns.iter().enumerate() {
        let fill = if new_row { cells[i] != c.def.default } else { cells[i].is_empty() && !c.optional };
        if c.hidden && fill {
            cells[i] = c.def.default.clone();
            changed = true;
        }
    }
    if changed { format(list, &cells, &fields.extras) } else { record.to_owned() }
}

fn is_fraction(value: &str) -> bool {
    parse_number(value).is_some_and(|n| n != n.floor())
}

/// What is wrong with one record, in column order (empty: nothing). `env` checks an anim column's xanim.
pub fn problems(list: &RecordList, record: &RecordFields, env: &dyn Lookup) -> Vec<String> {
    let mut out = Vec::new();
    let columns = &list.columns;
    for (i, c) in columns.iter().enumerate() {
        let value = &record.cells[i];
        let label = &c.def.label;
        if trim(value).is_empty() {
            if !c.optional {
                out.push(if c.hidden {
                    format!(
                        "{label} is empty. The table doesn't show it; changing any cell of the row writes {}.",
                        c.def.default
                    )
                } else {
                    format!("{label} is empty.")
                });
            }
            continue;
        }
        if record.missing_prefix[i] {
            out.push(format!("{label} should start with {}", c.prefix));
        }
        if c.def.kind == PropertyKind::Number && c.def.is_integer && is_fraction(value) {
            out.push(format!("{label}: {value} isn't a whole number."));
        } else if c.def.kind == PropertyKind::Choice
            && !c.def.choices.is_empty()
            && !c.def.choices.iter().any(|x| eq_ignore_case(x, trim(value)))
        {
            out.push(format!("{label}: ‘{value}’ isn't one of {}.", c.def.choices.join(", ")));
        } else if let Some(problem) = check(&c.def, trim(value), env, false, None) {
            out.push(format!("{label}: {problem}."));
        }
    }

    // weapon-tech reads the trailing numbers in order, skipping empty ones: an empty optional field before a set one
    // shifts that value into the empty one's place.
    let mut gap: Option<usize> = None;
    for (i, c) in columns.iter().enumerate() {
        if c.named || !c.optional {
            continue;
        }
        if record.cells[i].is_empty() {
            gap = gap.or(Some(i));
        } else if let Some(g) = gap {
            let (empty, set) = (&columns[g].def.label, &c.def.label);
            out.push(format!("{empty} is empty but {set} is set: fill it in, or clear {set} too."));
            break;
        }
    }

    let extra = record.extras.iter().filter(|e| !trim(e).is_empty()).count();
    if extra > 0 {
        let last = columns.iter().rev().find(|c| !c.named).map_or("", |c| c.def.label.as_str());
        out.push(if extra == 1 {
            format!("There is a field after {last} that isn't one of the columns; it is kept as written.")
        } else {
            format!("There are {extra} fields after {last} that aren't columns; they are kept as written.")
        });
    }

    for check in &list.checks {
        if check.rule.evaluate(&|name| value_of(list, record, name)) {
            out.push(check.message.clone());
        }
    }
    out
}

/// A column's value as rules read it: what the record says (trimmed), else what an empty field means; `None` for a
/// name that is no column.
pub fn value_of(list: &RecordList, record: &RecordFields, name: &str) -> Option<String> {
    let i = list.column(name)?;
    let cell = trim(&record.cells[i]);
    Some(if cell.is_empty() { list.columns[i].def.default.clone() } else { cell.to_owned() })
}

/// For each row, the earlier row it repeats on the list's unique columns.
pub fn repeats(list: &RecordList, rows: &[RecordFields]) -> Vec<Option<usize>> {
    let mut out = vec![None; rows.len()];
    if list.unique.is_empty() {
        return out;
    }
    let mut seen: CiMap<usize> = CiMap::new();
    for (r, row) in rows.iter().enumerate() {
        let key: Vec<String> =
            list.unique.iter().map(|&c| value_of(list, row, &list.columns[c].name).unwrap_or_default()).collect();
        let key = key.join("\0");
        match seen.get(&key) {
            Some(&first) => out[r] = Some(first),
            None => seen.insert(&key, r),
        }
    }
    out
}

/// Two field values the same: as text (any case) or as numbers.
fn same(a: &str, b: &str) -> bool {
    eq_ignore_case(a, b) || matches!((crate::rule::number(a), crate::rule::number(b)), (Some(x), Some(y)) if x == y)
}

/// A table cell's value: a stored column's field, or for a combined group the choice its columns match (each empty one
/// read as its default, numbers by value), else its columns' values (trimmed), which the dropdown shows as custom.
pub fn display_cell(list: &RecordList, record: &RecordFields, column: DisplayColumn) -> String {
    let g = match column {
        DisplayColumn::Column(i) => return record.cells[i].clone(),
        DisplayColumn::Combine(g) => &list.combines[g],
    };
    let cells: Vec<&str> = g.columns.iter().map(|&i| trim(&record.cells[i])).collect();
    if cells.iter().all(|c| c.is_empty()) {
        return String::new();
    }
    let read: Vec<&str> = g
        .columns
        .iter()
        .zip(&cells)
        .map(|(&column, c)| if c.is_empty() { list.columns[column].def.default.as_str() } else { c })
        .collect();
    for choice in &g.def.choices {
        if choice.split(',').zip(&read).all(|(a, b)| same(a, b)) {
            return choice.clone();
        }
    }
    cells.join(",")
}

/// Records from pasted text, one per line (blank lines skipped). A line is a record as stored (`1,0,3,93`), cells
/// separated by tabs (a spreadsheet's copy), or a key and its record as a `.gdtx` or a cfg writes it
/// (`"wtKick1" "1,0,3"`, `wtKick1 = 1,0,3`) when the key is one of the list's.
pub fn parse_rows(list: &RecordList, text: &str) -> Vec<String> {
    let mut out = Vec::new();
    for raw in text.split('\n') {
        let mut line = trim(raw.trim_end_matches('\r')).to_owned();
        if line.is_empty() {
            continue;
        }
        if let Some((key, value)) = keyed_line(&line)
            && list.number_of(key).is_some()
        {
            line = value;
        }
        if line.contains('\t') {
            line = line.split('\t').map(trim).collect::<Vec<_>>().join(",");
        }
        out.push(line);
    }
    out
}

/// `"wtKick1" "1,0,3"` (a `.gdtx` line) or `wtKick1 = 1,0,3` (a cfg line): the key and the record. The C#'s regex,
/// `^"?([A-Za-z_][A-Za-z0-9_]*)"?\s*(?:"([^"]*)"$|=\s*(.*)$)`, by hand.
fn keyed_line(line: &str) -> Option<(&str, String)> {
    let b = line.as_bytes();
    let start = usize::from(b.first() == Some(&b'"'));
    if !b.get(start).is_some_and(|&c| c.is_ascii_alphabetic() || c == b'_') {
        return None;
    }
    let mut end = start + 1;
    while b.get(end).is_some_and(|&c| c.is_ascii_alphanumeric() || c == b'_') {
        end += 1;
    }
    let key = &line[start..end];
    // The optional closing quote: taken if the rest then matches, else left for the value's own quote.
    let tails: &[usize] = if b.get(end) == Some(&b'"') { &[end + 1, end] } else { &[end] };
    for &at in tails {
        let rest = line[at..].trim_start_matches(char::is_whitespace);
        if let Some(quoted) = rest.strip_prefix('"')
            && let Some(inner) = quoted.strip_suffix('"')
            && !inner.contains('"')
        {
            return Some((key, inner.to_owned()));
        }
        if let Some(value) = rest.strip_prefix('=') {
            let value = value.trim_start_matches(char::is_whitespace);
            return Some((key, trim(value).to_owned()));
        }
    }
    None
}

/// "purpose and side": the unique columns' labels, for the repeat message.
pub fn unique_labels(list: &RecordList) -> String {
    let labels: Vec<String> =
        list.unique.iter().map(|&c| list.columns[c].def.label.chars().map(lower_char).collect()).collect();
    match labels.split_last() {
        Some((last, rest)) if !rest.is_empty() => format!("{} and {last}", rest.join(", ")),
        _ => labels.concat(),
    }
}

/// The editor definition of a display column (re-exported for the table).
pub fn display_def(list: &RecordList, column: DisplayColumn) -> &PropertyDef {
    list.display_def(column)
}
