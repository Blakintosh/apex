//! A record table as the editor edits it (C# `RecordsPropertyViewModel` and `RecordTableEditor`'s words, AP-TBL-35 to
//! 53): its rows are the only state, and the whole table is one value, the rows joined ([`records::join`]), so a cell
//! edit, an added, removed, moved or pasted row is one edit through the ordinary path. Untouched records stay byte for
//! byte. Pure: the view holds the rows and the store holds the keys.

use ap_gdf::ci::lower_char;
use ap_model::validate::Lookup;

use crate::manifest::{DisplayColumn, RecordList};
use crate::records::{self, RecordFields};

fn rows_text(n: usize) -> String {
    if n == 1 { "1 row".to_owned() } else { format!("{n} rows") }
}

/// "3 of 24" beside the label (or "3 rows" with no limit).
pub fn count_text(list: &RecordList, rows: usize) -> String {
    match list.max_rows {
        Some(max) => format!("{rows} of {max}"),
        None => rows_text(rows),
    }
}

/// What a table's row shows in a plain cell (the Inspector, compare).
pub fn display_value(rows: usize) -> String {
    rows_text(rows)
}

pub fn can_add(list: &RecordList, rows: usize) -> bool {
    list.max_rows.is_none_or(|max| rows < max)
}

/// The Add button's tooltip, or what a full table says.
pub fn add_tip(list: &RecordList, rows: usize) -> String {
    match list.max_rows {
        Some(max) if rows >= max => format!("{} holds up to {max} rows", list.def.label),
        _ => "Add a row (Ctrl+Enter in a row adds a copy of it below)".to_owned(),
    }
}

/// A new row at `index`: a copy of the row before it, or, as the first row, each column's default (optional columns
/// empty); a hidden column holds its default either way. `None` when the table is full.
pub fn new_row(list: &RecordList, rows: &[String], index: usize) -> Option<String> {
    if !can_add(list, rows.len()) {
        return None;
    }
    let index = index.min(rows.len());
    let record = if index > 0 {
        rows[index - 1].clone()
    } else {
        let cells: Vec<String> =
            list.columns.iter().map(|c| if c.optional { String::new() } else { c.def.default.clone() }).collect();
        records::format(list, &cells, &[])
    };
    Some(records::fill_hidden(list, &record, true))
}

/// The rows with a new row inserted at `index` (see [`new_row`]); `None` when the table is full.
pub fn insert(list: &RecordList, rows: &[String], index: usize) -> Option<Vec<String>> {
    let record = new_row(list, rows, index)?;
    let mut out = rows.to_vec();
    out.insert(index.min(rows.len()), record);
    Some(out)
}

/// The rows with `row` moved by `delta` places (values move, not rows); `None` at either end.
pub fn move_row(rows: &[String], row: usize, delta: isize) -> Option<Vec<String>> {
    let to = row.checked_add_signed(delta)?;
    if row >= rows.len() || to >= rows.len() {
        return None;
    }
    let mut out = rows.to_vec();
    let record = out.remove(row);
    out.insert(to, record);
    Some(out)
}

/// What a paste did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pasted {
    pub rows: Vec<String>,
    pub replaced: usize,
    pub added: usize,
    pub left_out: usize,
}

/// Pasted records replace the rows from `at` down and add rows past the last, as a spreadsheet's paste does; rows past
/// the list's limit are left out. Each pasted record gets a hidden column's default when it has none.
pub fn paste(list: &RecordList, rows: &[String], at: usize, pasted: &[String]) -> Pasted {
    let at = at.min(rows.len());
    let mut out = rows.to_vec();
    let room = list.max_rows.map_or(usize::MAX, |max| max.saturating_sub(at));
    let take = pasted.len().min(room);
    let replaced = take.min(out.len() - at);
    for (i, p) in pasted.iter().take(take).enumerate() {
        let record = records::fill_hidden(list, p, false);
        if at + i < out.len() {
            out[at + i] = record;
        } else {
            out.push(record);
        }
    }
    Pasted { rows: out, replaced, added: take - replaced, left_out: pasted.len() - take }
}

