//! An asset's extensions as the editor shows and edits them (the model half of C#
//! `AssetEditorViewModel.Extensions`, `MainViewModel.Extensions` and `CompareViewModel.EffectiveExtension`; AP-EXT-07
//! to 17): values from the asset's block in its GDT's `.gdtx` (ap-model's store), inherited from the nearest ancestor's
//! block wherever its GDT is, else the manifest default; the switch and the `visibleWhen` rules; the edits written back
//! with the C#'s rules (a value brought back to what it inherits drops its copy); the export; the simulator's values.
//!
//! [`AssetExtensions`] is a snapshot read from the store; read it again after an edit (it is cheap: one asset's blocks
//! and its parents').

use std::sync::Arc;

use ap_gdf::PropertyDef;
use ap_gdf::ci::eq_ignore_case;
use ap_model::history::{BatchId, PropertyChange};
use ap_model::record::{RecordId, Timestamp, Values};
use ap_model::store::{AssetStore, EditOutcome, ExtensionWrite};
use ap_model::validate::{Lookup, check};

use crate::manifest::{Item, Manifest, RecordList, Section};
use crate::registry::ExtensionSchema;
use crate::rule::truthy;
use crate::sim::SimulatorRequest;
use crate::{export, parts, records, table};

/// A block's rows of `list`, joined; `None` when it has none of its keys. A table is inherited whole: an asset with any
/// row of its own has exactly its own rows.
pub fn own_rows(values: &Values, list: &RecordList) -> Option<String> {
    let rows = records::rows(values.iter(), list);
    (!rows.is_empty()).then(|| records::join(rows.iter().map(|r| r.value.as_str())))
}

/// The block's values when the session began (its current values with this session's changes taken back).
pub fn baseline(store: &AssetStore, id: RecordId, extension: &str) -> Values {
    let mut values = store.extension_values(id, extension);
    for (ext, change) in store.extension_changes(id) {
        if !eq_ignore_case(&ext, extension) {
            continue;
        }
        match change.was {
            Some(was) => values.insert(change.key, was),
            None => {
                values.remove(&change.key);
            }
        }
    }
    values
}

/// Each key's value on the nearest ancestor whose block has it; a record list (under its `wtKick#` key) is the nearest
/// ancestor's whole table. Reads only the blocks of the assets on the chain.
pub fn inherited(store: &AssetStore, id: RecordId, schema: &ExtensionSchema) -> Values {
    let mut values = Values::new();
    for a in store.ancestors(id) {
        let block = store.extension_values(a, schema.id());
        for (k, v) in block.iter() {
            if !values.contains_key(k) {
                values.insert(k, v.clone());
            }
        }
        for list in schema.records() {
            if !values.contains_key(&list.def.key)
                && let Some(rows) = own_rows(&block, list)
            {
                values.insert(list.def.key.as_str(), rows);
            }
        }
    }
    values
}

/// One extension on one asset: its own values, what it inherits, and what it held when the session began.
#[derive(Debug, Clone)]
pub struct Block {
    pub own: Values,
    pub inherited: Values,
    pub baseline: Values,
}

impl Block {
    /// What a key the block doesn't hold reads as: inherited, else the manifest's default.
    pub fn unowned(&self, def: &PropertyDef) -> String {
        self.inherited.get(&def.key).cloned().unwrap_or_else(|| def.default.clone())
    }

    /// The row's own value (a table's own rows joined); `None` when it holds none.
    pub fn own(&self, item: Item<'_>) -> Option<String> {
        match item {
            Item::Field(f) => self.own.get(&f.def.key).cloned(),
            Item::List(l) => own_rows(&self.own, l),
        }
    }

    /// What the row shows: its own value, else what it inherits, else the default.
    pub fn value(&self, item: Item<'_>) -> String {
        self.own(item).unwrap_or_else(|| self.unowned(item.def()))
    }

    /// The row's inherited value (its ↑ and dim mark); `None` when no ancestor sets it.
    pub fn parent_value(&self, item: Item<'_>) -> Option<&str> {
        self.inherited.get(item.key()).map(String::as_str)
    }

    /// The row's value when the session began: the block's then, else what it inherits, else the default.
    pub fn baseline_value(&self, item: Item<'_>) -> String {
        let then = match item {
            Item::Field(f) => self.baseline.get(&f.def.key).cloned(),
            Item::List(l) => own_rows(&self.baseline, l),
        };
        then.unwrap_or_else(|| self.unowned(item.def()))
    }

    /// Whether the block holds the row (any of a table's keys).
    pub fn holds(&self, item: Item<'_>) -> bool {
        self.own(item).is_some()
    }

