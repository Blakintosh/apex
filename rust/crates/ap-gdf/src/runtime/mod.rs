//! Per-asset display rules (C# `GdfRuntime`). APE's deffile reads the live asset (`GetEntryValue`…) and decides what
//! shows, what is enabled and which combo options exist, so a type's `GenerateUI` is re-run per asset, seeded with
//! the asset's values. A run's result is an [`SchemaOverlay`]; overlays are cached per type by what the run observed
//! of its inputs, so reopening an asset (or one that agrees on those inputs) reuses the last result.

use std::rc::Rc;
use std::sync::{Arc, Mutex, OnceLock, PoisonError, RwLock};

use crate::ast::Program;
use crate::buttons::{self, ButtonRequest, DeffileButtonGroup, DeffileButtonRun};
use crate::ci::{CiMap, CiSet};
use crate::interp;
use crate::mapper::parse_options;
use crate::record::{Recording, RecordingAsset};
use crate::schema::{AssetSchema, PropertyDef};
use crate::techset::TechsetdefLibrary;
use crate::text::clean_title;

/// Whether APE would show and enable one property for this asset right now, and its choices.
#[derive(Clone, Debug, PartialEq)]
pub struct PropertyRule {
    pub visible: bool,
    pub enabled: bool,
    pub choices: Option<Vec<String>>,
    /// What APE shows for each choice (the deffile's "Display{value}"); `None` when values show as they are.
    pub choice_labels: Option<Vec<String>>,
}

/// A vector component a techsetdef tweaks on its own: the tweak's title, section, default and range in place of the
/// vector entry's. A tweak over several components keeps them one row (`vector_key`); one over a single component
/// is a row of its own (`vector_key` `None`).
#[derive(Clone, Debug, PartialEq)]
pub struct ComponentLayout {
    pub vector_key: Option<String>,
    pub vector_title: Option<String>,
    pub vector_part: Option<String>,
    pub default: Option<String>,
    pub min: Option<f64>,
    pub max: Option<f64>,
    pub step: Option<f64>,
}

/// Where the script put one entry for this asset: its section, its title (`None`: the schema's label), its place in
/// the form, and whether ShowEntry or a techset tweak placed it.
#[derive(Clone, Debug, PartialEq)]
pub struct EntryLayout {
    pub category: String,
    pub title: Option<String>,
    pub order: i64,
    pub placed: bool,
    pub subgroup: String,
    pub component: Option<ComponentLayout>,
}

/// The result of re-running a type's `GenerateUI` against one asset's values.
#[derive(Debug)]
pub struct SchemaOverlay {
    pub rules: CiMap<PropertyRule>,
    /// The keys the script read: an edit outside this set cannot change any rule.
    pub queried_keys: CiSet,
    /// Where this run put each entry (ShowEntry and techset tweaks move material fields per type).
    pub layout: Option<CiMap<EntryLayout>>,
    /// The deffile's button groups for this asset, in form order.
    pub buttons: Vec<DeffileButtonGroup>,
    /// What this run's entries hold that the schema doesn't define, so a callback reads them as APE would.
    pub unsaved_values: CiMap<String>,
    /// Entries the schema doesn't define that this run saves (a scriptbundle's second object, once named).
    pub saved_off_schema: CiSet,
    arranged: OnceLock<Arc<AssetSchema>>,
}

impl SchemaOverlay {
    /// True when editing `key` could change a rule in this overlay.
    pub fn affected_by(&self, key: &str) -> bool {
        self.queried_keys.contains(key)
    }
}

/// How many overlays each type keeps.
const CACHED_PER_TYPE: usize = 8;

struct Registered {
    program: Arc<Program>,
    /// The entries the schema run placed (ShowEntry, a techset tweak) rather than left where registered.
    schema_placed: CiSet,
}

/// One evaluation and the inputs it observed: the asset name (when the script asked for it) and, for each key whose
/// value the script read, whether the seed had it and its value.
struct CachedOverlay {
    program: Arc<Program>,
    schema: Arc<AssetSchema>,
    asset_name: Option<String>,
    reads: Vec<(String, Option<String>)>,
    overlay: Option<Arc<SchemaOverlay>>,
}

