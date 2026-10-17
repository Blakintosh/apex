//! Table mode's rules, pure (AP-TBL-01..21): which assets a table holds, the columns it opens with, their widths and
//! header text, sorting, the column picker's list, the select-all box, and the words of the notice, summary, bulk bar
//! and status lines.
//!
//! Fixed from 0.4.4: a cell shows (and sorts by) what the asset's value is, its own else its parent chain's else the
//! default, dimmed when inherited. 0.4.4 read the asset's own value else the schema default, so every derived asset
//! showed defaults where it inherited something else, and the opening columns and the sort followed those defaults.

use std::collections::HashSet;

use ap_gdf::{PropertyDef, PropertyKind};
use ap_model::query::{group_thousands, values_equal};
use ap_model::record::RecordId;
use ap_model::store::AssetStore;

/// Rows beyond this are left out (the notice says so).
pub const ROW_CAP: usize = 400;
/// How many columns a new table opens with.
pub const DEFAULT_COLUMNS: usize = 8;
/// The most rows the column picker lists.
pub const PICKER_CAP: usize = 200;
/// The asset column (checkbox, type dot, name).
pub const ASSET_WIDTH: f32 = 250.;
pub const ROW_HEIGHT: f32 = 32.;
pub const HEADER_HEIGHT: f32 = 38.;

/// The assets a table holds and what it left out.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Pick {
    pub type_name: String,
    /// In match order, at most [`ROW_CAP`].
    pub rows: Vec<RecordId>,
    /// How many assets of the type matched.
    pub total: usize,
    /// The matches held other types too.
    pub other_types: bool,
}

/// One type per table (AP-TBL-02): the most common among `matches` (a tie goes to the type met first), rows in match
/// order up to the cap. `None` with no matches.
pub fn pick(store: &AssetStore, matches: &[RecordId]) -> Option<Pick> {
    let mut counts: Vec<(String, usize)> = Vec::new();
    for &id in matches {
        let t = store.record(id).type_name();
        match counts.iter_mut().find(|(n, _)| n == t) {
            Some(c) => c.1 += 1,
            None => counts.push((t.to_owned(), 1)),
        }
    }
    let mut best: Option<&(String, usize)> = None;
    for c in &counts {
        if best.is_none_or(|b| c.1 > b.1) {
            best = Some(c);
        }
    }
    let (type_name, total) = best.cloned()?;
    let rows = matches.iter().copied().filter(|&id| store.record(id).type_name() == type_name).take(ROW_CAP).collect();
    Some(Pick { type_name, rows, total, other_types: counts.len() > 1 })
}

/// What the status says while a table waits for the filter's scan (AP-TBL-03).
pub const WAITING: &str = "The table opens when the current filter finishes scanning";

/// What a table with no assets says (AP-TBL-01).
pub const NO_MATCHES: &str = "No assets match the current query, so there's nothing to open as a table.";

/// The band under the header saying what the table left out (AP-TBL-05); `None` when it left nothing out.
pub fn notice(rows: usize, total: usize, type_name: &str, other_types: bool) -> Option<String> {
    let (n, m) = (group_thousands(rows), group_thousands(total));
    match (total > rows, other_types) {
        (true, true) => Some(format!(
            "Showing the first {n} of {m} {type_name} assets; other asset types are left out. Narrow the Explorer filter to reach the rest."
        )),
        (true, false) => {
            Some(format!("Showing the first {n} of {m} {type_name} assets. Narrow the Explorer filter to reach the rest."))
        }
        (false, true) => Some(format!("Showing only the {type_name} assets: a table holds one asset type.")),
        (false, false) => None,
    }
}

/// "12 weapon assets · 8 columns" (AP-TBL-06).
pub fn summary(rows: usize, type_name: &str, columns: usize) -> String {
    format!(
        "{} {type_name} asset{} · {columns} column{}",
        group_thousands(rows),
        if rows == 1 { "" } else { "s" },
        if columns == 1 { "" } else { "s" }
    )
}