    fn held_at_start(&self, item: Item<'_>) -> bool {
        match item {
            Item::Field(f) => self.baseline.contains_key(&f.def.key),
            Item::List(l) => own_rows(&self.baseline, l).is_some(),
        }
    }
}

/// Whether each section and row of one extension shows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Visibility {
    /// On for the asset (its switch, own or inherited); true with no switch.
    pub on: bool,
    /// Per section: whether it shows, and per row (in [`Section::items`] order) whether the row shows.
    pub sections: Vec<(bool, Vec<bool>)>,
}

/// An asset's extensions, read from the store.
#[derive(Debug, Clone)]
pub struct AssetExtensions {
    pub record: RecordId,
    pub schemas: Arc<Vec<ExtensionSchema>>,
    pub blocks: Vec<Block>,
}

impl AssetExtensions {
    /// Reads `id`'s blocks and its parents' for each of `schemas` (from [`crate::Registry::for_type`]).
    pub fn read(store: &AssetStore, id: RecordId, schemas: Arc<Vec<ExtensionSchema>>) -> Self {
        let blocks = schemas
            .iter()
            .map(|s| Block {
                own: store.extension_values(id, s.id()),
                inherited: inherited(store, id, s),
                baseline: baseline(store, id, s.id()),
            })
            .collect();
        AssetExtensions { record: id, schemas, blocks }
    }

    pub fn is_empty(&self) -> bool {
        self.schemas.is_empty()
    }

    /// The schema index of extension `id`.
    pub fn index_of(&self, id: &str) -> Option<usize> {
        self.schemas.iter().position(|s| eq_ignore_case(s.id(), id))
    }

    /// The row whose key is `key` (a field's key or a table's pattern), with its schema index.
    pub fn item(&self, key: &str) -> Option<(usize, Item<'_>)> {
        for (i, s) in self.schemas.iter().enumerate() {
            for section in &s.sections {
                if let Some(item) = section.items().into_iter().find(|it| eq_ignore_case(it.key(), key)) {
                    return Some((i, item));
                }
            }
        }
        None
    }

    /// A rule's key: a row's value (any extension's on this asset), or a record list's numbered key (that row of its
    /// table); `None` for a key no row has.
    pub fn rule_value(&self, key: &str) -> Option<String> {
        if let Some((i, item)) = self.item(key) {
            return Some(self.blocks[i].value(item));
        }
        for (i, s) in self.schemas.iter().enumerate() {
            for list in s.records() {
                if let Some(n) = list.number_of(key) {
                    let rows = records::split(&self.blocks[i].value(Item::List(list)));
                    return usize::try_from(n).ok().filter(|&n| n >= 1).and_then(|n| rows.get(n - 1).cloned());
                }
            }
        }
        None
    }

    /// Whether extension `i` is on for the asset: its switch's value (own, else inherited, else the default).
    pub fn is_on(&self, i: usize) -> bool {
        match self.schemas[i].enabled_by() {
            None => true,
            Some(flag) => truthy(&self.rule_value(flag).unwrap_or_default()),
        }
    }

    /// The switch and the rules applied (AP-EXT-06, 07): off hides every row but the switch itself and never touches
    /// a stored value; a section rule hides its rows; a row's rule hides it. A rule reads the extension's own rows.
    pub fn visibility(&self, i: usize) -> Visibility {
        let schema = &self.schemas[i];
        let on = self.is_on(i);
        let value_of = |k: &str| self.rule_value(k);
        let sections = schema
            .sections
            .iter()
            .map(|section| {
                let shown = on && section.rule.as_ref().is_none_or(|r| r.evaluate(&value_of));
                let items = section
                    .items()
                    .into_iter()
                    .map(|item| {
                        let switch = schema.enabled_by().is_some_and(|e| eq_ignore_case(e, item.key()));
                        switch || (shown && item.rule().is_none_or(|r| r.evaluate(&value_of)))
                    })
                    .collect();
                (shown, items)
            })
            .collect();
        Visibility { on, sections }
    }

    /// How many of a section's rows hold a value, own or inherited (a folded section's "2 set").
    pub fn set_count(&self, i: usize, section: &Section) -> usize {
        let block = &self.blocks[i];
        section.items().into_iter().filter(|&it| block.holds(it) || block.inherited.contains_key(it.key())).count()
    }

