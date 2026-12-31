//! What the material editor needs from the techsetdefs (C# `TechsetdefLibrary.Tweaks`): the material types by
//! category, and each type's tweaks: an element's `tweak = Tweak(...)` with the GDT fields the element reads, in order.
//! APE's material editor shows those fields under `Material.<Category>`, ordered by sort index (a sampler's tile and
//! filter fields take consecutive indices: "need 2 indices - tile + filter", `include\color_base.techsetdef`).
//!
//! A failed read (a file mid-save) is not remembered, so the next ask reads again.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, PoisonError};

use ap_gdf::ci::{CiMap, cmp_ignore_case, eq_ignore_case, fold};
use ap_gdf::num::{Style, parse_double};
use ap_gdf::techset::{TechsetdefTweak, TweakRange};

use super::library::TechsetdefLibrary;
use super::refs::gdt_refs;
use super::syntax::{TsFields, TsValue, ValueKind};
use super::unit::TechsetUnit;
use super::{TechsetError, file_stem};

/// Material types by category.
pub(crate) struct TypeIndex {
    /// Every category, sorted ignoring case.
    categories: Vec<String>,
    /// Each category's types, sorted ignoring case.
    by_category: CiMap<Vec<String>>,
    /// Each type's category.
    category: CiMap<String>,
}

/// Runs `f` over `items` on every core, keeping the order.
fn par_map<T: Sync, R: Send>(items: &[T], f: impl Fn(&T) -> R + Sync) -> Vec<R> {
    let workers = std::thread::available_parallelism().map_or(4, std::num::NonZero::get).min(items.len().max(1));
    let chunk = items.len().div_ceil(workers).max(1);
    std::thread::scope(|s| {
        let handles: Vec<_> = items.chunks(chunk).map(|c| s.spawn(|| c.iter().map(&f).collect::<Vec<R>>())).collect();
        handles.into_iter().flat_map(|h| h.join().unwrap_or_else(|p| std::panic::resume_unwind(p))).collect()
    })
}

impl TechsetdefLibrary {
    fn types(&self) -> Result<Arc<TypeIndex>, TechsetError> {
        let mut slot = self.types.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(t) = slot.as_ref() {
            return Ok(t.clone());
        }
        let built = Arc::new(self.build_type_index()?);
        *slot = Some(built.clone());
        Ok(built)
    }

    /// The material categories APE's "Material Category" list offers: every `Globals.category` declared by a
    /// techsetdef outside `include\`, sorted.
    pub fn material_categories(&self) -> Result<Vec<String>, TechsetError> {
        Ok(self.types()?.categories.clone())
    }

    /// The material types (techsetdef names) of `category`, sorted; empty when none.
    pub fn material_types_in(&self, category: &str) -> Result<Vec<String>, TechsetError> {
        Ok(self.types()?.by_category.get(category.trim()).cloned().unwrap_or_default())
    }

    /// True when `name` is a material type: a techsetdef that declares a category.
    pub fn is_material_type(&self, name: &str) -> Result<bool, TechsetError> {
        Ok(self.types()?.category.contains(name.trim()))
    }

    /// The category of material type `name`, or `None`.
    pub fn category_of(&self, name: &str) -> Result<Option<String>, TechsetError> {
        Ok(self.types()?.category.get(name.trim()).cloned())
    }

    /// The tweaks of material type `name` (its file with every include), sorted by sort index then declaration order.
    /// Empty for an unknown type. Parsed once per type.
    pub fn tweaks_of(&self, name: &str) -> Result<Arc<Vec<TechsetdefTweak>>, TechsetError> {
        if !self.is_material_type(name)? {
            return Ok(Arc::new(Vec::new()));
        }
        let key = fold(name.trim());
        if let Some(t) = self.tweaks.lock().unwrap_or_else(PoisonError::into_inner).get(&key) {
            return Ok(t.clone());
        }
        let tweaks = Arc::new(match self.find_file(name.trim()).cloned() {
            None => Vec::new(),
            Some(file) => collect(&self.parse_ui_unit(&file)?),
        });
        self.tweaks.lock().unwrap_or_else(PoisonError::into_inner).insert(key, tweaks.clone());
        Ok(tweaks)
    }