/// A column's width by its kind (AP-TBL-09).
pub fn width_of(def: &PropertyDef) -> f32 {
    match def.kind {
        PropertyKind::Toggle => 104.,
        PropertyKind::Number => 150.,
        PropertyKind::Choice => 168.,
        _ => 232.,
    }
}

/// Whether the header shows the key under the label: only when the label isn't the key again (ignoring spaces,
/// underscores and case) (AP-TBL-10).
pub fn shows_key(def: &PropertyDef) -> bool {
    let norm = |s: &str| s.chars().filter(|c| *c != ' ' && *c != '_').flat_map(char::to_lowercase).collect::<String>();
    norm(&def.label) != norm(&def.key)
}

/// A header's tooltip: the key, the description, and where an extension's value is saved.
pub fn column_tip(def: &PropertyDef) -> String {
    let mut tip = if def.description.is_empty() { def.key.clone() } else { format!("{}\n\n{}", def.key, def.description) };
    if !def.extension.is_empty() {
        tip.push_str(&format!("\n\nFrom the {} extension: saved in the .gdtx beside the GDT.", def.extension));
    }
    tip
}

/// The columns a table opens with (AP-TBL-07): up to eight default-visible, non-extension properties whose values
/// differ across the rows, in form order, topped up with the first such properties; a one-row table takes the first
/// eight. `value(row, def)` is a row's value of a property.
pub fn initial_columns(defs: &[PropertyDef], rows: usize, value: &dyn Fn(usize, &PropertyDef) -> String) -> Vec<usize> {
    let candidates: Vec<usize> =
        (0..defs.len()).filter(|&i| defs[i].default_visible && defs[i].extension.is_empty()).collect();
    let mut picked = Vec::new();
    if rows > 1 {
        for &i in &candidates {
            let first = value(0, &defs[i]);
            if (1..rows).any(|r| !values_equal(&value(r, &defs[i]), &first)) {
                picked.push(i);
                if picked.len() == DEFAULT_COLUMNS {
                    return picked;
                }
            }
        }
    }
    for &i in &candidates {
        if picked.len() == DEFAULT_COLUMNS {
            break;
        }
        if !picked.contains(&i) {
            picked.push(i);
        }
    }
    picked
}

/// The rows (indices into `values`/`names`) in sort order (AP-TBL-11): numbers and switches as numbers with anything
/// unreadable lowest, the rest ignoring case; ties by asset name; `descending` reverses the whole order.
pub fn sorted(values: &[String], names: &[&str], numeric: bool, descending: bool) -> Vec<usize> {
    let mut order: Vec<usize> = (0..values.len()).collect();
    let number = |s: &str| ap_model::validate::parse_number(s).filter(|n| !n.is_nan()).unwrap_or(f64::MIN);
    order.sort_by(|&a, &b| {
        let c = if numeric {
            number(&values[a]).total_cmp(&number(&values[b]))
        } else {
            ap_gdf::ci::cmp_ignore_case(&values[a], &values[b])
        };
        let c = c.then_with(|| ap_gdf::ci::cmp_ignore_case(names[a], names[b]));
        if descending { c.reverse() } else { c }
    });
    order
}

/// Whether a column sorts as numbers.
pub fn sorts_numerically(def: &PropertyDef) -> bool {
    matches!(def.kind, PropertyKind::Number | PropertyKind::Toggle)
}

/// "▲" / "▼" on the sorted column.
pub fn sort_glyph(descending: bool) -> &'static str {
    if descending { "▼" } else { "▲" }
}

/// The column picker's rows (AP-TBL-12): the properties whose label or key contains `query` (ignoring case), the
/// shown ones first, at most [`PICKER_CAP`].
pub fn picker_rows(defs: &[PropertyDef], shown: &HashSet<usize>, query: &str) -> Vec<usize> {
    let q = query.trim().to_lowercase();
    let matches = |d: &PropertyDef| q.is_empty() || d.label.to_lowercase().contains(&q) || d.key.to_lowercase().contains(&q);
    let mut rows: Vec<usize> = (0..defs.len()).filter(|&i| matches(&defs[i])).collect();
    rows.sort_by_key(|i| !shown.contains(i));
    rows.truncate(PICKER_CAP);
    rows
}