impl CachedOverlay {
    fn matches(
        &self,
        program: &Arc<Program>,
        schema: &Arc<AssetSchema>,
        asset_name: &str,
        seed: &CiMap<String>,
    ) -> bool {
        Arc::ptr_eq(program, &self.program)
            && Arc::ptr_eq(schema, &self.schema)
            && self.asset_name.as_deref().is_none_or(|n| n == asset_name)
            && self.reads.iter().all(|(k, v)| seed.get(k) == v.as_ref())
    }
}

/// The deffile programs per asset type, and the overlay cache. Safe to share between threads.
pub struct GdfRuntime {
    techsets: Option<Arc<dyn TechsetdefLibrary>>,
    programs: RwLock<CiMap<Arc<Registered>>>,
    cache: Mutex<CiMap<Vec<CachedOverlay>>>,
}

impl GdfRuntime {
    pub fn new(techsets: Option<Arc<dyn TechsetdefLibrary>>) -> Self {
        GdfRuntime { techsets, programs: RwLock::default(), cache: Mutex::default() }
    }

    pub fn techsets(&self) -> Option<&Arc<dyn TechsetdefLibrary>> {
        self.techsets.as_ref()
    }

    /// Keeps `program` for `type_name` (replacing any earlier one and its cached overlays).
    pub fn register(&self, type_name: &str, program: Arc<Program>, schema_placed: &[String]) {
        let mut placed = CiSet::new();
        for k in schema_placed {
            placed.add(k);
        }
        self.programs
            .write()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(type_name, Arc::new(Registered { program, schema_placed: placed }));
        self.cache.lock().unwrap_or_else(PoisonError::into_inner).remove(type_name);
    }

    /// True when this type's deffile is available for per-asset evaluation.
    pub fn has(&self, type_name: &str) -> bool {
        self.programs.read().unwrap_or_else(PoisonError::into_inner).contains(type_name)
    }

    /// Forgets every program and overlay.
    pub fn reset(&self) {
        self.programs.write().unwrap_or_else(PoisonError::into_inner).clear();
        self.cache.lock().unwrap_or_else(PoisonError::into_inner).clear();
    }

    fn registered(&self, type_name: &str) -> Option<Arc<Registered>> {
        self.programs.read().unwrap_or_else(PoisonError::into_inner).get(type_name).cloned()
    }

    /// Re-runs `GenerateUI` seeded with `effective_values` (the asset's own values over its parent chain). `None`
    /// means "show everything": the type has no program, or the run failed, so a script error never hides real
    /// data. `legacy_unadded_reads` is diagnostics only (a key read before it is added answers "", and the cache is
    /// skipped).
    pub fn evaluate_overlay(
        &self,
        type_name: &str,
        asset_name: &str,
        effective_values: &Arc<CiMap<String>>,
        schema: &Arc<AssetSchema>,
        legacy_unadded_reads: bool,
    ) -> Option<Arc<SchemaOverlay>> {
        let reg = self.registered(type_name)?;
        if !legacy_unadded_reads {
            let mut cache = self.cache.lock().unwrap_or_else(PoisonError::into_inner);
            if let Some(list) = cache.get_mut(type_name)
                && let Some(i) = list.iter().position(|c| c.matches(&reg.program, schema, asset_name, effective_values))
            {
                let hit = list.remove(i);
                let overlay = hit.overlay.clone();
                list.insert(0, hit);
                return overlay;
            }
        }

        let host = Rc::new(
            RecordingAsset::seeded(asset_name, effective_values.clone(), self.techsets.clone())
                .with_legacy_unadded_reads(legacy_unadded_reads),
        );
        let mut failed = false;
        interp::run(&reg.program, "GenerateUI", host.clone(), &mut |_| failed = true);
        let rec = host.take_recording();
        let overlay = if failed { None } else { build_overlay(schema, &rec).map(Arc::new) };
        if legacy_unadded_reads {
            return overlay;
        }

        let mut reads = Vec::new();
        for e in rec.entries().filter(|e| e.value_read) {
            reads.push((e.primary_name().to_owned(), effective_values.get(e.primary_name()).cloned()));
        }
        for key in rec.unregistered_reads.keys() {
            reads.push((key.to_owned(), effective_values.get(key).cloned()));
        }
        let entry = CachedOverlay {
            program: reg.program.clone(),
            schema: schema.clone(),
            asset_name: rec.name_read.then(|| asset_name.to_owned()),
            reads,
            overlay: overlay.clone(),
        };
        let mut cache = self.cache.lock().unwrap_or_else(PoisonError::into_inner);
        if !cache.contains(type_name) {
            cache.insert(type_name, Vec::new());
        }
        if let Some(list) = cache.get_mut(type_name) {
            list.insert(0, entry);
            list.truncate(CACHED_PER_TYPE);
        }
        overlay
    }