/// The status line after a paste (AP-TBL-50); `bad` is how many pasted rows have a problem, `undo` the Undo gesture.
pub fn paste_status(list: &RecordList, at: usize, p: &Pasted, bad: usize, undo: &str) -> String {
    let label = &list.def.label;
    let max = list.max_rows.map_or_else(String::new, |m| m.to_string());
    if p.replaced + p.added == 0 {
        return format!("{label} holds up to {max} rows, so nothing was pasted.");
    }
    let s = |n: usize| if n == 1 { "" } else { "s" };
    let what = match (p.replaced, p.added) {
        (0, added) => format!("added {added} row{}", s(added)),
        (1, 0) => format!("replaced row {}", at + 1),
        (replaced, 0) => format!("replaced rows {}–{}", at + 1, at + replaced),
        (replaced, added) => format!("replaced rows {}–{} and added {added}", at + 1, at + replaced),
    };
    let mut status = format!("Pasted into {label}: {what}.");
    if p.left_out > 0 {
        status.push_str(&format!(" {} more didn't fit: it holds up to {max}.", p.left_out));
    }
    if bad > 0 {
        status.push_str(&format!(" {bad} of them {} (⚠).", if bad == 1 { "has a problem" } else { "have problems" }));
    }
    status.push_str(&format!(" {undo} undoes it."));
    status
}

/// Whether clipboard text is rows to paste (more than one line, or fields split by commas or tabs) rather than a bare
/// value for the text field the keyboard is in.
pub fn is_rows(text: &str) -> bool {
    let t = crate::text::trim(text);
    t.contains(['\n', ',', '\t'])
}

/// The rows as stored, one per line: what Ctrl+C copies and Ctrl+V reads back.
pub fn copy<S: AsRef<str>>(rows: &[S]) -> String {
    rows.iter().map(AsRef::as_ref).collect::<Vec<_>>().join("\r\n")
}

/// The status line after Ctrl+C: rows `first`..=`last`, 1-based.
pub fn copy_status(list: &RecordList, first: usize, last: usize) -> String {
    if first == last {
        format!("Copied {} row {first}. Ctrl+V in a table pastes it.", list.def.label)
    } else {
        format!("Copied {} rows {first}–{last}. Ctrl+V in a table pastes them.", list.def.label)
    }
}

/// A cell edited to `value`: the row's new record (only that cell's columns rewritten, a hidden column's default filled
/// if the row lacked it), or `None` when nothing changes (the same value, or a combined choice of the wrong shape).
pub fn edit_cell(list: &RecordList, record: &str, column: DisplayColumn, value: &str) -> Option<String> {
    let fields = records::parse(list, record);
    if records::display_cell(list, &fields, column) == value {
        return None;
    }
    let mut cells = fields.cells.clone();
    match column {
        DisplayColumn::Combine(g) => {
            // One of the group's choices: each of its columns takes its part of the value.
            let parts: Vec<&str> = value.split(',').collect();
            let columns = &list.combines[g].columns;
            if parts.len() != columns.len() {
                return None;
            }
            for (&c, p) in columns.iter().zip(parts) {
                cells[c] = p.to_owned();
            }
        }
        DisplayColumn::Column(c) => cells[c] = value.to_owned(),
    }
    Some(records::fill_hidden(list, &records::format(list, &cells, &fields.extras), false))
}

/// "Kick patterns row 2", "adding row 3 to Kick patterns": what a table edit did, never its records (undo, redo).
pub fn describe_step(label: &str, before: &str, after: &str) -> String {
    let (a, b) = (records::split(before), records::split(after));
    if a.len() == b.len() {
        let changed: Vec<usize> = (0..a.len()).filter(|&i| a[i] != b[i]).map(|i| i + 1).collect();
        return match changed.as_slice() {
            [] => label.to_owned(),
            [one] => format!("{label} row {one}"),
            [x, y] => format!("{label} rows {x} and {y}"),
            many => format!("{label}, {} rows", many.len()),
        };
    }
    // One row in or out, the rest as they were: say which.
    let (longer, shorter) = if b.len() > a.len() { (&b, &a) } else { (&a, &b) };
    if longer.len() == shorter.len() + 1 {
        let mut i = 0;
        while i < shorter.len() && longer[i] == shorter[i] {
            i += 1;
        }
        if longer[i + 1..] == shorter[i..] {
            return if b.len() > a.len() {
                format!("adding row {} to {label}", i + 1)
            } else {
                format!("removing row {} from {label}", i + 1)
            };
        }
    }
    format!("{label} from {} to {}", rows_text(a.len()), rows_text(b.len()))
}