    /// For every GDT field any techsetdef tweaks, the tweak most files agree on: the layout a material editor uses
    /// before it knows the type. Each file is parsed on its own (no includes), so this reads every file once. The
    /// order is the C#'s dictionary order (first vote first).
    pub fn tweak_union(&self) -> Result<super::library::TweakUnion, TechsetError> {
        let mut slot = self.union.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(u) = slot.as_ref() {
            return Ok(u.clone());
        }
        let built = Arc::new(self.build_union()?);
        *slot = Some(built.clone());
        Ok(built)
    }

    fn build_type_index(&self) -> Result<TypeIndex, TechsetError> {
        let files: Vec<PathBuf> = self
            .files()
            .iter()
            .filter(|f| f.to_string_lossy().to_ascii_lowercase().ends_with(".techsetdef") && !self.is_include_file(f))
            .cloned()
            .collect();
        let found = par_map(&files, |f| -> Result<(String, Option<String>), TechsetError> {
            let blocks = self.parse_own(f)?;
            let category = blocks.iter().rev().find(|b| b.ty == "Globals" && !b.is_patch).and_then(|g| {
                let mut fields = TsFields::default();
                fields.apply(&g.body);
                fields.text("category").map(|c| c.trim().to_owned())
            });
            Ok((file_stem(f), category.filter(|c| !c.is_empty())))
        });
        let mut category: CiMap<String> = CiMap::new();
        for r in found {
            if let (name, Some(c)) = r? {
                category.try_add(&name, c);
            }
        }
        let mut by_category: CiMap<Vec<String>> = CiMap::new();
        for (name, c) in category.iter() {
            if !by_category.contains(c) {
                by_category.insert(c, Vec::new());
            }
            if let Some(list) = by_category.get_mut(c) {
                list.push(name.to_owned());
            }
        }
        let mut sorted = CiMap::new();
        for (c, list) in by_category.iter() {
            let mut list = list.clone();
            list.sort_by(|a, b| cmp_ignore_case(a, b));
            sorted.insert(c, list);
        }
        let mut categories: Vec<String> = sorted.keys().map(str::to_owned).collect();
        categories.sort_by(|a, b| cmp_ignore_case(a, b));
        Ok(TypeIndex { categories, by_category: sorted, category })
    }

    fn build_union(&self) -> Result<Vec<(String, TechsetdefTweak)>, TechsetError> {
        let files: Vec<PathBuf> =
            self.files().iter().filter(|f| f.to_string_lossy().to_ascii_lowercase().ends_with(".techsetdef")).cloned().collect();
        let parsed = par_map(&files, |f| -> Result<(Vec<TechsetdefTweak>, Vec<PathBuf>), TechsetError> {
            let tweaks = collect(&TechsetUnit::new(self.parse_own(f)?, Vec::new()));
            let lines = super::preprocess::Sources::read_lines(self, f).map_err(|e| TechsetError::io(f, &e))?;
            let includes = lines
                .iter()
                .filter_map(|l| include_line(l))
                .filter_map(|name| super::preprocess::Sources::resolve_include(self, name.trim(), f))
                .collect();
            Ok((tweaks, includes))
        });
        let mut per_file = Vec::with_capacity(files.len());
        let mut includes = Vec::with_capacity(files.len());
        for r in parsed {
            let (t, i) = r?;
            per_file.push(t);
            includes.push(i);
        }

        // A file's say is the number of material types that include it (itself included): normal_base's normalMap
        // speaks for every lit type, not once against each refraction type that redeclares it.
        let key = |p: &Path| fold(&crate::shaders::full_path_of(p).to_string_lossy());
        let index: HashMap<String, usize> = files.iter().enumerate().map(|(i, f)| (key(f), i)).collect();
        let mut weight = vec![0usize; files.len()];
        let types = self.types()?;
        for (i, f) in files.iter().enumerate() {
            if !types.category.contains(&file_stem(f)) || self.is_include_file(f) {
                continue;
            }
            let mut seen = vec![false; files.len()];
            let mut stack = vec![i];
            while let Some(f) = stack.pop() {
                if std::mem::replace(&mut seen[f], true) {
                    continue;
                }
                weight[f] += 1;
                stack.extend(includes[f].iter().filter_map(|inc| index.get(&key(inc)).copied()));
            }
        }

        // Per field, the (category, title, sort) with the most say; ties go to the first file in path order.
        struct Vote {
            layout: (String, Option<String>, f64),
            count: usize,
            first: usize,
            tweak: TechsetdefTweak,
        }
        let mut votes: CiMap<Vec<Vote>> = CiMap::new();
        let mut seq = 0;
        for (i, tweaks) in per_file.iter().enumerate() {
            for t in tweaks {
                for (k, field) in t.fields.iter().enumerate() {
                    if !votes.contains(field) {
                        votes.insert(field, Vec::new());
                    }
                    let Some(list) = votes.get_mut(field) else { continue };
                    let layout = (t.category.clone(), t.title.clone(), t.sort_index + k as f64);
                    let say = weight[i].max(1);
                    match list.iter_mut().find(|v| same_layout(&v.layout, &layout)) {
                        Some(v) => v.count += say,
                        None => {
                            list.push(Vote { layout, count: say, first: seq, tweak: t.clone() });
                            seq += 1;
                        }
                    }
                }
            }
        }
        let mut union = Vec::new();
        for (field, list) in votes.iter() {
            let Some(best) = list.iter().max_by(|a, b| a.count.cmp(&b.count).then(b.first.cmp(&a.first))) else { continue };
            let (category, title, sort) = best.layout.clone();
            let t = &best.tweak;
            union.push((
                field.to_owned(),
                TechsetdefTweak {
                    element: t.element.clone(),
                    category,
                    title,
                    sort_index: sort,
                    fields: t.fields.clone(),
                    defaults: t.defaults.clone(),
                    range: t.range,
                },
            ));
        }
        Ok(union)
    }
}

