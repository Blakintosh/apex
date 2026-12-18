//! Compare's rules, pure over the store (AP-CMP-01..09, AP-DOCK-03..08): which rows a diff has and in what order, each
//! asset's effective value per row and whether it inherits it, which cells differ, the columns' difference counts,
//! the add-a-column search, the shared column width, and ◀'s write into the base.
//!
//! Fixed from 0.4.4:
//! - Values are read from the store when the diff is built, so an edit or undo on an ancestor shows at once; 0.4.4
//!   cached each asset's inherited values and never cleared the cache on refresh (AP-CMP-07).
//! - ◀ copies the value the base should end up with, not a key it should hold: when the value is what the base reads
//!   without the key (its parent chain's value, or the default), the base's own key goes and it inherits again. 0.4.4
//!   always wrote the effective value as an explicit key, so taking a parent's value pinned it in the child
//!   (AP-CMP-05). The same holds for an extension field and a whole record table.

use std::collections::HashSet;
use std::sync::Arc;

use ap_ext::manifest::{Field, Item, RecordList};
use ap_ext::registry::ExtensionSchema;
use ap_gdf::{AssetSchema, PropertyKind};
use ap_gdt::edits::{eq_ignore_case, fold_key};
use ap_model::history::PropertyChange;
use ap_model::query::{group_thousands, values_equal};
use ap_model::record::{RecordId, Timestamp};
use ap_model::store::AssetStore;

/// Most assets the add-a-column search lists.
pub const ADD_CAP: usize = 50;
/// The column width's bounds (AP-DOCK-08).
pub const MIN_WIDTH: f32 = 200.;
pub const MAX_WIDTH: f32 = 420.;
/// The property column.
pub const PROPERTY_WIDTH: f32 = 226.;

pub const EMPTY: &str = "These assets match on every compared property.";
pub const FOOTER: &str = "Use ◀ to copy a value into the base asset. Ctrl+Z undoes it.";
pub const INHERITED_TIP: &str = "Inherited from the parent chain or the default";
pub const ADD_PLACEHOLDER: &str = "Add an asset to compare";

/// The alert when an asset has nothing to compare against (AP-CMP-01).
pub fn no_others(type_name: &str) -> String {
    format!("There are no other {type_name} assets loaded to compare against.")
}

/// A column's caption: "1 difference", "12 differences" (AP-CMP-04).
pub fn diff_text(n: usize) -> String {
    if n == 1 { "1 difference".to_owned() } else { format!("{} differences", group_thousands(n)) }
}

/// The width the base and every compared column share: the room after the property column split among them, less
/// a gap, within 200–420 px; past that the columns scroll (AP-DOCK-08). `room` is the grid's scrolling width (0
/// before it has been drawn).
pub fn column_width(room: f32, columns: usize) -> f32 {
    if room <= 0. {
        return 240.;
    }
    (room / columns.max(1) as f32 - 24.).clamp(MIN_WIDTH, MAX_WIDTH)
}

/// Where an extension row's value lives: its extension and its field or table.
#[derive(Clone, Debug)]
pub enum ExtRow {
    Field { extension: String, field: Field },
    List { extension: String, list: RecordList },
}

impl ExtRow {
    fn item(&self) -> Item<'_> {
        match self {
            ExtRow::Field { field, .. } => Item::Field(field),
            ExtRow::List { list, .. } => Item::List(list),
        }
    }

    fn extension(&self) -> &str {
        match self {
            ExtRow::Field { extension, .. } | ExtRow::List { extension, .. } => extension,
        }
    }
}

/// One compared key: what it is and where its value comes from.
#[derive(Clone, Debug)]
pub struct Key {
    pub key: String,
    pub label: String,
    pub kind: PropertyKind,
    pub ext: Option<ExtRow>,
}

/// A value as the game sees it, and whether the asset doesn't set it itself.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Value {
    pub value: String,
    pub inherited: bool,
}

/// One row of the diff.
#[derive(Clone, Debug)]
pub struct Row {
    /// Index into the keys.
    pub key: usize,
    pub base: Value,
    /// Per column: its value and whether it differs from the base's.
    pub cells: Vec<(Value, bool)>,
}