    /// Runs a deffile button's callback for `type_name`; `None` when the type has no program.
    pub fn run_button(&self, type_name: &str, req: ButtonRequest<'_>) -> Option<DeffileButtonRun> {
        let reg = self.registered(type_name)?;
        Some(buttons::run(&reg.program, req))
    }

    /// For entries the deffile disables for this asset, a property and value that would enable each (the form names
    /// it on the disabled row). Found by trying: each candidate key is set to each of its tries in turn on a copy of
    /// the values and the script re-run. Stops when every disabled key has an enabler or `cancelled` says so.
    pub fn find_enablers(
        &self,
        type_name: &str,
        asset_name: &str,
        effective: &CiMap<String>,
        disabled: &[String],
        candidates: &[(String, Vec<String>)],
        cancelled: &dyn Fn() -> bool,
    ) -> CiMap<(String, String)> {
        let mut found = CiMap::new();
        let Some(reg) = self.registered(type_name) else { return found };
        if disabled.is_empty() {
            return found;
        }
        let mut wanted = CiSet::new();
        for d in disabled {
            wanted.add(d);
        }
        for (key, tries) in candidates {
            for value in tries {
                if found.len() == wanted.len() || cancelled() {
                    return found;
                }
                let mut seed = effective.clone();
                seed.insert(key, value.clone());
                let host = Rc::new(RecordingAsset::seeded(asset_name, Arc::new(seed), self.techsets.clone()));
                let mut failed = false;
                interp::run(&reg.program, "GenerateUI", host.clone(), &mut |_| failed = true);
                if failed {
                    continue;
                }
                let rec = host.take_recording();
                for e in rec.entries() {
                    if e.dead || !e.enabled || !e.visible || !e.save || e.kind.is_layout() {
                        continue;
                    }
                    for name in &e.names {
                        if wanted.contains(name) {
                            found.try_add(name, (key.clone(), value.clone()));
                        }
                    }
                }
            }
        }
        found
    }

    /// `schema` arranged as `overlay`'s run laid the form out: each property in the section, order and title the
    /// script gave it for this asset. A property the schema run placed (ShowEntry, a techset tweak) that this run
    /// left where registered keeps the schema's section and title and goes after the rest; every other property
    /// keeps its place beside the entries registered around it. The schema itself when nothing moves; computed
    /// once per overlay.
    pub fn arrange(&self, schema: &Arc<AssetSchema>, overlay: Option<&SchemaOverlay>) -> Arc<AssetSchema> {
        let Some(overlay) = overlay else { return schema.clone() };
        let Some(layout) = &overlay.layout else { return schema.clone() };
        let reg = self.registered(&schema.type_name);
        let empty = CiSet::new();
        let placed_by_schema = reg.as_ref().map_or(&empty, |r| &r.schema_placed);
        overlay.arranged.get_or_init(|| arrange(schema, layout, placed_by_schema)).clone()
    }
}