/// Tuple equality as .NET's `ValueTuple` compares it: strings ordinally, doubles with `Equals` (NaN equals NaN).
fn same_layout(a: &(String, Option<String>, f64), b: &(String, Option<String>, f64)) -> bool {
    a.0 == b.0 && a.1 == b.1 && (a.2 == b.2 || (a.2.is_nan() && b.2.is_nan()))
}

/// `^\s*#\s*include\s+["<]([^">]+)[">]`: the name an include line names.
fn include_line(line: &str) -> Option<&str> {
    let rest = line.trim_start().strip_prefix('#')?.trim_start().strip_prefix("include")?;
    let trimmed = rest.trim_start();
    if trimmed.len() == rest.len() {
        return None;
    }
    let body = trimmed.strip_prefix(['"', '<'])?;
    let end = body.find(['"', '>'])?;
    (end > 0).then(|| &body[..end])
}

/// .NET's `double.CompareTo`: NaN first, then by value.
fn net_cmp(a: f64, b: f64) -> std::cmp::Ordering {
    match (a.is_nan(), b.is_nan()) {
        (true, true) => std::cmp::Ordering::Equal,
        (true, false) => std::cmp::Ordering::Less,
        (false, true) => std::cmp::Ordering::Greater,
        _ => a.partial_cmp(&b).unwrap_or(std::cmp::Ordering::Equal),
    }
}

/// The tweaks a unit declares, sorted by sort index then declaration order. Each field is in one of them.
pub(crate) fn collect(unit: &TechsetUnit) -> Vec<TechsetdefTweak> {
    let mut list: Vec<(Option<u8>, TechsetdefTweak)> = Vec::new();
    for (i, b) in unit.declarations() {
        if b.name().is_empty() || b.is_patch {
            continue;
        }
        let fields = unit.resolve(i);
        let Some(tv) = fields.first("tweak").filter(|v| v.kind == ValueKind::Call) else { continue };
        let tweak = unit.resolve_inline("Tweak", tv);
        // Tweak("category", "title", "sortindex"): the positional form sets the same three.
        let arg = |i: usize| tv.args.get(i).filter(|a| a.is_text()).map(|a| a.text.as_str());
        let Some(category) = tweak.text("category").or(arg(0)).map(str::trim).filter(|c| !c.is_empty()) else { continue };
        let title = tweak.text("title").or(arg(1)).map(str::trim).filter(|t| !t.is_empty());
        let sort = tweak.text("sortindex").or(arg(2)).and_then(|s| parse_double(s, Style::Float)).unwrap_or(0.0);
        let refs = field_refs(&fields);
        list.push((
            vector_rank(&b.ty),
            TechsetdefTweak {
                element: b.name().to_owned(),
                category: category.to_owned(),
                title: title.map(str::to_owned),
                sort_index: sort,
                defaults: defaults_of(&tweak.strings("default"), &refs),
                fields: refs.into_iter().map(|r| r.field).collect(),
                range: parse_range(&tweak.strings("range")),
            },
        ));
    }
    share_out(&mut list);
    let mut list: Vec<TechsetdefTweak> = list.into_iter().map(|(_, t)| t).filter(|t| !t.fields.is_empty()).collect();
    // Stable: declaration order breaks ties.
    list.sort_by(|a, b| net_cmp(a.sort_index, b.sort_index));
    list
}