/// The keys a diff compares, in order (AP-CMP-09): the schema's, then any other key the base holds or inherits, then
/// the columns' own and inherited keys, then the extensions' fields and tables.
pub fn keys(store: &AssetStore, schema: Option<&AssetSchema>, extensions: &[ExtensionSchema], assets: &[RecordId]) -> Vec<Key> {
    let mut seen: HashSet<String> = HashSet::new();
    let mut out = Vec::new();
    let mut push = |key: &str, label: String, kind: PropertyKind, ext: Option<ExtRow>, out: &mut Vec<Key>| {
        if seen.insert(fold_key(key).into_owned()) {
            out.push(Key { key: key.to_owned(), label, kind, ext });
        }
    };
    if let Some(schema) = schema {
        for def in &schema.properties {
            let label = if def.label.is_empty() { crate::editor::form::prettify(&def.key) } else { def.label.clone() };
            push(&def.key, label, def.kind, None, &mut out);
        }
    }
    for &id in assets {
        let mut chain = vec![id];
        chain.extend(store.ancestors(id));
        for a in chain {
            for (k, _) in store.values(a).iter() {
                push(k, k.to_owned(), PropertyKind::Text, None, &mut out);
            }
        }
    }
    for s in extensions {
        for section in &s.sections {
            for item in section.items() {
                let ext = match item {
                    Item::Field(f) => ExtRow::Field { extension: s.id().to_owned(), field: f.clone() },
                    Item::List(l) => ExtRow::List { extension: s.id().to_owned(), list: l.clone() },
                };
                let def = item.def();
                push(&def.key, def.label.clone(), def.kind, Some(ext), &mut out);
            }
        }
    }
    out
}

/// `id`'s value of `key` (AP-CMP-02): its own, else the nearest ancestor's (cycle-safe), else the default; an
/// extension row reads the asset's block, then its ancestors' (a table whole, from the nearest with rows).
pub fn value_of(store: &AssetStore, id: RecordId, key: &Key) -> Value {
    if let Some(ext) = &key.ext {
        let (value, inherited) = ap_ext::asset::effective(store, id, ext.extension(), ext.item());
        return Value { value, inherited };
    }
    if let Some(own) = store.value(id, &key.key) {
        return Value { value: own.to_owned(), inherited: false };
    }
    Value { value: store.unowned_value(id, &key.key).to_owned(), inherited: true }
}

/// A value as compare shows it: a switch On/Off, a table's rows joined by " | ", anything else as stored.
pub fn shown(key: &Key, value: &str) -> String {
    if matches!(key.ext, Some(ExtRow::List { .. })) {
        return ap_ext::records::split(value).join(" | ");
    }
    match key.kind {
        PropertyKind::Toggle => if value == "1" { "On" } else { "Off" }.to_owned(),
        _ => value.to_owned(),
    }
}

/// The diff's rows and each column's difference count (AP-CMP-02, -04). With `diff_only`, rows equal in every column
/// are left out.
pub fn rows(store: &AssetStore, keys: &[Key], base: RecordId, columns: &[RecordId], diff_only: bool) -> (Vec<Row>, Vec<usize>) {
    let mut counts = vec![0; columns.len()];
    let mut out = Vec::new();
    for (k, key) in keys.iter().enumerate() {
        let b = value_of(store, base, key);
        let mut any = false;
        let cells: Vec<(Value, bool)> = columns
            .iter()
            .enumerate()
            .map(|(i, &c)| {
                let v = value_of(store, c, key);
                let differs = !values_equal(&b.value, &v.value);
                if differs {
                    counts[i] += 1;
                    any = true;
                }
                (v, differs)
            })
            .collect();
        if diff_only && !any {
            continue;
        }
        out.push(Row { key: k, base: b, cells });
    }
    (out, counts)
}