fn arrange(schema: &Arc<AssetSchema>, layout: &CiMap<EntryLayout>, placed_by_schema: &CiSet) -> Arc<AssetSchema> {
    let mut props: Vec<(PropertyDef, i64, usize)> = Vec::with_capacity(schema.properties.len());
    let mut changed = false;
    let mut last = i64::MIN;
    for (i, def) in schema.properties.iter().enumerate() {
        let place = layout.get(&def.key).filter(|p| p.placed || !placed_by_schema.contains(&def.key));
        let Some(place) = place else {
            let tail = i64::MAX / 2 + i as i64;
            props.push((def.clone(), tail, i));
            changed |= tail < last;
            last = last.max(tail);
            continue;
        };
        let mut moved = def.clone();
        let mut differs = false;
        if place.category != def.category {
            moved.category = place.category.clone();
            differs = true;
        }
        if place.subgroup != def.subgroup {
            moved.subgroup = place.subgroup.clone();
            differs = true;
        }
        if let Some(title) = &place.title
            && *title != def.label
        {
            moved.label = title.clone();
            differs = true;
        }
        if let Some(c) = &place.component {
            moved.vector_key = c.vector_key.clone();
            moved.vector_title = c.vector_title.clone();
            moved.vector_part = c.vector_part.clone();
            moved.default = c.default.clone().unwrap_or(moved.default);
            moved.min = c.min.unwrap_or(moved.min);
            moved.max = c.max.unwrap_or(moved.max);
            moved.step = c.step.unwrap_or(moved.step);
            differs = true;
        }
        changed |= differs || place.order < last;
        last = last.max(place.order);
        props.push((moved, place.order, i));
    }
    if !changed {
        return schema.clone();
    }
    props.sort_by(|a, b| a.1.cmp(&b.1).then(a.2.cmp(&b.2)));
    Arc::new(AssetSchema::new(&schema.type_name, &schema.gdf_name, props.into_iter().map(|p| p.0).collect()))
}

/// The overlay from a seeded run's recording, or `None` when the run produced drastically fewer entries than the
/// schema (something went off the rails: fail open rather than hide half the form).
pub fn build_overlay(schema: &AssetSchema, rec: &Recording) -> Option<SchemaOverlay> {
    let mut rules = CiMap::new();
    let mut layout = CiMap::new();
    for e in rec.entries() {
        if e.dead || e.kind.is_layout() {
            continue;
        }
        // A vector's label is its title plus a component suffix, which the schema already composed.
        let place = EntryLayout {
            category: e.category.clone(),
            title: if e.names.len() == 1 { clean_title(e.title.as_deref()) } else { None },
            order: rec.sort_key(e),
            placed: e.placed,
            subgroup: e.subgroup.clone(),
            component: None,
        };
        for (i, name) in e.names.iter().enumerate() {
            if name.is_empty() {
                continue;
            }
            let at = match e.parts.as_ref().and_then(|p| p.get(&i)) {
                Some(part) => rec.part_layout(part),
                None => place.clone(),
            };
            layout.try_add(name, at);
        }
        // A conditional SetSave(false) means APE would neither display nor persist the entry: hidden.
        let options = (e.kind == crate::record::EntryKind::Combo).then(|| parse_options(&e.combo_options));
        let rule = PropertyRule {
            visible: e.visible && e.save,
            enabled: e.enabled,
            choices: options.as_ref().map(|o| o.values.clone()),
            choice_labels: options.and_then(|o| o.labels),
        };
        for name in e.names.iter().filter(|n| !n.is_empty()) {
            rules.try_add(name, rule.clone());
        }
    }
    // Entries the script did not create for this asset (an if-branch not taken) are hidden in APE.
    if rules.len() < schema.properties.len() / 2 {
        return None;
    }
    let hidden = PropertyRule { visible: false, enabled: true, choices: None, choice_labels: None };
    for def in &schema.properties {
        rules.try_add(&def.key, hidden.clone());
    }
    // The read-set: entries queried by name, and those read through the control a factory returned.
    let mut queried = rec.queried_names.clone();
    for e in rec.entries().filter(|e| e.value_read && !e.dead) {
        for n in &e.names {
            queried.add(n);
        }
    }
    let (buttons, unsaved_values, saved_off_schema) = buttons::collect(schema, rec);
    Some(SchemaOverlay {
        rules,
        queried_keys: queried,
        layout: Some(layout),
        buttons,
        unsaved_values,
        saved_off_schema,
        arranged: OnceLock::new(),
    })
}

/// How many overlays the cache holds for a type (tests).
#[cfg(test)]
pub(crate) fn cached_count(rt: &GdfRuntime, type_name: &str) -> usize {
    rt.cache.lock().unwrap_or_else(PoisonError::into_inner).get(type_name).map_or(0, Vec::len)
}

#[cfg(test)]
mod tests;
