//! Finding the grid a section's labels make (C# `Services/KeyGridDetector.cs`, AP-MTX-01), pure: what the Matrix view
//! lays out, with no hint from the deffile. A section is a grid when its keys are one name for the row and one for the
//! column ("Zombie" by "Head fatal").
//!
//! Every label ends in one of a few shared column names (the longest 1 to 3 word ending shared by at least three
//! labels), and what is left in front of it is the row's. A section is a grid only when nearly all its labels fit one,
//! its cells are mostly there, and the cells are one kind of value; anything else stays a list.

use std::collections::{HashMap, HashSet};

use ap_gdf::PropertyDef;
use ap_gdt::edits::{eq_ignore_case, fold_key};

/// At least this many rows.
pub const MIN_ROWS: usize = 3;
/// At least this many columns.
pub const MIN_COLUMNS: usize = 2;
/// At most this many columns.
pub const MAX_COLUMNS: usize = 16;
/// An ending counts as a column name only when this many labels end in it.
pub const MIN_SHARE: usize = 3;
/// At least this many properties, and at least this many cells (rows times columns).
pub const MIN_CELLS: usize = 16;
/// At least this share of the section's labels must land in a cell.
pub const MIN_COVERAGE: f64 = 0.9;
/// At least this share of the cells must hold a key.
pub const MIN_FILL: f64 = 0.75;

/// The longest ending (in words) tried as a column name.
const LONGEST_ENDING: usize = 3;

/// A section laid out as a grid: row names down the side, column names across the top, the property key of each cell.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeyGrid {
    pub section: String,
    pub rows: Vec<String>,
    pub columns: Vec<String>,
    /// Row-major, `rows.len() * columns.len()` cells; a cell no key fills is `None`.
    keys: Vec<Option<String>>,
}

impl KeyGrid {
    /// The key in cell (`row`, `column`); `None` for an empty cell or one outside the grid.
    #[must_use]
    pub fn key(&self, row: usize, column: usize) -> Option<&str> {
        if row >= self.rows.len() || column >= self.columns.len() {
            return None;
        }
        self.keys[row * self.columns.len() + column].as_deref()
    }

    /// Rows times columns.
    #[must_use]
    pub fn cells(&self) -> usize {
        self.rows.len() * self.columns.len()
    }

    /// How many cells hold a key.
    #[must_use]
    pub fn filled(&self) -> usize {
        self.keys.iter().flatten().count()
    }
}

/// The grid `section`'s `props` make, or `None` when they make none (the section stays a list). Vector components
/// are already one row each and are ignored.
#[must_use]
pub fn detect(section: &str, props: &[PropertyDef]) -> Option<KeyGrid> {
    let props: Vec<&PropertyDef> = props.iter().filter(|p| p.vector_key.is_none()).collect();
    if props.len() < MIN_CELLS {
        return None;
    }
    if props.iter().any(|p| p.kind != props[0].kind) {
        return None;
    }
    let words: Vec<Vec<&str>> = props.iter().map(|p| p.label.split(' ').filter(|w| !w.is_empty()).collect()).collect();

    let mut best: Option<KeyGrid> = None;
    let mut best_score = 0.0;
    for longest in 1..=LONGEST_ENDING {
        if let Some((grid, score)) = try_detect(section, &props, &words, longest)
            && score > best_score + 1e-9
        {
            best = Some(grid);
            best_score = score;
        }
    }
    best
}

fn ending(words: &[&str], len: usize) -> String {
    words[words.len() - len..].join(" ")
}

fn try_detect(section: &str, props: &[&PropertyDef], words: &[Vec<&str>], longest: usize) -> Option<(KeyGrid, f64)> {
    // How many labels each ending belongs to (once per label), then each label's longest ending shared by enough.
    let mut share: HashMap<String, usize> = HashMap::new();
    for w in words {
        for len in 1..=longest.min(w.len().saturating_sub(1)) {
            *share.entry(fold_key(&ending(w, len)).into_owned()).or_default() += 1;
        }
    }

    let mut row_names: Vec<String> = Vec::new();
    let mut column_names: Vec<String> = Vec::new();
    let mut cells: Vec<(usize, usize, &str)> = Vec::new();
    let mut seen: HashSet<(usize, usize)> = HashSet::new();
    for (i, w) in words.iter().enumerate() {
        let column_len = (1..=longest.min(w.len().saturating_sub(1)))
            .rev()
            .find(|&len| share.get(fold_key(&ending(w, len)).as_ref()).copied().unwrap_or(0) >= MIN_SHARE);
        let Some(column_len) = column_len else { continue };
        let column = ending(w, column_len);
        let row = w[..w.len() - column_len].join(" ");
        let r = index_of(&mut row_names, row);
        let c = index_of(&mut column_names, column);
        if !seen.insert((r, c)) {
            return None;
        }
        cells.push((r, c, &props[i].key));
    }
    if row_names.len() < MIN_ROWS
        || column_names.len() < MIN_COLUMNS
        || column_names.len() > MAX_COLUMNS
        || row_names.len() * column_names.len() < MIN_CELLS
        // A column named only by digits ("1", "2") is a numbered list, not a grid. `is_numeric` also takes the
        // other Unicode number classes where C# `char.IsDigit` takes only decimal digits.
        || column_names.iter().any(|c| c.chars().all(|ch| ch.is_numeric() || ch == ' '))
    {
        return None;
    }
    #[allow(clippy::cast_precision_loss, reason = "counts of a few hundred at most")]
    let (coverage, fill) =
        (cells.len() as f64 / props.len() as f64, cells.len() as f64 / (row_names.len() * column_names.len()) as f64);
    if coverage < MIN_COVERAGE || fill < MIN_FILL {
        return None;
    }

    let mut keys = vec![None; row_names.len() * column_names.len()];
    for (r, c, key) in cells {
        keys[r * column_names.len() + c] = Some(key.to_owned());
    }
    let grid = KeyGrid { section: section.to_owned(), rows: row_names, columns: column_names, keys };
    Some((grid, coverage * fill))
}

/// The index of `name` ignoring case, adding it (as first spelled) when it's new.
fn index_of(names: &mut Vec<String>, name: String) -> usize {
    match names.iter().position(|n| eq_ignore_case(n, &name)) {
        Some(at) => at,
        None => {
            names.push(name);
            names.len() - 1
        }
    }
}

#[cfg(test)]
mod tests;