/// The add-a-column search (AP-CMP-03, AP-DOCK-05): assets whose name holds every typed word (ignoring case), not
/// already shown, at most 50 taken in `candidates` order; then names starting with the first word first, shorter
/// names first, then by name.
pub fn add_matches(store: &AssetStore, candidates: &[RecordId], used: &HashSet<RecordId>, typed: &str) -> Vec<RecordId> {
    let words: Vec<String> = typed.split_whitespace().map(str::to_lowercase).collect();
    let Some(first) = words.first() else { return Vec::new() };
    let mut found: Vec<RecordId> = Vec::new();
    for &id in candidates {
        if used.contains(&id) {
            continue;
        }
        let name = store.record(id).name().to_lowercase();
        if words.iter().all(|w| name.contains(w.as_str())) {
            found.push(id);
            if found.len() == ADD_CAP {
                break;
            }
        }
    }
    found.sort_by(|&a, &b| {
        let (x, y) = (store.record(a).name(), store.record(b).name());
        let (px, py) = (x.to_lowercase().starts_with(first.as_str()), y.to_lowercase().starts_with(first.as_str()));
        py.cmp(&px).then(x.len().cmp(&y.len())).then_with(|| ap_gdf::ci::cmp_ignore_case(x, y))
    });
    found
}

/// Every other asset of `base`'s type, by name: what compare can add.
pub fn candidates(store: &AssetStore, base: RecordId) -> Vec<RecordId> {
    let t = store.record(base).type_name();
    let mut out: Vec<RecordId> =
        store.records().filter(|(id, r)| *id != base && eq_ignore_case(r.type_name(), t)).map(|(id, _)| id).collect();
    out.sort_by(|&a, &b| ap_gdf::ci::cmp_ignore_case(store.record(a).name(), store.record(b).name()));
    out
}

/// An Explorer selection compared (AP-DOCK-02, AP-CMP-08): two or more assets, none of them stock. The first is the
/// base; the others of its type are the columns, in selection order. `None` when compare doesn't open (one asset,
/// or a stock asset), as the C# returns without opening.
pub fn explorer_pick(store: &AssetStore, ids: &[RecordId]) -> Option<(RecordId, Vec<RecordId>)> {
    let (&base, rest) = ids.split_first()?;
    if ids.len() < 2 || ids.iter().any(|&id| store.is_stock(id)) {
        return None;
    }
    let t = store.record(base).type_name();
    let columns = rest
        .iter()
        .copied()
        .filter(|&id| id != base && eq_ignore_case(store.record(id).type_name(), t))
        .collect();
    Some((base, columns))
}

/// ✕ on a column (AP-DOCK-06): drops it. `false` when it was the last one, which closes compare instead.
pub fn drop_column(columns: &mut Vec<RecordId>, id: RecordId) -> bool {
    if columns.len() <= 1 {
        return false;
    }
    columns.retain(|&c| c != id);
    true
}

/// ◀: makes the base read `value` for `key`, as one undo step on its history (AP-CMP-05, -06). A value the base reads
/// without its own key (its parent chain's or the default) takes the key away instead of copying it. Returns the
/// changes recorded (none when the base already reads it).
pub fn take(
    store: &mut AssetStore,
    extensions: &Arc<Vec<ExtensionSchema>>,
    base: RecordId,
    key: &Key,
    value: &str,
    now: Timestamp,
) -> Vec<PropertyChange> {
    match &key.ext {
        None => {
            let write =
                if values_equal(store.unowned_value(base, &key.key), value) { None } else { Some(value.to_owned()) };
            if store.value(base, &key.key) == write.as_deref() {
                return Vec::new();
            }
            store.apply_step(base, &[(key.key.clone(), write)], None, now)
        }
        Some(ext) => {
            let read = ap_ext::AssetExtensions::read(store, base, extensions.clone());
            let Some((i, item)) = read.item(&key.key) else { return Vec::new() };
            let block = &read.blocks[i];
            let reinherits = value == block.unowned(item.def());
            let writes = match ext {
                ExtRow::Field { .. } => vec![(key.key.clone(), (!reinherits).then(|| value.to_owned()))],
                ExtRow::List { list, .. } => {
                    let rows = if reinherits { Vec::new() } else { ap_ext::records::split(value) };
                    ap_ext::asset::record_writes(&block.own, list, &rows)
                }
            };
            store.apply_extension_step(base, ext.extension(), &writes, false, None, now).unwrap_or_default()
        }
    }
}

/// The status after Ctrl+Z / Ctrl+Y on the base (AP-UNDO-18, AP-DOCK-09): "Undid 2 values on gun".
pub fn history_status(undo: bool, values: usize, base: &str) -> String {
    format!("{} {values} value{} on {base}", if undo { "Undid" } else { "Redid" }, if values == 1 { "" } else { "s" })
}

#[cfg(test)]
#[path = "model_tests.rs"]
mod tests;