    /// The extension's values as its export writes them; `None` when it has no export.
    pub fn export_text(&self, i: usize, asset: &str) -> Option<String> {
        let schema = &self.schemas[i];
        let export = schema.manifest.export.as_ref()?;
        let block = &self.blocks[i];
        Some(export::write(
            export,
            asset,
            &schema.sections,
            schema.enabled_by(),
            &|k| block.own.get(k).or_else(|| block.inherited.get(k)).cloned(),
            &|list| own_rows(&block.own, list).or_else(|| block.inherited.get(&list.def.key).cloned()),
        ))
    }

    /// The extensions with an export that are on for this asset (the palette offers each).
    pub fn exports(&self) -> Vec<Arc<Manifest>> {
        (0..self.schemas.len())
            .filter(|&i| self.is_on(i) && self.schemas[i].manifest.export.is_some())
            .map(|i| self.schemas[i].manifest.clone())
            .collect()
    }

    /// What a preview asks a simulator for: one request per extension that names a module and is on for the asset,
    /// with every row's value as the form shows it, in row order; a table as its numbered keys, rows 1..N. Empty when
    /// none is on, so nothing about a module is touched for this asset.
    pub fn simulator_requests(&self) -> Vec<SimulatorRequest> {
        let mut out = Vec::new();
        for (i, schema) in self.schemas.iter().enumerate() {
            if schema.manifest.simulator.is_none() || !self.is_on(i) {
                continue;
            }
            let mut values = Vec::new();
            for section in &schema.sections {
                for item in section.items() {
                    let value = self.blocks[i].value(item);
                    match item {
                        Item::Field(f) => values.push((f.def.key.clone(), value)),
                        Item::List(l) => {
                            for (n, row) in records::split(&value).into_iter().enumerate() {
                                values.push((l.key_of(n + 1), row));
                            }
                        }
                    }
                }
            }
            out.push(SimulatorRequest { extension: schema.manifest.clone(), values });
        }
        out
    }

    /// Prefer the user's provider if available on this asset, then the lowest ID.
    pub fn recoil_request(&self, preferred: Option<&str>) -> Option<SimulatorRequest> {
        self.simulator_requests().into_iter()
            .filter(|r| r.extension.provides_recoil())
            .min_by_key(|r| (preferred != Some(r.extension.id.as_str()), r.extension.id.to_ascii_lowercase()))
    }

    /// An extension with a preview module targets this asset's type (whether or not it is on for the asset).
    pub fn has_simulator_extension(&self) -> bool {
        self.schemas.iter().any(|s| s.manifest.simulator.is_some())
    }

    /// An extension key's value when this asset or an ancestor sets it; `None` when only the default would apply.
    pub fn set_value(&self, extension: &str, key: &str) -> Option<String> {
        let i = self.index_of(extension)?;
        let b = &self.blocks[i];
        b.own.get(key).or_else(|| b.inherited.get(key)).filter(|v| !crate::text::trim(v).is_empty()).cloned()
    }

    /// Problems in the asset's own values, counted as the editor lists them (a field with a bad value is one, a table
    /// with any bad row is one), for the Explorer's ⚠ count. Inherited values aren't the asset's and don't count.
    pub fn count_problems(&self, env: &dyn Lookup) -> usize {
        let mut count = 0;
        for (i, schema) in self.schemas.iter().enumerate() {
            let own = &self.blocks[i].own;
            for f in schema.fields() {
                if let Some(v) = own.get(&f.def.key)
                    && field_problem(f, v, env).is_some()
                {
                    count += 1;
                }
            }
            for list in schema.records() {
                let rows: Vec<String> = records::rows(own.iter(), list).into_iter().map(|r| r.value).collect();
                if !rows.is_empty() && table::validate(list, &rows, env).table.is_some() {
                    count += 1;
                }
            }
        }
        count
    }
}

/// A flat field's problem: a value in parts checks each part, any other field is checked as its kind.
pub fn field_problem(field: &crate::manifest::Field, value: &str, env: &dyn Lookup) -> Option<String> {
    match &field.parts {
        Some(p) => parts::summary(&parts::problems(p, value, env)),
        None => check(&field.def, value, env, false, None),
    }
}

/// Writes a flat field's edit to the asset's block, recorded in its history (Ctrl+Z reaches it). As for a GDT key on a
/// derived asset, a value brought back to what the key reads without it, on a key the block didn't hold when the
/// session began, is dropped rather than kept as a copy: a sidecar holds only what differs.
pub fn write_field(
    store: &mut AssetStore,
    ext: &AssetExtensions,
    key: &str,
    after: &str,
    continuous: bool,
    now: Timestamp,
) -> Result<EditOutcome, String> {
    let Some((i, item)) = ext.item(key) else { return Err(format!("{key} is no extension field of this asset.")) };
    let block = &ext.blocks[i];
    let write = if !block.held_at_start(item) && after == block.unowned(item.def()) { None } else { Some(after) };
    let write = ExtensionWrite { extension: ext.schemas[i].id(), key: item.key(), value: write, default: None };
    store.set_extension_value(ext.record, write, continuous, now)
}