/// The select-all box: `Some(false)` none, `Some(true)` all, `None` some (AP-TBL-14).
pub fn all_selected(selected: usize, rows: usize) -> Option<bool> {
    match selected {
        0 => Some(false),
        n if n == rows => Some(true),
        _ => None,
    }
}

/// What a click on the select-all box does: select every row, unless all are selected (then none). Some selected
/// selects all, as a spreadsheet's does.
pub fn select_all_target(selected: usize, rows: usize) -> bool {
    selected < rows || rows == 0
}

/// Why Apply can't run now, or `None` (AP-TBL-16).
pub fn apply_blocked(selected: usize, column_picked: bool, problem: bool) -> Option<&'static str> {
    if selected == 0 {
        Some("Select rows first")
    } else if !column_picked {
        Some("Pick a column first")
    } else if problem {
        Some("The value has a problem: see ⚠")
    } else {
        None
    }
}

/// The bulk bar's column once the shown columns change (AP-TBL-13): it stays when still shown, else falls back to the
/// first shown column.
pub fn bulk_column_after(shown: &[usize], bulk: Option<usize>) -> Option<usize> {
    match bulk {
        Some(c) if shown.contains(&c) => Some(c),
        _ => shown.first().copied(),
    }
}

/// What an extension cell writes for `value` (AP-TBL-19): the value, or `None` to remove the key when the block didn't
/// hold it when the session began and the value is its unowned default.
pub fn extension_write(held: bool, value: &str, unowned: &str) -> Option<String> {
    (held || value != unowned).then(|| value.to_owned())
}

/// The bulk bar with nothing selected (AP-TBL-15).
pub const BULK_HINT: &str = "Select rows to set one value on all of them.";

/// Apply's label (AP-TBL-16).
pub fn apply_label(selected: usize) -> String {
    match selected {
        0 => "Apply".to_owned(),
        1 => "Apply to 1 asset".to_owned(),
        n => format!("Apply to {} assets", group_thousands(n)),
    }
}

fn shown(value: &str) -> &str {
    if value.is_empty() { "(empty)" } else { value }
}

/// The status after a bulk apply that changed `n` assets (AP-TBL-17); `undo` is Undo's key.
pub fn applied_status(label: &str, value: &str, n: usize, undo: &str) -> String {
    format!(
        "{label} set to {} on {} asset{} · {undo} undoes it",
        shown(value),
        group_thousands(n),
        if n == 1 { "" } else { "s" }
    )
}

/// The undo text of a bulk apply: the status without its hint.
pub fn applied_text(label: &str, value: &str, n: usize) -> String {
    format!("{label} set to {} on {} asset{}", shown(value), group_thousands(n), if n == 1 { "" } else { "s" })
}

/// The status when every selected asset already had the value.
pub fn already_status(selected: usize, label: &str, value: &str) -> String {
    format!("All {} selected assets already have {label} set to {}", group_thousands(selected), shown(value))
}

/// A cell edit's undo text (AP-TBL-18).
pub fn cell_text(label: &str, asset: &str) -> String {
    format!("{label} on {asset}")
}

/// The status after the table's Ctrl+Z / Ctrl+Y (AP-TBL-20).
pub fn history_status(undo: bool, text: &str) -> String {
    format!("{}: {text}", if undo { "Undid" } else { "Redid" })
}

/// The columns of a type without a schema: every key its rows hold, sorted ignoring case, as text (AP-TBL-08).
pub fn raw_columns(keys: impl IntoIterator<Item = String>) -> Vec<PropertyDef> {
    let mut keys: Vec<String> = keys.into_iter().collect();
    keys.sort_by(|a, b| ap_gdf::ci::cmp_ignore_case(a, b));
    keys.dedup_by(|a, b| ap_gdt::edits::eq_ignore_case(a, b));
    keys.into_iter().map(|k| PropertyDef::new(&k, &k, "Properties", PropertyKind::Text, "Raw GDT property.")).collect()
}

#[cfg(test)]
#[path = "model_tests.rs"]
mod tests;
