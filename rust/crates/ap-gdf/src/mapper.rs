//! Maps a recording into an [`AssetSchema`] (C# `SchemaMapper`). Entries go in form order; dead duplicates, labels,
//! button groups and `SetSave(false)` entries are skipped; a key already mapped (ignoring case) keeps its first
//! entry. Float and Int map to Number, CheckBox to Toggle, Combo to Choice, AssetCombo to AssetRef, everything else
//! to Text, with a tailored editor for Color, FileCombo, BoneCombo and line-list Text entries.

use crate::ci::{CiSet, eq_ignore_case};
use crate::record::{EntryKind, RecordedEntry, Recording};
use crate::schema::{AssetSchema, PropertyDef, PropertyFileKind, PropertyKind, PropertyTextEditor};
use crate::text::{clean_title, humanize};
use crate::value::Scalar;

const VECTOR_SUFFIX: [&str; 4] = ["X", "Y", "Z", "W"];

/// The models whose tags hideTags hides: a weapon's gun model (its world model without one), an attachment's first
/// view or world model. The first that holds a value offers its bones.
const HIDE_TAG_MODEL_KEYS: [&str; 4] = ["gunModel", "worldModel", "attachViewModel1", "attachWorldModel1"];

/// The schema of `type_name` from what its `GenerateUI` recorded.
pub fn build(type_name: &str, rec: &Recording) -> AssetSchema {
    let mut props = Vec::new();
    let mut seen = CiSet::new();
    for e in rec.entries_in_form_order() {
        if e.dead || e.kind.is_layout() || !e.save {
            continue;
        }
        if e.kind.is_vector() {
            map_vector(e, &mut seen, &mut props);
            continue;
        }
        let name = e.primary_name();
        if name.is_empty() || !seen.add(name) {
            continue;
        }
        props.push(map_entry(e));
    }
    AssetSchema::new(type_name, &format!("{type_name}.gdf"), props)
}

fn map_vector(e: &RecordedEntry, seen: &mut CiSet, props: &mut Vec<PropertyDef>) {
    let title = clean_title(e.title.as_deref());
    for (i, key) in e.names.iter().enumerate() {
        if key.is_empty() || !seen.add(key) {
            continue;
        }
        let suffix = component_label(e, i)
            .unwrap_or_else(|| VECTOR_SUFFIX.get(i).map_or_else(|| (i + 1).to_string(), |s| (*s).to_owned()));
        let label = format!("{} {suffix}", title.clone().unwrap_or_else(|| humanize(key)));
        let mut p =
            PropertyDef::new(key, &label, &e.category, PropertyKind::Number, e.tool_tip.as_deref().unwrap_or(""));
        p.vector_key = Some(e.primary_name().to_owned());
        p.vector_title = Some(title.clone().unwrap_or_else(|| humanize(e.primary_name())));
        p.vector_part = Some(suffix);
        p.default = e.defaults.get(i).map_or_else(|| "0".to_owned(), |d| d.as_str().to_string());
        p.min = e.min;
        p.max = e.max;
        p.step = if e.step_set { e.step } else { float_step(e) };
        p.default_visible = e.visible;
        p.subgroup = e.subgroup.clone();
        props.push(p);
    }
}

fn map_entry(e: &RecordedEntry) -> PropertyDef {
    let name = e.primary_name();
    let kind = map_kind(e.kind);
    let label = clean_title(e.title.as_deref()).unwrap_or_else(|| humanize(name));
    let mut p = PropertyDef::new(name, &label, &e.category, kind, e.tool_tip.as_deref().unwrap_or(""));
    p.default = default_string(e);
    p.default_visible = e.visible;
    p.subgroup = e.subgroup.clone();
    match kind {
        PropertyKind::Number => {
            p.min = e.min;
            p.max = e.max;
            p.step = if e.step_set {
                e.step
            } else if e.kind == EntryKind::Int {
                1.0
            } else {
                float_step(e)
            };
            p.is_integer = e.kind == EntryKind::Int;
        }
        PropertyKind::Choice => {
            let options = if e.options_per_asset { Options::default() } else { parse_options(&e.combo_options) };
            p.choices = options.values;
            p.choice_labels = options.labels;
            // Surface Type starts with "<error>", the deffile's "never chosen": the build rejects it, so it isn't
            // offered. (Other combos use the word for something real.) Only the first is removed.
            if p.key == "surfaceType"
                && let Some(bad) = p.choices.iter().position(|c| c == "<error>")
            {
                p.choices.remove(bad);
                if let Some(labels) = &mut p.choice_labels {
                    labels.remove(bad);
                }
            }
        }
        PropertyKind::AssetRef => p.ref_type = e.asset_type.clone(),
        PropertyKind::Text => {
            let (file_kind, root) = map_file(e);
            if file_kind != PropertyFileKind::None {
                p.file_kind = file_kind;
                p.relative_root = root;
                p.file_filter = e.file_filter.clone();
            }
            map_text_editor(&mut p, e);
        }
        PropertyKind::Toggle => {}
    }
    p
}

/// The step of a float entry whose deffile sets none: a hundredth of its range's order of magnitude (0–1 → 0.01,
/// 0–100 → 1), between 0.001 and 1; 0.1 without a range.
fn float_step(e: &RecordedEntry) -> f64 {
    if !e.has_range {
        return 0.1;
    }
    let magnitude = (e.max - e.min).log10().floor();
    10f64.powf(magnitude - 2.0).clamp(0.001, 1.0)
}