/// A change between two values of the table, as the Inspector's Changes list says it.
pub fn describe(before: &str, after: &str) -> (String, String) {
    let (a, b) = (records::split(before), records::split(after));
    if a.len() != b.len() {
        return (rows_text(a.len()), rows_text(b.len()));
    }
    let show = |v: &str| if v.is_empty() { "(empty)".to_owned() } else { v.to_owned() };
    for i in 0..a.len() {
        if a[i] != b[i] {
            return (format!("row {}: {}", i + 1, show(&a[i])), show(&b[i]));
        }
    }
    (rows_text(a.len()), rows_text(b.len()))
}

/// Every row's problems and the table's own.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Validation {
    /// Each row's problems joined by line breaks, `None` when it has none.
    pub rows: Vec<Option<String>>,
    /// The table's problem: its first bad row's, and how many more; or the row limit passed.
    pub table: Option<String>,
}

/// Checks every row (a repeat needs them all).
pub fn validate(list: &RecordList, rows: &[String], env: &dyn Lookup) -> Validation {
    let fields: Vec<RecordFields> = rows.iter().map(|r| records::parse(list, r)).collect();
    let repeats = records::repeats(list, &fields);
    let mut out = Vec::with_capacity(rows.len());
    let mut first: Option<String> = None;
    let mut bad = 0;
    for (i, f) in fields.iter().enumerate() {
        let mut problems = records::problems(list, f, env);
        if let Some(r) = repeats[i] {
            problems.push(format!(
                "Same {} as row {}: {} uses the first.",
                records::unique_labels(list),
                r + 1,
                list.def.extension
            ));
        }
        if problems.is_empty() {
            out.push(None);
            continue;
        }
        bad += 1;
        if first.is_none() {
            first = Some(format!("Row {}: {}", i + 1, problems[0]));
        }
        out.push(Some(problems.join("\n")));
    }
    let table = match list.max_rows {
        Some(max) if rows.len() > max => Some(format!(
            "{}; {} reads the first {max}.{}",
            rows_text(rows.len()),
            list.def.extension,
            first.as_deref().map_or(String::new(), |f| format!(" {f}"))
        )),
        _ => match bad {
            0 => None,
            1 => first,
            n => first.map(|f| format!("{f} ({} more row{} with problems)", n - 1, if n == 2 { "" } else { "s" })),
        },
    };
    Validation { rows: out, table }
}

/// Whether a filter finds the table by a column (a display column's label, or a shown column's name).
pub fn matches_more(list: &RecordList, query: &str) -> bool {
    let q: String = query.chars().map(lower_char).collect();
    let has = |s: &str| s.chars().map(lower_char).collect::<String>().contains(&q);
    list.display_columns().iter().any(|&c| has(&list.display_def(c).label))
        || list.columns.iter().any(|c| !c.hidden && has(&c.name))
}

/// A cell's name for assistive tech: "{column} row {n}" (1-based).
pub fn accessible_name(list: &RecordList, column: DisplayColumn, row: usize) -> String {
    format!("{} row {row}", list.display_def(column).label)
}

/// A column header's tooltip (AP-TBL-37): the manifest's description (or the label), then where it is stored and what
/// empty means.
pub fn column_tip(list: &RecordList, column: DisplayColumn) -> String {
    let def = list.display_def(column);
    let mut tip = if def.description.is_empty() { def.label.clone() } else { def.description.clone() };
    match column {
        DisplayColumn::Combine(g) => {
            let names: Vec<&str> = list.combines[g].columns.iter().map(|&i| list.columns[i].name.as_str()).collect();
            tip.push_str(&format!(
                "\n\nStored as the {} fields of each {} row; a choice sets them together.",
                names.join(" and "),
                list.def.key
            ));
        }
        DisplayColumn::Column(i) => {
            let c = &list.columns[i];
            tip.push_str(&format!("\n\nStored as the {} field of each {} row.", c.name, list.def.key));
            if !c.prefix.is_empty() {
                tip.push_str(&format!(" Written as {}<value>.", c.prefix));
            }
            if !c.def.default.is_empty() {
                tip.push_str(&format!("\n\nEmpty means {}.", c.def.default));
            }
            if c.optional {
                tip.push_str("\n\nOptional.");
            }
        }
    }
    tip
}

/// The height the form reserves for a table's row (AP-TBL-57), so jumps to rows below it land.
pub fn reserved_height(rows: usize) -> f32 {
    30.0 + 20.0 + rows.max(1) as f32 * 28.0 + 26.0 + 6.0
}