/// Where APE's `AddTechsetdefMaterialEntries` takes a number element: every float1, then float2 to float4, then uint1
/// to uint4. `None` for the elements it takes after them (colours, bools, textures, samplers).
fn vector_rank(ty: &str) -> Option<u8> {
    let (base, n) = ty.strip_prefix("float").map(|n| (0, n)).or_else(|| ty.strip_prefix("uint").map(|n| (4, n)))?;
    n.parse::<u8>().ok().filter(|n| (1..=4).contains(n)).map(|n| base + n)
}

/// Leaves each field in one tweak, the one APE shows it by, when several elements read it (`list` in declaration
/// order). A number element skips the fields already laid out, so the first keeps them; any other element lays its
/// field out again, so the last does (`emissiveMap1 : "emissiveMap"` moves the map from Emissive to Layer1).
fn share_out(list: &mut [(Option<u8>, TechsetdefTweak)]) {
    let mut turns: Vec<usize> = (0..list.len()).collect();
    turns.sort_by_key(|&i| list[i].0.unwrap_or(u8::MAX));
    let mut owner: HashMap<String, usize> = HashMap::new();
    for i in turns {
        for field in &list[i].1.fields {
            match list[i].0 {
                Some(_) => {
                    owner.entry(fold(field)).or_insert(i);
                }
                None => {
                    owner.insert(fold(field), i);
                }
            }
        }
    }
    for (i, (_, t)) in list.iter_mut().enumerate() {
        let keep: Vec<bool> = t.fields.iter().map(|f| owner.get(&fold(f)) == Some(&i)).collect();
        let mut k = keep.iter();
        t.fields.retain(|_| k.next() == Some(&true));
        let mut k = keep.iter();
        t.defaults.retain(|_| k.next() == Some(&true));
    }
}

/// Each field's default: the value of its component (`default = "1.0", "0.17"`), or the only value given for them all.
/// Empty when any field has none.
fn defaults_of(given: &[String], refs: &[FieldRef]) -> Vec<String> {
    let at = |r: &FieldRef| match given {
        [one] => Some(one),
        many => many.get(r.component),
    };
    let found = refs.iter().map(|r| at(r).map(|d| d.trim().to_owned()).filter(|d| !d.is_empty()));
    found.collect::<Option<Vec<_>>>().unwrap_or_default()
}

fn parse_range(parts: &[String]) -> Option<TweakRange> {
    let num = |i: usize| parts.get(i).and_then(|p| parse_double(p, Style::Float)).unwrap_or(f64::NAN);
    let (min, max, step) = (num(0), num(1), num(2));
    if min.is_nan() || max.is_nan() || max <= min {
        return None;
    }
    Some(TweakRange { min, max, step: if step.is_nan() { 0.0 } else { step } })
}

/// A GDT field an element reads, and the component that reads it (0 for one that isn't a vector's).
struct FieldRef {
    field: String,
    component: usize,
}

/// The GDT fields an element reads through its value fields, in order, once each ignoring case (its tweak left out).
fn field_refs(f: &TsFields) -> Vec<FieldRef> {
    fn walk(v: &TsValue, component: usize, out: &mut Vec<FieldRef>) {
        match v.kind {
            ValueKind::GdtRef => add(&v.text, component, out),
            ValueKind::String => gdt_refs(&v.text).iter().for_each(|r| add(&r.field, component, out)),
            ValueKind::Call if v.text != "Tweak" => {
                v.args.iter().for_each(|a| walk(a, component, out));
                // The block form: image = Image() { map = <field, $default> }.
                for st in v.body.iter().flatten() {
                    st.values.iter().for_each(|sv| walk(sv, component, out));
                }
            }
            _ => {}
        }
    }
    fn add(field: &str, component: usize, out: &mut Vec<FieldRef>) {
        let field = field.trim();
        if !field.is_empty() && !out.iter().any(|r| eq_ignore_case(&r.field, field)) {
            out.push(FieldRef { field: field.to_owned(), component });
        }
    }
    let mut result = Vec::new();
    for key in f.keys().iter().filter(|k| *k != "tweak") {
        let component = ["x", "y", "z", "w"].iter().position(|c| c == key).unwrap_or(0);
        for v in f.all(key) {
            walk(v, component, &mut result);
        }
    }
    result
}