pub fn map_kind(kind: EntryKind) -> PropertyKind {
    match kind {
        EntryKind::Float | EntryKind::Int => PropertyKind::Number,
        EntryKind::CheckBox => PropertyKind::Toggle,
        EntryKind::Combo => PropertyKind::Choice,
        EntryKind::AssetCombo => PropertyKind::AssetRef,
        _ => PropertyKind::Text,
    }
}

/// A file-backed Text entry's kind and folder: Texture, XModel (folder `model_export/` when none is set) and Path,
/// which is an Anim when its folder is `xanim_export` or its filter mentions XANIM.
fn map_file(e: &RecordedEntry) -> (PropertyFileKind, String) {
    let root = e.relative_path.clone();
    match e.kind {
        EntryKind::Texture => (PropertyFileKind::Texture, root),
        EntryKind::XModel => (PropertyFileKind::Model, if root.is_empty() { "model_export/".to_owned() } else { root }),
        EntryKind::Path => {
            let dir = root.trim().trim_end_matches(['/', '\\']);
            let anim = dir == "xanim_export" || e.file_filter.to_uppercase().contains("XANIM");
            (if anim { PropertyFileKind::Anim } else { PropertyFileKind::Path }, root)
        }
        _ => (PropertyFileKind::None, String::new()),
    }
}

/// A vector component's label from `.SetLabels`, trimmed of APE's layout padding; `None` when it gives none.
fn component_label(e: &RecordedEntry, i: usize) -> Option<String> {
    clean_title(e.labels.as_ref()?.get(i).map(String::as_str))
}

fn map_text_editor(p: &mut PropertyDef, e: &RecordedEntry) {
    match e.kind {
        EntryKind::Color => {
            p.text_editor = PropertyTextEditor::Color;
            p.show_alpha = e.show_alpha;
        }
        EntryKind::FileCombo => {
            p.text_editor = PropertyTextEditor::FileList;
            p.relative_root = e.relative_path.clone();
            p.file_filter = e.file_filter.clone();
        }
        EntryKind::BoneCombo => {
            p.text_editor = PropertyTextEditor::Bone;
            p.model_keys = split_keys(&e.model_keys);
        }
        // Every deffile Text entry is one item per line except comments, which are prose.
        EntryKind::Text if !eq_ignore_case(&p.key, "comments") => {
            p.text_editor = PropertyTextEditor::Lines;
            if eq_ignore_case(&p.key, "hideTags") {
                p.model_keys = HIDE_TAG_MODEL_KEYS.iter().map(|k| (*k).to_owned()).collect();
            }
        }
        _ => {}
    }
}

fn split_keys(keys: &str) -> Vec<String> {
    keys.split([',', ';', ' ', '|']).map(str::trim).filter(|k| !k.is_empty()).map(str::to_owned).collect()
}

/// The entry's default: its value as `GenerateUI` left it (chained `SetDefaultValue`/`SetValue`… write only the
/// value), else the factory default. A check box is "1" or "0".
fn default_string(e: &RecordedEntry) -> String {
    let def = if e.value.is_null() { e.defaults.first().cloned().unwrap_or(Scalar::Null) } else { e.value.clone() };
    if e.kind == EntryKind::CheckBox {
        return if def.as_bool() { "1" } else { "0" }.to_owned();
    }
    def.as_str().to_string()
}

/// A combo's stored values and, when the deffile names them ("Best color compression{compressed high color}"),
/// what APE shows for each; `labels` is `None` when every option shows as it is stored.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct Options {
    pub values: Vec<String>,
    pub labels: Option<Vec<String>>,
}

/// Splits a combo's `a | b | Display{value}` option string. Blank options are dropped.
pub fn parse_options(options: &str) -> Options {
    if options.trim().is_empty() {
        return Options::default();
    }
    let mut values = Vec::new();
    let mut labels = Vec::new();
    let mut labelled = false;
    for raw in options.split('|') {
        let token = raw.trim();
        if token.is_empty() {
            continue;
        }
        match token.find('{') {
            Some(open) if token.ends_with('}') => {
                let value = token[open + 1..token.len() - 1].trim().to_owned();
                let label = clean_title(Some(&token[..open])).unwrap_or_else(|| value.clone());
                labelled |= label != value;
                values.push(value);
                labels.push(label);
            }
            _ => {
                values.push(token.to_owned());
                labels.push(token.to_owned());
            }
        }
    }
    Options { values, labels: labelled.then_some(labels) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn options_with_display_names() {
        let o = parse_options(" a | b ||Best color{compressed} | {raw}");
        assert_eq!(o.values, ["a", "b", "compressed", "raw"]);
        assert_eq!(o.labels, Some(vec!["a".into(), "b".into(), "Best color".into(), "raw".into()]));
        let plain = parse_options("x|y|same{same}");
        assert_eq!(plain.values, ["x", "y", "same"]);
        assert_eq!(plain.labels, None);
        assert_eq!(parse_options("  "), Options::default());
    }

    #[test]
    fn keys_split_on_any_separator() {
        assert_eq!(split_keys("gunModel, worldModel;a|b  c"), ["gunModel", "worldModel", "a", "b", "c"]);
    }

    #[test]
    fn float_steps_follow_the_range() {
        let mut e = RecordedEntry::new(EntryKind::Float);
        assert_eq!(float_step(&e), 0.1);
        e.has_range = true;
        (e.min, e.max) = (0.0, 1.0);
        assert!((float_step(&e) - 0.01).abs() < 1e-12);
        (e.min, e.max) = (0.0, 100.0);
        assert_eq!(float_step(&e), 1.0);
        (e.min, e.max) = (0.0, 100000.0);
        assert_eq!(float_step(&e), 1.0);
        (e.min, e.max) = (0.0, 0.01);
        assert_eq!(float_step(&e), 0.001);
    }
}