/// What a table's edit did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecordsWritten {
    pub changes: Vec<PropertyChange>,
    /// The table's value now; differs from what was written when a derived asset left with no rows of its own shows
    /// its parent's again (the status line says so: [`inherits_again_status`]).
    pub shown: String,
}

/// A table's edit (`after` is the rows joined): the rows become the list's keys, numbered 1..N in row order, and keys
/// past the last row go. One undo step, which a run of steps in one cell coalesces into. A derived asset brought back
/// to the table it inherits, on a list it held no row of when the session began, inherits again.
pub fn write_records(
    store: &mut AssetStore,
    ext: &AssetExtensions,
    pattern: &str,
    after: &str,
    continuous: bool,
    now: Timestamp,
) -> Result<RecordsWritten, String> {
    let Some((i, Item::List(list))) = ext.item(pattern) else {
        return Err(format!("{pattern} is no record table of this asset."));
    };
    let block = &ext.blocks[i];
    let rows = if !block.held_at_start(Item::List(list)) && after == block.unowned(&list.def) {
        Vec::new()
    } else {
        records::split(after)
    };
    let writes = record_writes(&block.own, list, &rows);
    let changes = store.apply_extension_step(ext.record, ext.schemas[i].id(), &writes, continuous, None, now)?;
    let own = store.extension_values(ext.record, ext.schemas[i].id());
    let shown = own_rows(&own, list).unwrap_or_else(|| block.unowned(&list.def));
    Ok(RecordsWritten { changes, shown })
}

/// The writes that make `own` hold exactly `rows` of `list` (numbered 1..N), and none of its other keys.
pub fn record_writes(own: &Values, list: &RecordList, rows: &[String]) -> Vec<(String, Option<String>)> {
    let current = records::rows(own.iter(), list);
    let target = records::keys(list, rows);
    let mut writes = Vec::new();
    for (key, value) in &target {
        let before = current.iter().find(|r| eq_ignore_case(&r.key, key)).map(|r| &r.value);
        if before != Some(value) {
            writes.push((key.clone(), Some(value.clone())));
        }
    }
    for r in &current {
        if !target.iter().any(|(k, _)| eq_ignore_case(k, &r.key)) {
            writes.push((r.key.clone(), None));
        }
    }
    writes
}

/// The status line when a derived asset's table was emptied and shows its parent's again.
pub fn inherits_again_status(label: &str, parent: &str) -> String {
    format!("{label} has no rows of its own now, so it shows {parent}'s again.")
}

/// The extension's value for compare (C# `CompareViewModel.EffectiveExtension`): the asset's own block's, else the
/// nearest ancestor's (a table whole, from the nearest ancestor with rows), else the default; with whether it is
/// inherited.
pub fn effective(store: &AssetStore, id: RecordId, extension: &str, item: Item<'_>) -> (String, bool) {
    let chain = std::iter::once(id).chain(store.ancestors(id));
    for (n, cur) in chain.enumerate() {
        let block = store.extension_values(cur, extension);
        let value = match item {
            Item::List(list) => own_rows(&block, list),
            Item::Field(f) => block.get(&f.def.key).cloned(),
        };
        if let Some(v) = value {
            return (v, n > 0);
        }
    }
    (item.def().default.clone(), true)
}

/// A switch's value on an asset: its own, what it reads without it (inherited, else the default), the one in effect.
fn switch_value(store: &AssetStore, id: RecordId, schema: &ExtensionSchema, key: &str) -> (Option<String>, String) {
    let own = store.extension_value(id, schema.id(), key);
    let inherited = store.ancestors(id).into_iter().find_map(|a| store.extension_value(a, schema.id(), key));
    let unowned = inherited.unwrap_or_else(|| schema.field(key).map(|f| f.def.default.clone()).unwrap_or_default());
    (own, unowned)
}

/// The assets of `selection` whose switch for `manifest` would change, parents before the assets based on them.
pub fn switching(
    store: &AssetStore,
    selection: &[RecordId],
    manifest: &Manifest,
    on: bool,
    schemas_of: &dyn Fn(RecordId) -> Arc<Vec<ExtensionSchema>>,
) -> Vec<(RecordId, ExtensionSchema)> {
    let mut candidates = Vec::new();
    for &id in selection {
        let schemas = schemas_of(id);
        let Some(schema) = schemas.iter().find(|s| eq_ignore_case(s.id(), &manifest.id)) else { continue };
        let Some(key) = schema.enabled_by() else { continue };
        let (own, unowned) = switch_value(store, id, schema, key);
        if truthy(own.as_deref().unwrap_or(&unowned)) != on {
            candidates.push((store.ancestors(id).len(), id, schema.clone()));
        }
    }
    candidates.sort_by_key(|c| c.0);
    candidates.into_iter().map(|(_, id, s)| (id, s)).collect()
}

/// What turning an extension on or off for many assets did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Switched {
    /// Assets whose switch in effect changed.
    pub switching: usize,
    /// Assets written (the others follow a parent switched with them).
    pub edited: Vec<RecordId>,
}

/// Turns an extension on or off for every asset of `selection` it applies to, as one undo step tied by `batch`. An asset
/// already so is left alone; one that would read the wanted value from its parent (or the default) drops its own value
/// to follow it rather than hold a copy.
pub fn set_on(
    store: &mut AssetStore,
    selection: &[RecordId],
    manifest: &Manifest,
    on: bool,
    schemas_of: &dyn Fn(RecordId) -> Arc<Vec<ExtensionSchema>>,
    batch: BatchId,
    now: Timestamp,
) -> Switched {
    let list = switching(store, selection, manifest, on, schemas_of);
    let mut edited = Vec::new();
    for (id, schema) in &list {
        let Some(key) = schema.enabled_by() else { continue };
        let (own, unowned) = switch_value(store, *id, schema, key);
        if truthy(own.as_deref().unwrap_or(&unowned)) == on {
            continue;
        }
        let write =
            if truthy(&unowned) == on && own.is_some() { None } else { Some(if on { "1" } else { "0" }.to_owned()) };
        if let Ok(changes) =
            store.apply_extension_step(*id, schema.id(), &[(key.to_owned(), write)], false, Some(batch), now)
            && !changes.is_empty()
        {
            edited.push(*id);
        }
    }
    Switched { switching: list.len(), edited }
}

/// The status line after [`set_on`]; `undo` is the Undo gesture.
pub fn set_on_status(manifest: &Manifest, on: bool, s: &Switched, undo: &str) -> String {
    let verb = if on { "on" } else { "off" };
    let title = manifest.display_title();
    if s.edited.is_empty() {
        return format!("{title} is already {verb} for every selected asset it applies to.");
    }
    let n = s.switching;
    let text =
        format!("Turned {verb} {title} for {} asset{}", crate::text::thousands(n), if n == 1 { "" } else { "s" });
    let followers = n - s.edited.len().min(n);
    let follow = match followers {
        0 => String::new(),
        1 => " (1 by following its parent)".to_owned(),
        f => format!(" ({} by following their parents)", crate::text::thousands(f)),
    };
    format!("{text}{follow}. {undo} undoes it.")
}

/// The extension section header's tooltip: the manifest, its version, where its values are saved, and its notes.
pub fn extension_tip(manifest: &Manifest, sidecar_name: &str) -> String {
    let version = if manifest.version.is_empty() { String::new() } else { format!(" {}", manifest.version) };
    let mut tip = format!(
        "Added by the {}{version} extension ({}). These values are saved in {sidecar_name} beside the GDT; APE doesn't \
         read that file.",
        manifest.id,
        manifest.path.display()
    );
    if !manifest.notes.is_empty() {
        let lines: Vec<String> = manifest.notes.iter().map(|n| format!("· {n}")).collect();
        tip.push_str("\n\nApex set aside part of its manifest:\n");
        tip.push_str(&crate::text::listed(&lines, 100, "\n"));
    }
    tip
}

/// The Inspector's line for an extension row: where the value lives.
pub fn origin_text(extension: &str, sidecar_name: &str) -> String {
    format!("From the {extension} extension. Saved in {sidecar_name}, beside the GDT.")
}

/// The text the filter matches a section's extension by: its id, the id's words, and its title.
pub fn search_text(manifest: &Manifest) -> String {
    format!("{} {} {}", manifest.id, manifest.id.replace(['-', '_'], " "), manifest.title)
}

/// "N hidden … fields match": a filter's note for extension rows it found but the switch or rules hide.
pub fn hidden_note(extension: &str, n: usize) -> String {
    if n == 1 {
        format!(" 1 hidden {extension} field matches: {extension} is off for this asset, or its rules hide it.")
    } else {
        format!(
            " {} hidden {extension} fields match: {extension} is off for this asset, or its rules hide them.",
            crate::text::thousands(n)
        )
    }
}
